//! Owner-scoped reading assistant. The worker owns the ACP adapter; the
//! document pane never executes a model or accepts an unreviewed prompt.
use super::*;
#[path="reader_assistant_owner.rs"]
mod reader_assistant_owner;
use reader_assistant_owner::{Gate as OwnerGate,Offer as OwnerOffer,Command as OwnerCommand};
#[cfg(all(windows,feature="native-webview-host"))]
#[path="native_reader_assistant_surface.rs"]
mod native_reader_assistant_surface;
#[cfg(any(test,all(windows,feature="native-webview-host")))]
#[path="reader_assistant_profile_retirement.rs"]
mod reader_assistant_profile_retirement;
use crate::reader_assistant_selection::Selection;
use gpui_component::{ActiveTheme,Disableable,Sizable,button::Button,menu::{DropdownMenu,PopupMenuItem}};
use crate::{design_system as ds,i18n,owned_dialog};
use litshop_core::reader_assistant::{ReaderAssistantAnchor,ReaderAssistantDescriptor,ReaderAssistantKind,ReaderAssistantKey,ReaderAssistantMessage,ReaderAssistantRecord,ReaderAssistantRole,ReaderAssistantSource};
use litshop_research::reader_assistant_runtime::{ReaderAction,ReaderAssistantLaunch,ReaderAssistantRuntime,ReaderArchiveCapacityExceeded,ReaderBudgetStatus,ReaderDisposition,ReaderPhase,ReaderPromptReview,ReaderRequestId,ReaderTerminal,reader_profile_eligible};
use litshop_plugins::{agent_profiles::{AgentRegistry,ConfigValue},execution_result_guard::ResultGuard};

// One compact, measured, owner-bound reader window. Keep the document
// inspector typography unchanged: these metrics belong only to this modal.
const READER_DIALOG_WIDTH:f32=380.;
const READER_DIALOG_HEIGHT:f32=278.;
const READER_DIALOG_MIN_WIDTH:f32=320.;
const READER_DIALOG_MIN_HEIGHT:f32=250.;
const READER_ONE_SHOT_WIDTH:f32=344.;
const READER_ONE_SHOT_HEIGHT:f32=248.;
const READER_ONE_SHOT_MIN_WIDTH:f32=300.;
const READER_ONE_SHOT_MIN_HEIGHT:f32=220.;
/// Each selection action opens its own role-bound owned window. In
/// particular, the translator never shares an Assistant composer.
pub(super) fn reader_selection_actions()->[(ReaderAssistantKind,&'static str,&'static str,&'static str);3]{
    [(ReaderAssistantKind::Translation,"reader-translation-selection","agent-translator","reader.assistant.translate"),
     (ReaderAssistantKind::Conversation,"reader-assistant-selection","agent-assistant","reader.assistant.open"),
     (ReaderAssistantKind::Summary,"reader-summary-selection","document","reader.assistant.summarize")]
}
fn reader_dialog_has_question(purpose:ReaderAssistantKind)->bool{purpose==ReaderAssistantKind::Conversation}
fn missing_reader_model_key(purpose:ReaderAssistantKind,profiles_loaded:bool,profile_count:usize)->Option<&'static str>{
    (profiles_loaded&&profile_count==0).then_some(match purpose{
        ReaderAssistantKind::Translation=>"reader.assistant.no-translator-model",
        ReaderAssistantKind::Conversation|ReaderAssistantKind::Summary=>"reader.assistant.no-assistant-model",
    })
}
const TRANSLATION_LANGUAGES:&[(&str,&str)]=&[
    ("zh-CN","简体中文"),("zh-TW","繁體中文"),("en","English"),("ja","日本語"),("ko","한국어"),
    ("fr","Français"),("de","Deutsch"),("es","Español"),("pt","Português"),("it","Italiano"),
    ("ru","Русский"),("ar","العربية"),("hi","हिन्दी"),("vi","Tiếng Việt"),("th","ไทย"),("id","Bahasa Indonesia"),
];
fn reader_dialog_spec(purpose:ReaderAssistantKind,continuing:bool)->owned_dialog::DialogSpec{
    match purpose{
        ReaderAssistantKind::Translation=>owned_dialog::DialogSpec::new(i18n::text("reader.assistant.translation-window"),READER_ONE_SHOT_WIDTH,READER_ONE_SHOT_HEIGHT)
            .icon("agent-translator").min_size(READER_ONE_SHOT_MIN_WIDTH,READER_ONE_SHOT_MIN_HEIGHT),
        ReaderAssistantKind::Summary=>owned_dialog::DialogSpec::new(i18n::text("reader.assistant.summary-window"),READER_ONE_SHOT_WIDTH,READER_ONE_SHOT_HEIGHT)
            .icon("document").min_size(READER_ONE_SHOT_MIN_WIDTH,READER_ONE_SHOT_MIN_HEIGHT),
        ReaderAssistantKind::Conversation=>owned_dialog::DialogSpec::new(i18n::text(if continuing{"reader.assistant.continue"}else{"reader.assistant.open"}),READER_DIALOG_WIDTH,READER_DIALOG_HEIGHT)
            .icon("agent-assistant").min_size(READER_DIALOG_MIN_WIDTH,READER_DIALOG_MIN_HEIGHT),
    }
}
#[derive(Clone,Copy,Debug)]
struct ReaderDialogGeometry{width:f32,padding:f32,inner:f32,gap:f32,action:f32,question:f32}
fn reader_dialog_geometry(width:f32)->ReaderDialogGeometry{
    let width=if width.is_finite(){width.max(32.)}else{READER_DIALOG_WIDTH};
    let padding=if width<200.{6.}else{8.};
    let inner=(width-2.*padding).max(1.);
    let gap=(inner/32.).clamp(2.,6.);
    let action=((inner-gap)*0.30).min(78.).max(1.);
    let question=(inner-action-gap).max(1.);
    ReaderDialogGeometry{width,padding,inner,gap,action,question}
}
#[derive(Clone,Copy)]
struct ReaderGlassPalette{top:u32,bottom:u32,selection:u32,selected:u32,hover:u32,edge:u32,ink:u32,secondary:u32}
impl ReaderGlassPalette{
    const fn for_dark(dark:bool)->Self{
        if dark{Self{top:0x292A2DDE,bottom:0x383A3DEC,selection:0x3C3D40E6,selected:0x4B4E52EF,hover:0x404246EF,
            edge:0xC3C6CA45,ink:0xF7F7F8,secondary:0xE0E3E7}}
        else{Self{top:0xFFFFFFE4,bottom:0xEEEEEFED,selection:0xFFFFFFDA,selected:0xDCDDDFED,hover:0xE7E8EAEF,
            edge:0x55595E42,ink:0x1F2024,secondary:0x3C4147}}
    }
}
fn dialog_text(width:f32,color:u32,text:impl Into<SharedString>)->Div{
    div().w(px(width)).min_w(px(width)).max_w(px(width)).flex_shrink_0().whitespace_normal()
        .text_size(px(11.5)).line_height(px(16.)).text_color(gpui::rgb(color)).child(text.into())
}
fn dialog_secondary(width:f32,palette:ReaderGlassPalette,text:impl Into<SharedString>)->Div{
    dialog_text(width,palette.secondary,text).text_size(px(11.)).line_height(px(15.))
}
fn dialog_message(width:f32,palette:ReaderGlassPalette,message:&ReaderAssistantMessage)->Div{
    div().w(px(width)).min_w(px(width)).max_w(px(width)).flex_shrink_0().flex().flex_col().gap(px(2.))
        .child(dialog_secondary(width,palette,i18n::text(match message.role{ReaderAssistantRole::User=>"reader.assistant.question",ReaderAssistantRole::Assistant=>"reader.assistant.answer"})))
        .child(dialog_text(width,palette.ink,message.text.clone()))
}
// GPUI's scroll content must have an explicit cross-axis width. A
// min-content text measure otherwise collapses to single glyph columns in
// the narrow inspector. These blocks consume available width and never
// shrink vertically: only the bounded viewport scrolls.
fn assistant_text(text:impl Into<SharedString>)->Div{
    div().w_full().min_w_0().flex_shrink_0().whitespace_normal().text_sm().line_height(px(20.)).child(text.into())
}
// The inspector receives its actual pixel width from library_split. In a
// nested scrolling flex column a percentage-only text parent is measured at
// min-content and can cache a one-glyph wrap. Give each model text block a
// definite logical width so both measurement and painting agree.
fn history_text(width:f32,text:impl Into<SharedString>)->Div{
    assistant_text(text).w(px(width)).min_w(px(width)).max_w(px(width)).flex().flex_col()
}
fn history_muted(width:f32,text:impl Into<SharedString>)->Div{
    history_text(width,text).text_color(rgb(ds::MUTED))
}
fn history_message(width:f32,message:&ReaderAssistantMessage)->Div{
    div().w(px(width)).flex_shrink_0().flex().flex_col().gap_1()
        .child(history_muted(width,i18n::text(match message.role{ReaderAssistantRole::User=>"reader.assistant.question",ReaderAssistantRole::Assistant=>"reader.assistant.answer"})))
        .child(history_text(width,message.text.clone()))
}
fn assistant_history_button(id:impl Into<ElementId>,text:i18n::ActionText)->Stateful<Div>{
    button(id,text).flex_shrink_0().whitespace_nowrap().line_height(px(18.))
}
#[derive(Default)]
pub(crate) struct ReaderAssistantUi {
    pub history_visible:bool,
    summary_visible:bool,
    summary_revision:Option<u64>,
    source:Option<ReaderAssistantSource>,
    rows:Vec<ReaderAssistantDescriptor>,
    record:Option<ReaderAssistantRecord>,
    pending_delete:Option<(String,u64)>,
    pending_read:Option<RecordRead>,
    epoch:u64,
    loading:bool,
    error:bool,
}
/// Exact local view witness. A reopened source (even the same attachment)
/// or a newer navigation invalidates an earlier asynchronous UI completion.
#[derive(Clone,PartialEq,Eq)]
struct HistoryStamp{root:PathBuf,source:ReaderAssistantSource,epoch:u64}
#[derive(Clone,PartialEq,Eq)]
struct RecordRead{stamp:HistoryStamp,id:String,revision:u64}
impl ReaderAssistantUi{
    pub(super) fn clear(&mut self){let epoch=self.epoch.wrapping_add(1);*self=Self::default();self.epoch=epoch;}
    fn stamp(&self,root:&Path,source:&ReaderAssistantSource)->HistoryStamp{HistoryStamp{root:root.to_owned(),source:source.clone(),epoch:self.epoch}}
    fn current(&self,stamp:&HistoryStamp,root:&Path,source:Option<&ReaderAssistantSource>)->bool{
        self.epoch==stamp.epoch&&root==stamp.root&&source==Some(&stamp.source)
    }
    fn back(&mut self){self.epoch=self.epoch.wrapping_add(1);self.pending_read=None;self.record=None;self.pending_delete=None;self.error=false;self.loading=false;}
    fn presentation_visible(&self)->bool{self.history_visible||self.summary_visible}
    fn accepts(&self,kind:ReaderAssistantKind)->bool{self.summary_visible==(kind==ReaderAssistantKind::Summary)}
    pub(super) fn hide_history(&mut self){self.back();self.history_visible=false;self.summary_visible=false;self.summary_revision=None;}
    pub(super) fn hide_summary_if_visible(&mut self){if self.summary_visible{self.hide_history();}}
    pub(super) fn sidebar_visibility_changed(&mut self,visible:bool){
        // Even if history has not yet opened, a genuine owner hide must
        // supersede a save's previously captured auto-refresh witness.
        if !visible{self.hide_history();}
    }
    fn begin_refresh(&mut self,root:&Path,source:&ReaderAssistantSource)->HistoryStamp{
        self.back();self.source=Some(source.clone());self.rows.clear();self.loading=true;self.stamp(root,source)
    }
    fn finish_refresh(&mut self,stamp:&HistoryStamp,root:&Path,current:Option<&ReaderAssistantSource>,rows:Result<Vec<ReaderAssistantDescriptor>>)->bool{
        if !self.presentation_visible()||!self.current(stamp,root,current)||self.source.as_ref()!=Some(&stamp.source){return false;}
        self.loading=false;
        match rows{Ok(rows)=>{self.rows=rows.into_iter().filter(|row|self.accepts(row.key.kind)).collect()},Err(_)=>self.error=true}true
    }
    fn begin_record(&mut self,root:&Path,source:&ReaderAssistantSource,id:String,revision:u64)->Option<RecordRead>{
        if !self.presentation_visible()||self.source.as_ref()!=Some(source)||!self.rows.iter().any(|r|r.id==id&&r.revision==revision&&r.key.source==*source){return None;}
        self.back();let read=RecordRead{stamp:self.stamp(root,source),id,revision};self.pending_read=Some(read.clone());Some(read)
    }
    fn finish_record(&mut self,read:&RecordRead,root:&Path,current:Option<&ReaderAssistantSource>,record:Result<ReaderAssistantRecord>)->bool{
        if !self.presentation_visible()||!self.current(&read.stamp,root,current)||self.pending_read.as_ref()!=Some(read){return false;}
        self.pending_read=None;
        match record{Ok(record) if record.key.source==read.stamp.source&&record.id==read.id&&record.revision==read.revision&&self.accepts(record.key.kind)=>self.record=Some(record),_=>self.error=true}true
    }
}
fn source_current(root:&Path,source:&ReaderAssistantSource)->bool{
    let Ok(reader)=litshop_core::LibraryReader::open(root)else{return false;};
    let Ok(m)=reader.load(&source.unit_id)else{return false;};
    if m.deleted||m.id!=source.unit_id{return false;}
    let Some(a)=m.attachments.iter().find(|a|a.id==source.attachment_id&&a.version==source.attachment_version)else{return false;};
    match source.delta_id.as_deref(){
        None=>a.sha256==source.sha256,
        Some(id)=>m.deltas.iter().any(|d|d.id==id&&d.attachment_id==a.id&&d.attachment_version==a.version&&d.sha256==source.sha256),
    }
}

impl Workbench {
    pub(super) fn reader_assistant_current_source(&self)->Option<ReaderAssistantSource>{
        if let Some(r)=self.reader.as_ref(){
            let s=&r.source;return Some(ReaderAssistantSource{unit_id:s.unit_id.clone(),attachment_id:s.attachment_id.clone(),attachment_version:s.attachment_version,delta_id:s.delta_id.clone(),sha256:s.sha256.clone()});
        }
        self.publication.as_ref().and_then(|p|p.assistant_source())
    }
    pub(super) fn open_reader_assistant(&mut self,selection:Selection,purpose:ReaderAssistantKind,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.reader_assistant_current_source().as_ref()==Some(&selection.source),"Selection has expired");
        // Retain the precise source under a modal owner. Provider and prompt
        // review are completed in the small independent child, not implied by
        // picking an annotation or opening this window.
        let root=self.root.clone();let guard=crate::agent_ui::shared_reader_result_guard(cx);
        let spec=reader_dialog_spec(purpose,false);let library_epoch=Arc::downgrade(&self.library_open_epoch);
        owned_dialog::open(window,cx,spec,move|owner,w,cx|Dialog::new(owner,root,selection,guard,purpose,None,library_epoch,w,cx))?;
        Ok(())
    }
    fn continue_reader_assistant(&mut self,id:&str,revision:u64,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let source=self.reader_assistant_current_source().context("Reader closed")?;
        let record=self.reader_assistant.record.as_ref().filter(|r|self.reader_assistant.history_visible&&r.id==id&&r.revision==revision
            &&r.key.source==source&&r.key.kind==ReaderAssistantKind::Conversation).context("Reading conversation changed")?.clone();
        let selection=Selection::new(source,record.key.anchor.clone(),record.selected_text.clone())?;
        let root=self.root.clone();let guard=crate::agent_ui::shared_reader_result_guard(cx);
        let spec=reader_dialog_spec(ReaderAssistantKind::Conversation,true);let library_epoch=Arc::downgrade(&self.library_open_epoch);
        // No provider starts until the existing owner launch review.
        owned_dialog::open(window,cx,spec,move|owner,w,cx|Dialog::new(owner,root,selection,guard,ReaderAssistantKind::Conversation,Some(record),library_epoch,w,cx))?;Ok(())
    }
    pub(super) fn toggle_reader_assistant_history(&mut self,cx:&mut Context<Self>){
        if self.reader_assistant.history_visible {
            self.reader_assistant.hide_history();cx.notify();return;
        }
        self.reader_assistant.hide_summary_if_visible();
        self.reader_assistant.history_visible=true;
        self.reader_inspector.reveal_history();
        if let Some(r)=self.reader.as_mut(){r.right_open=true;r.fit_pending=r.auto_fit;}else{self.desktop.inspector_visible=true;}
        self.refresh_reader_assistant_history(cx);
    }
    /// The default visible summary tab reads the same exact document archive,
    /// never contacts a model. Manifest revision is a refresh hint; actual
    /// loading and selection retain the existing source/read epoch fences.
    pub(super) fn ensure_reader_assistant_summary(&mut self,cx:&mut Context<Self>){
        let Some(source)=self.reader_assistant_current_source()else{return};
        let Some(revision)=self.item.as_ref().filter(|m|m.id==source.unit_id&&!m.deleted).map(|m|m.revision)else{return};
        if self.reader_assistant.summary_visible&&self.reader_assistant.summary_revision==Some(revision)
            &&self.reader_assistant.source.as_ref()==Some(&source){return}
        if !self.reader_assistant.summary_visible||self.reader_assistant.source.as_ref()!=Some(&source){self.reader_assistant.hide_history();}
        self.reader_assistant.summary_visible=true;self.reader_assistant.summary_revision=Some(revision);
        self.refresh_reader_assistant_history(cx);
    }
    fn refresh_reader_assistant_history(&mut self,cx:&mut Context<Self>){
        let Some(source)=self.reader_assistant_current_source()else{return;};
        let prior_summary=self.reader_assistant.record.as_ref().filter(|r|self.reader_assistant.summary_visible&&r.key.source==source).map(|r|(r.id.clone(),r.revision));
        let stamp=self.reader_assistant.begin_refresh(&self.root,&source);
        let root=self.root.clone();let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            let source_for_job=source.clone();let root_for_job=root.clone();
            let rows=executor.spawn(async move{litshop_core::LibraryReader::open(root_for_job)?.list_reader_assistant(&source_for_job)}).await;
            let _=weak.update(cx,|this,cx|{
                let current=this.reader_assistant_current_source();
                if this.reader_assistant.finish_refresh(&stamp,&this.root,current.as_ref(),rows){
                    if this.reader_assistant.summary_visible{
                        let row=prior_summary.as_ref().and_then(|(id,revision)|this.reader_assistant.rows.iter().find(|r|&r.id==id&&r.revision==*revision))
                            .or_else(||this.reader_assistant.rows.first()).map(|r|(r.id.clone(),r.revision));
                        if let Some((id,revision))=row{this.open_reader_assistant_record(id,revision,cx);}
                    }
                    cx.notify();
                }
            });
        }).detach();cx.notify();
    }
    fn open_reader_assistant_record(&mut self,id:String,revision:u64,cx:&mut Context<Self>){
        let Some(source)=self.reader_assistant_current_source()else{return;};
        let Some(read)=self.reader_assistant.begin_record(&self.root,&source,id,revision)else{return;};
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            let root=read.stamp.root.clone();let unit=read.stamp.source.unit_id.clone();let id=read.id.clone();
            let result=executor.spawn(async move{litshop_core::LibraryReader::open(root)?.load_reader_assistant(&unit,&id)}).await;
            let _=weak.update(cx,|this,cx|{
                let current=this.reader_assistant_current_source();
                if this.reader_assistant.finish_record(&read,&this.root,current.as_ref(),result){cx.notify();}
            });
        }).detach();cx.notify();
    }
    fn jump_reader_assistant_record(&mut self,key:&ReaderAssistantKey,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.reader_assistant_current_source().as_ref()==Some(&key.source),"Reader source has changed");
        match &key.anchor{
            ReaderAssistantAnchor::Pdf{page,rects}=>{
                let r=self.reader.as_ref().context("Reader closed")?;
                anyhow::ensure!(*page>=1&&*page<=r.pages,"Invalid stored page");
                let serial=r.open_serial;
                let y=rects.iter().map(|r|r.y).min().unwrap_or(0) as f32/1_000_000.0;
                self.request_page(*page,cx)?;
                if let Some(r)=self.reader.as_mut().filter(|r|r.open_serial==serial){
                    r.list.scroll_to(gpui::ListOffset{item_ix:(page-1) as usize,offset_in_item:px((y-0.04).max(0.)*r.page_size(*page).1)});
                }
            }
            _=>self.publication.as_mut().context("Reader closed")?.assistant_jump(key)?,
        }
        cx.notify();Ok(())
    }
    fn remove_reader_assistant_record(&mut self,id:String,revision:u64,cx:&mut Context<Self>)->Result<()>{
        let source=self.reader_assistant_current_source().context("Reader closed")?;
        anyhow::ensure!(self.reader_assistant.pending_delete.as_ref()==Some(&(id.clone(),revision))&&self.reader_assistant.rows.iter().any(|r|r.id==id&&r.revision==revision&&r.key.source==source),"Reader record review expired");
        let unit=source.unit_id.clone();let source_for_job=source.clone();let (tx,rx)=futures::channel::oneshot::channel();
        self.start_job(i18n::text("reader.assistant.delete"),true,move|lib,control|{
            let result=lib.load_reader_assistant(&unit,&id).and_then(|r|{anyhow::ensure!(r.key.source==source_for_job&&r.revision==revision,"Reading record changed");lib.remove_reader_assistant(&unit,&id,revision,&||!control.cancelled())});
            let _=tx.send(result.is_ok());
            result?;Ok(jobs::Outcome::default())
        },cx)?;
        self.reader_assistant.pending_delete=None;
        let stamp=self.reader_assistant.stamp(&self.root,&source);cx.spawn(async move|weak,cx|{
            let ok=rx.await.unwrap_or(false);let _=weak.update(cx,|this,cx|{
                if this.reader_assistant.presentation_visible()&&this.reader_assistant.current(&stamp,&this.root,this.reader_assistant_current_source().as_ref()){
                    this.refresh_reader_assistant_history(cx);if !ok{this.reader_assistant.error=true;}
                }
            });
        }).detach();
        Ok(())
    }
    pub(super) fn render_reader_assistant_history(&self,pane_width:f32,cx:&mut Context<Self>)->Div{
        let pane_width=pane_width.max(32.);
        let content_width=(pane_width-17.).max(16.);
        let row_width=(content_width-8.).max(8.);
        let v=&self.reader_assistant;let current=self.reader_assistant_current_source();
        let valid=v.source.as_ref()==current.as_ref();
        let mut out=div().w(px(pane_width)).flex_shrink_0().h_full().min_w_0().min_h_0().flex().flex_col().overflow_hidden().bg(rgb(ds::SIDEBAR)).border_l_1().border_color(rgb(ds::LINE))
            .children((!v.summary_visible).then(||div().w_full().min_w_0().h(px(34.)).flex_shrink_0().px_2().flex().items_center().gap_1().child(div().flex_1().min_w_0().truncate().text_sm().child(i18n::text("reader.assistant.history")))
                .child(ds::action("reader-assistant-refresh","refresh",i18n::action("reader.assistant.refresh"),false).on_click(cx.listener(|this,_,_,cx|this.refresh_reader_assistant_history(cx))))
                .child(ds::action("reader-assistant-close-history","close",i18n::action("reader.assistant.close"),false).on_click(cx.listener(|this,_,_,cx|{this.reader_assistant.hide_history();cx.notify();})))));
        let mut body=div().w(px(pane_width-1.)).min_w_0().flex_shrink_0().p_2().flex().flex_col().gap_2();
        if v.loading&&valid{body=body.child(history_muted(content_width,i18n::text("reader.assistant.loading")));}
        else if !valid||v.error{body=body.child(history_muted(content_width,i18n::text("reader.assistant.unavailable")));}
        else if v.rows.is_empty(){body=body.child(history_muted(content_width,i18n::text(if v.summary_visible{"reader.inspector.no-ai-summary"}else{"reader.assistant.empty"})));}
        else if let Some(record)=v.record.as_ref().filter(|r|Some(&r.key.source)==current.as_ref()){
            body=body.child(div().w_full().min_w_0().flex_shrink_0().flex().items_center().gap_2()
                .child(assistant_history_button("reader-assistant-back",i18n::action("reader.assistant.back")).on_click(cx.listener(|this,_,_,cx|{this.reader_assistant.back();cx.notify();})))
                .children((record.key.kind==ReaderAssistantKind::Conversation).then(||{
                    let id=record.id.clone();let revision=record.revision;
                    assistant_history_button("reader-assistant-continue",i18n::action("reader.assistant.continue")).on_click(cx.listener(move|this,_,window,cx|{
                        let result=this.continue_reader_assistant(&id,revision,window,cx);this.report(result,"");
                    }))
                })))
                .children((record.key.kind==ReaderAssistantKind::Summary).then(||{
                    let key=record.key.clone();
                    assistant_history_button("reader-summary-locate",i18n::action("reader.assistant.locate")).on_click(cx.listener(move|this,_,_,cx|{
                        let result=this.jump_reader_assistant_record(&key,cx);this.report(result,"");
                    }))
                }))
                .children((record.key.kind==ReaderAssistantKind::Summary).then(||history_muted(content_width,i18n::text("reader.assistant.summary-source"))))
                .child(history_muted(content_width,record.selected_text.clone()).text_xs().line_height(px(18.)))
                .children(record.messages.iter().map(|m|history_message(content_width,m)));
        }else{
            body=body.children(v.rows.iter().filter(|r|Some(&r.key.source)==current.as_ref()).enumerate().map(|(i,r)|{
                let id=r.id.clone();let revision=r.revision;let key=r.key.clone();
                let delete_id=id.clone();let confirm_id=id.clone();
                let confirm=v.pending_delete.as_ref()==Some(&(id.clone(),revision));
                div().w(px(content_width)).min_w_0().flex_shrink_0().flex().flex_col().gap_1().p_1().border_b_1().border_color(rgb(ds::LINE))
                    .child(div().w_full().min_w_0().flex_shrink_0().flex().items_center().gap_1()
                        .child(div().text_xs().flex_1().min_w_0().truncate().child(i18n::text(match r.key.kind{ReaderAssistantKind::Translation=>"reader.assistant.translate",ReaderAssistantKind::Conversation=>"reader.assistant.chat",ReaderAssistantKind::Summary=>"reader.assistant.summarize"})))
                        .child(ds::action(("read-assistant-jump",i),"search",i18n::action("reader.assistant.locate"),false).on_click(cx.listener(move|this,_,_,cx|{let result=this.jump_reader_assistant_record(&key,cx);this.report(result,"");})))
                        .child(ds::action(("read-assistant-delete",i),"trash",i18n::action("reader.assistant.delete"),false).on_click(cx.listener(move|this,_,_,cx|{this.reader_assistant.pending_delete=Some((delete_id.clone(),revision));cx.notify();}))))
                    .child(history_text(row_width,r.selection_preview.clone()).id(("reader-assistant-open-record",i)).cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER))).on_click(cx.listener(move|this,_,_,cx|this.open_reader_assistant_record(id.clone(),revision,cx))))
                    .children(confirm.then(||div().w_full().min_w_0().flex_shrink_0().flex().justify_end().gap_2()
                        .child(assistant_history_button(("reader-assistant-delete-cancel",i),i18n::action("reader.assistant.cancel")).on_click(cx.listener(|this,_,_,cx|{this.reader_assistant.pending_delete=None;cx.notify();})))
                        .child(assistant_history_button(("reader-assistant-delete-confirm",i),i18n::action("reader.assistant.delete")).on_click(cx.listener(move|this,_,_,cx|{let res=this.remove_reader_assistant_record(confirm_id.clone(),revision,cx);this.report(res,"");cx.notify();})))))
            }));
        }
        out=out.child(div().id("reader-assistant-history-list").w(px(pane_width-1.)).min_w_0().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().child(body));out
    }
}

#[derive(Clone)]
struct ProfileChoice {id:String,revision:u64,name:String,model:Option<String>,translate:bool,assist:bool}
impl ProfileChoice{
    fn allows(&self,purpose:ReaderAssistantKind)->bool{
        match purpose{ReaderAssistantKind::Translation=>self.translate,ReaderAssistantKind::Conversation|ReaderAssistantKind::Summary=>self.assist}
    }
}
// A role-specific Settings binding is the only default. Eligibility
// alone (even a lone profile) is not a user's configured reader model.
fn configured_reader_profile(profiles:&[ProfileChoice],default_id:Option<&str>,purpose:ReaderAssistantKind)->Option<usize>{
    let id=default_id?;
    profiles.iter().position(|p|p.allows(purpose)&&p.id==id)
}
struct LaunchSummary {name:String,program:String,route:String,digest:String,args:Vec<String>,persistent_auth:bool,auxiliaries:Vec<String>,model:Option<String>}
// Exact native review text, never an abbreviated model/permission label.
// Guard the raw text AND reversible presentation to avoid escaped secrets
// crossing the renderer. Unshowable or oversized review falls back to the
// original local GPUI review; it must never approve a truncated substitute.
fn reviewed_text(guard:&ResultGuard,raw:&str,raw_limit:usize,shown_limit:usize,escape:bool)->Result<String>{
    anyhow::ensure!(raw.len()<=raw_limit&&!raw.contains('\0'),"Reader review exceeds publication bound");
    guard.check_bytes(raw.as_bytes())?;
    let shown=if escape{approval_visible(raw)}else{raw.to_owned()};
    anyhow::ensure!(shown.len()<=shown_limit,"Reader review exceeds display bound");
    guard.check_bytes(shown.as_bytes())?;Ok(shown)
}
fn launch_review_projection(review:&LaunchSummary,guard:&ResultGuard)->Result<serde_json::Value>{
    let checked=|raw:&str,escape:bool|reviewed_text(guard,raw,256*1024,2*1024*1024,escape);
    anyhow::ensure!(review.digest.len()==64&&review.digest.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),"Reader review digest unavailable");
    anyhow::ensure!(review.args.len()<=256&&review.auxiliaries.len()<=256
        &&review.args.iter().map(String::len).sum::<usize>()<=256*1024
        &&review.auxiliaries.iter().map(String::len).sum::<usize>()<=256*1024,"Reader launch review exceeds bound");
    for arg in &review.args{guard.check_bytes(arg.as_bytes())?;}
    let args=serde_json::to_string(&review.args)?;
    let auxiliaries=review.auxiliaries.iter().map(|value|checked(value,false)).collect::<Result<Vec<_>>>()?;
    Ok(serde_json::json!({"kind":"launch","notice":i18n::text("reader.assistant.launch-review").to_string(),"name":checked(&review.name,true)?,
        "program":checked(&review.program,false)?,"arguments":checked(&args,true)?,
        "digest":checked(&review.digest,false)?,"route":checked(&review.route,true)?,
        "auxiliaries":auxiliaries,"model":review.model.as_deref().map(|v|checked(v,true)).transpose()?,
        "persistentAuth":review.persistent_auth,"authNotice":review.persistent_auth.then(||i18n::text("reader.assistant.auth-review").to_string())}))
}
fn prompt_review_projection(review:&(String,Option<String>,Option<String>),guard:&ResultGuard)->Result<serde_json::Value>{
    let (question,history,configuration)=review;
    if let Some(config)=configuration{
        let parsed:serde_json::Value=serde_json::from_str(config)?;
        guard.check_json(&parsed)?;
    }
    Ok(serde_json::json!({"kind":"prompt","notice":i18n::text("reader.assistant.prompt-review").to_string(),"question":reviewed_text(guard,question,16*1024,128*1024,true)?,
        "history":history.as_deref().map(|v|reviewed_text(guard,v,256*1024,2*1024*1024,true)).transpose()?,
        "historyNotice":history.as_ref().map(|_|i18n::text("reader.assistant.history-egress-review").to_string()),
        "configuration":configuration.as_deref().map(|v|reviewed_text(guard,v,32*1024,256*1024,true)).transpose()?,
        "configurationNotice":configuration.as_ref().map(|_|i18n::text("reader.assistant.history-current-config").to_string())}))
}

enum Command {PrepareLaunch(ProfileChoice,ReaderAction),Launch(bool),Prepare(ReaderAction,Option<ReaderAssistantRecord>),Submit(bool),Stop(ReaderRequestId),Shutdown}
enum Event {Profiles(Vec<ProfileChoice>,Option<String>),Launch(LaunchSummary),Prompt(String,Option<String>,Option<String>),Phase(ReaderPhase),Request(ReaderRequestId),Chunk(String),Terminal(ReaderTerminal),Cache(ReaderAssistantRecord),Budget(ReaderBudgetStatus),AdmissionDenied(AdmissionDenial),Error}
#[derive(Clone,Copy)]
enum AdmissionDenial{Context,Archive}
fn report_reader_admission(tx:&mpsc::Sender<Event>,error:&anyhow::Error){
    let event=if error.downcast_ref::<litshop_plugins::agent_runtime_options::ContextBudgetExceeded>().is_some(){
        Event::AdmissionDenied(AdmissionDenial::Context)
    }else if error.downcast_ref::<ReaderArchiveCapacityExceeded>().is_some(){
        Event::AdmissionDenied(AdmissionDenial::Archive)
    }else{Event::Error};
    let _=tx.send(event);
}
fn spawn_worker(root:PathBuf,selection:Selection,guard:ResultGuard,live:Arc<AtomicBool>,purpose:ReaderAssistantKind,retained:Option<ReaderAssistantRecord>)->(mpsc::Sender<Command>,mpsc::Receiver<Event>){
    let (sender,rx)=mpsc::channel();let (tx,receiver)=mpsc::channel();
    std::thread::spawn(move||{
        let result=(||->Result<()>{
            let registry=litshop_plugins::agent_profiles::default_registry_path()?;
            let saved=AgentRegistry::load(&registry)?;
            let role=if purpose==ReaderAssistantKind::Translation{litshop_plugins::agent_profiles::AgentRoleKind::Translator}else{litshop_plugins::agent_profiles::AgentRoleKind::Assistant};
            let default_id=saved.reader_default(role).map(|p|p.id.clone());
            let profiles=saved.profiles.into_iter().filter_map(|p|{
                let translate=reader_profile_eligible(&p,ReaderAssistantKind::Translation);
                let assist=reader_profile_eligible(&p,ReaderAssistantKind::Conversation);
                if !reader_profile_eligible(&p,purpose){return None;}
                let models=p.config_choices.iter().filter(|c|matches!(c.id.as_str(),"model"|"model_id"|"modelId"|"__litshop_legacy_model")).filter_map(|c|if let ConfigValue::Select(s)=&c.value{Some(s.clone())}else{None}).collect::<Vec<_>>();
                Some(ProfileChoice{id:p.id,revision:p.revision,name:p.name,model:if models.len()==1{models.into_iter().next()}else{None},translate,assist})
            }).collect::<Vec<_>>();
            tx.send(Event::Profiles(profiles,default_id))?;
            let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;
            let mut launch=None::<ReaderAssistantLaunch>;let mut request=None::<ReaderPromptReview>;
            let mut session=None::<uuid::Uuid>;let mut current=None::<ReaderRequestId>;let mut phase=None::<ReaderPhase>;let mut pending_action=None::<ReaderAction>;let mut session_kind=None::<ReaderAssistantKind>;let mut budget=ReaderBudgetStatus::default();
            let run=(||->Result<()>{
                while live.load(Ordering::Acquire){
                    match rx.recv_timeout(Duration::from_millis(60)){
                        Ok(Command::Shutdown)|Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                        Err(mpsc::RecvTimeoutError::Timeout)=>{},
                        Ok(command)=>{
                            let effect=(||->Result<()>{
                                match command{
                                    Command::PrepareLaunch(p,action)=>{
                                        anyhow::ensure!(session.is_none()&&source_current(&root,&selection.source),"Reading source changed");
                                        anyhow::ensure!(action.purpose()==purpose&&p.allows(purpose),"Profile or action does not match this reader window");
                                        let selected=AgentRegistry::load(&registry)?;
                                        anyhow::ensure!(selected.reader_default(role).is_some_and(|profile|profile.id==p.id&&profile.revision==p.revision),"Reader default changed in settings");
                                        let l=ReaderAssistantLaunch::prepare(&registry,&p.id,selection.source.clone(),selection.anchor.clone(),selection.text.clone(),action.purpose(),p.model.as_deref())?;
                                        anyhow::ensure!(l.launch().profile().revision==p.revision,"Agent profile changed");
                                        let l=if let Some(record)=retained.as_ref(){l.with_retained_conversation(&litshop_core::LibraryReader::open(&root)?,record,&guard)?}else{l};
                                        let cached=match &action{
                                            ReaderAction::Translate{target_language}=>runtime.cached_translation(&l,target_language,&litshop_core::LibraryReader::open(&root)?,&||live.load(Ordering::Acquire)&&source_current(&root,&selection.source))?,
                                            ReaderAction::Summarize=>runtime.cached_summary(&l,&litshop_core::LibraryReader::open(&root)?,&||live.load(Ordering::Acquire)&&source_current(&root,&selection.source))?,
                                            ReaderAction::Chat{..}=>None,
                                        };
                                        if let Some(record)=cached{tx.send(Event::Cache(record))?;return Ok(());}
                                        let review=l.launch();
                                        let summary=LaunchSummary{name:review.profile().name.clone(),program:crate::path_display::visible_path(review.program()),digest:review.sha256().to_owned(),args:review.profile().args.clone(),route:review.network_summary(),persistent_auth:review.profile().persistent_auth_home,auxiliaries:review.auxiliary_hashes().iter().map(|(path,sha)|format!("{} · {}",crate::path_display::visible_path(path),sha)).collect(),model:p.model.clone()};
                                        launch=Some(l);pending_action=Some(action);tx.send(Event::Launch(summary))?;
                                    }
                                    Command::Launch(approved)=>{
                                        let l=launch.take().context("Launch review expired")?;
                                        if approved{
                                            anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                            let latest=AgentRegistry::load(&registry)?;
                                            anyhow::ensure!(latest.reader_default(role).is_some_and(|p|p==l.launch().profile()),"Reader default changed in settings");
                                            let current=live.clone();let scope_root=root.clone();let scope_source=selection.source.clone();
                                            let purpose=l.purpose();
                                            session=Some(runtime.open(l,true,Arc::new(move||current.load(Ordering::Acquire)&&source_current(&scope_root,&scope_source)))?);
                                            session_kind=Some(purpose);
                                        }else{pending_action=None;tx.send(Event::Phase(ReaderPhase::Closed))?;}
                                    }
                                    Command::Prepare(action,previous)=>{
                                        anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                        anyhow::ensure!(action.purpose()==purpose&&session_kind==Some(purpose),"Reader action has a different reviewed role");
                                        let r=runtime.prepare_archived_request(session.context("Model not connected")?,action,&litshop_core::LibraryReader::open(&root)?,previous.as_ref())?;
                                        tx.send(Event::Prompt(r.user_text().to_owned(),r.includes_retained_history().then(||r.outgoing_prompt().to_owned()),r.reviewed_history_configuration().map(str::to_owned)))?;request=Some(r);
                                    }
                                    Command::Submit(approved)=>{
                                        let r=request.take().context("Prompt review expired")?;
                                        if approved{
                                            anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                            let id=runtime.submit(r,true)?;current=Some(id);tx.send(Event::Request(id))?;
                                        }else if session_kind.is_some_and(|kind|kind!=ReaderAssistantKind::Conversation)||r.includes_retained_history(){
                                            // Declining the first retained-history prompt or one-shot translation closes this newly opened actor.
                                            runtime.close(session.context("Translation actor unavailable")?)?;
                                            tx.send(Event::Phase(ReaderPhase::Closing))?;
                                        }else{tx.send(Event::Phase(ReaderPhase::Ready))?;}
                                    }
                                    Command::Stop(expected)=>{if let (Some(id),Some(r))=(session,current){if r==expected{runtime.stop(id,r)?;}}}
                                    Command::Shutdown=>{}
                                }Ok(())
                            })();if let Err(error)=effect{report_reader_admission(&tx,&error);}
                        }
                    }
                    if let Some(id)=session{
                        let poll=runtime.poll(id)?;
                        if budget!=poll.budget{budget=poll.budget;tx.send(Event::Budget(budget))?;}
                        for chunk in poll.text_chunks{tx.send(Event::Chunk(chunk))?;}
                        if let Some(terminal)=poll.terminal{current=None;tx.send(Event::Terminal(terminal))?;}
                        // Closed status alone is not removal: wait until the
                        // worker has actually returned and released its profile
                        // lease before accepting another one-shot connection.
                        if poll.worker_reaped&&runtime.reap_closed(id)?{
                            session=None;session_kind=None;current=None;pending_action=None;request=None;budget=ReaderBudgetStatus::default();tx.send(Event::Budget(budget))?;
                            phase=Some(ReaderPhase::Closed);tx.send(Event::Phase(ReaderPhase::Closed))?;
                            if poll.phase==ReaderPhase::Failed{tx.send(Event::Error)?;}
                            continue;
                        }
                        let visible_phase=if matches!(poll.phase,ReaderPhase::Closed|ReaderPhase::Failed){ReaderPhase::Closing}else{poll.phase};
                        if phase!=Some(visible_phase){phase=Some(visible_phase);tx.send(Event::Phase(visible_phase))?;}
                        if poll.phase==ReaderPhase::Ready{
                            if let Some(action)=pending_action.take(){
                                if source_current(&root,&selection.source){
                                    match litshop_core::LibraryReader::open(&root).and_then(|library|runtime.prepare_archived_request(id,action,&library,retained.as_ref())){
                                        Ok(r)=>{tx.send(Event::Prompt(r.user_text().to_owned(),r.includes_retained_history().then(||r.outgoing_prompt().to_owned()),r.reviewed_history_configuration().map(str::to_owned)))?;request=Some(r);},
                                        Err(error)=>report_reader_admission(&tx,&error),
                                    }
                                }else{let _=tx.send(Event::Error);}
                            }
                        }
                    }
                }
                Ok(())
            })();
            if let Some(id)=session{
                let _=runtime.close(id);
                // Exact actor stays owned by this thread until shutdown; the
                // GUI does not block waiting for an external process.
                let deadline=Instant::now()+Duration::from_secs(10);
                while Instant::now()<deadline{
                    if runtime.reap_closed(id).unwrap_or(false){break;}std::thread::sleep(Duration::from_millis(100));
                }
            }
            run
        })();
        if result.is_err(){let _=tx.send(Event::Error);}
    });(sender,receiver)
}

pub(super) enum ReaderOwnerOutcome{Dispatched,Settings(ReaderSettingsHandoff)}
pub(super) struct ReaderSettingsHandoff{scope:uuid::Uuid,generation:u64,purpose:ReaderAssistantKind}
impl ReaderSettingsHandoff{
    /// Only after successful teardown of the exact private child. A newer
    /// dialog generation or role/source change cannot open Settings.
    pub(super) fn dispatch(self,owner:&mut Dialog,window:&mut Window,cx:&mut Context<Dialog>)->bool{
        if !window.is_window_active()||!owner.owner_current(window,cx)||self.scope!=owner.owner_gate.scope()
            ||self.generation!=owner.owner_generation||self.purpose!=owner.purpose||!owner.needs_reader_settings(){return false;}
        owner.open_reader_settings(window,cx);true
    }
}
pub(super) struct Dialog {
    owner:owned_dialog::DialogOwner<Workbench>,
    root:PathBuf,selection:Selection,
    library_epoch:std::sync::Weak<()>,child_window:u64,owner_gate:OwnerGate,owner_generation:u64,
    #[cfg(all(windows,feature="native-webview-host"))]
    native_surface:native_reader_assistant_surface::NativeReaderAssistantControl,
    active_request:Option<ReaderRequestId>,active_question:Option<String>,stop_pending:bool,awaiting_prompt:bool,
    live:Arc<AtomicBool>,sender:mpsc::Sender<Command>,receiver:mpsc::Receiver<Event>,
    focus:gpui::FocusHandle,profiles_loaded:bool,profiles:Vec<ProfileChoice>,selected:Option<usize>,purpose:ReaderAssistantKind,language:&'static str,question:Option<Entity<InputState>>,one_shot_finished:bool,
    preparing:bool,launch:Option<LaunchSummary>,prompt:Option<(String,Option<String>,Option<String>)>,phase:Option<ReaderPhase>,active_kind:Option<ReaderAssistantKind>,error:bool,
    continuing:bool,continuation_started:bool,budget:ReaderBudgetStatus,admission_denial:Option<AdmissionDenial>,
    result_guard:ResultGuard,stream:String,terminal:Option<ReaderTerminal>,cached:Option<ReaderAssistantRecord>,thread_record:Option<ReaderAssistantRecord>,pending_record:Option<(ReaderAssistantRecord,Option<u64>)>,saved:bool,saving:bool,
}
impl Drop for Dialog {fn drop(&mut self){self.live.store(false,Ordering::Release);let _=self.sender.send(Command::Shutdown);}}
fn prepare_reader_dialog_close(window:&Window,cx:&mut App,live:&AtomicBool,sender:&mpsc::Sender<Command>)->bool{
    #[cfg(all(windows,feature="native-webview-host"))]
    if !native_reader_assistant_surface::before_close(window,cx){return false;}
    if !owned_dialog::prepare_child_close(window,cx){return false;}
    live.store(false,Ordering::Release);let _=sender.send(Command::Shutdown);true
}
impl Dialog {
    fn new(owner:owned_dialog::DialogOwner<Workbench>,root:PathBuf,selection:Selection,guard:ResultGuard,purpose:ReaderAssistantKind,retained:Option<ReaderAssistantRecord>,library_epoch:std::sync::Weak<()>,w:&mut Window,cx:&mut Context<Self>)->Self{
        let live=Arc::new(AtomicBool::new(true));let (sender,receiver)=spawn_worker(root.clone(),selection.clone(),guard.clone(),live.clone(),purpose,retained.clone());
        // Caption close and the local Escape shortcut share the exact
        // owner/worker teardown. No second close control or launch.
        let close_live=live.clone();let close_sender=sender.clone();
        w.on_window_should_close(cx,move|window,cx|prepare_reader_dialog_close(window,cx,&close_live,&close_sender));
        let focus=cx.focus_handle();focus.focus(w);
        let continuing=retained.is_some();
        let language=if i18n::locale()==i18n::Locale::ZhCn{"zh-CN"}else{"en"};
        let question=reader_dialog_has_question(purpose).then(||cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("reader.assistant.question"))));
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            loop{executor.timer(Duration::from_millis(80)).await;let keep=weak.update(cx,|this,cx|this.poll(cx));if !keep.unwrap_or(false){break;}}
        }).detach();
        let dialog=Self{owner,root,selection,library_epoch,child_window:w.window_handle().window_id().as_u64(),owner_gate:OwnerGate::new(),owner_generation:1,
            #[cfg(all(windows,feature="native-webview-host"))]
            native_surface:Default::default(),
            active_request:None,active_question:None,stop_pending:false,awaiting_prompt:false,live,sender,receiver,focus,profiles_loaded:false,profiles:vec![],selected:None,purpose,language,question,one_shot_finished:false,preparing:true,launch:None,prompt:None,phase:None,active_kind:None,error:false,continuing,continuation_started:false,budget:ReaderBudgetStatus::default(),admission_denial:None,result_guard:guard,stream:String::new(),terminal:None,cached:None,thread_record:retained,pending_record:None,saved:false,saving:false};
        #[cfg(all(windows,feature="native-webview-host"))]
        dialog.start_reader_assistant_surface(w,cx);
        dialog
    }
    fn bump_owner_generation(&mut self){
        // Saturation is an explicit fail-closed retirement, never revision wrap.
        if let Some(next)=self.owner_generation.checked_add(1){self.owner_generation=next;}else{self.owner_gate.retire();}
    }
    fn invalidate_owner_offer(&mut self){self.owner_gate.invalidate();self.bump_owner_generation();}
    fn poll(&mut self,cx:&mut Context<Self>)->bool{
        let mut changed=false;
        for _ in 0..128{match self.receiver.try_recv(){
            Ok(event)=>{changed=true;
                if !matches!(&event,Event::Chunk(_)|Event::Budget(_)){self.invalidate_owner_offer();}
                match event{
                Event::Profiles(rows,default_id)=>{
                    self.profiles=rows;self.profiles_loaded=true;self.preparing=false;
                    self.selected=configured_reader_profile(&self.profiles,default_id.as_deref(),self.purpose);
                    if self.purpose==ReaderAssistantKind::Translation&&self.selected.is_some(){self.action(ReaderAssistantKind::Translation,cx);}
                },
                Event::Launch(review)=>{
                    self.launch=Some(review);self.preparing=false;
                    // Selecting the one-shot translation action is the
                    // explicit launch consent for this exact saved profile.
                    // All existing revision/source/executable checks remain.
                    if self.purpose==ReaderAssistantKind::Translation&&self.active_kind==Some(ReaderAssistantKind::Translation){self.confirm_launch(true,cx);}
                },
                Event::Prompt(p,history,config)=>{
                    self.awaiting_prompt=false;self.preparing=false;
                    if self.purpose==ReaderAssistantKind::Translation{
                        // One-shot translation may only submit its selected
                        // text envelope; never approve retained history or
                        // negotiated configuration disclosure through here.
                        if self.active_kind!=Some(ReaderAssistantKind::Translation)||history.is_some()||config.is_some(){
                            self.error=true;let _=self.sender.send(Command::Submit(false));
                        }else{self.prompt=Some((p,None,None));self.confirm_prompt(true,cx);}
                    }else{self.prompt=Some((p,history,config));}
                },
                Event::Phase(p)=>{self.phase=Some(p);self.preparing=matches!(p,ReaderPhase::Opening|ReaderPhase::Running|ReaderPhase::Closing);if p==ReaderPhase::Closed{self.active_kind=None;self.active_request=None;self.active_question=None;self.stop_pending=false;self.awaiting_prompt=false;}if p==ReaderPhase::Failed{self.error=true;}},
                Event::Request(id)=>{self.active_request=Some(id);self.stop_pending=false;},
                Event::Chunk(chunk)=>{if self.stream.len().saturating_add(chunk.len())<=256*1024{self.stream.push_str(&chunk);}},
                Event::Terminal(t)=>{
                    // An explicitly requested completed reply belongs in the
                    // selected literature unit. Persist automatically; no
                    // extra Save required. Keep the exact retry candidate if
                    // the sole writer is busy, fails, or reports conflict.
                    let completed=t.disposition==ReaderDisposition::Completed&&t.answer.is_some();
                    if self.purpose!=ReaderAssistantKind::Conversation{self.one_shot_finished=true;}
                    self.active_request=None;self.active_question=None;self.stop_pending=false;self.awaiting_prompt=false;self.terminal=Some(t);self.preparing=false;self.saved=false;self.pending_record=None;
                    if completed{self.save(cx);}
                },
                Event::Cache(record)=>{self.awaiting_prompt=false;self.cached=Some(record);self.active_kind=None;self.preparing=false;self.saved=true;self.one_shot_finished=true;},
                Event::Budget(budget)=>self.budget=budget,
                Event::AdmissionDenied(denial)=>{self.active_question=None;self.awaiting_prompt=false;self.admission_denial=Some(denial);self.preparing=false;self.launch=None;self.prompt=None;},
                Event::Error=>{self.awaiting_prompt=false;self.stop_pending=false;self.error=true;self.preparing=false;self.launch=None;self.prompt=None;}
            }},
            Err(mpsc::TryRecvError::Empty)=>break,
            Err(mpsc::TryRecvError::Disconnected)=>{self.preparing=false;self.active_request=None;self.owner_gate.retire();self.bump_owner_generation();cx.notify();return false;}
        }}
        if changed{self.bump_owner_generation();cx.notify();}true
    }
    fn can_choose_language(&self)->bool{
        self.purpose==ReaderAssistantKind::Translation&&!self.one_shot_finished&&!self.preparing&&!self.saving
            &&self.launch.is_none()&&self.prompt.is_none()&&matches!(self.phase,None|Some(ReaderPhase::Ready|ReaderPhase::Closed))
    }
    fn language_label(&self)->&'static str{
        TRANSLATION_LANGUAGES.iter().find(|(tag,_)|*tag==self.language).map(|(_,name)|*name).unwrap_or(self.language)
    }
    fn can_action(&self,purpose:ReaderAssistantKind)->bool{
        if purpose!=self.purpose||self.one_shot_finished{return false;}
        if self.continuing&&(purpose!=ReaderAssistantKind::Conversation||self.continuation_started&&matches!(self.phase,None|Some(ReaderPhase::Closed|ReaderPhase::Failed))){return false;}
        if self.awaiting_prompt||self.preparing||self.saving||self.launch.is_some()||self.prompt.is_some()||
            self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())&&!self.saved{return false;}
        match self.phase{
            Some(ReaderPhase::Ready)=>self.active_kind==Some(purpose),
            None|Some(ReaderPhase::Closed)=>self.selected.and_then(|i|self.profiles.get(i)).is_some_and(|p|p.allows(purpose)),
            _=>false,
        }
    }
    fn action(&mut self,purpose:ReaderAssistantKind,cx:&mut Context<Self>){
        let question=self.question.as_ref().map(|q|q.read(cx).value().to_string());
        self.action_with_question(purpose,question.as_deref(),cx);
    }
    fn action_with_question(&mut self,purpose:ReaderAssistantKind,question:Option<&str>,cx:&mut Context<Self>)->bool{
        if purpose!=self.purpose||self.one_shot_finished||self.preparing||self.saving||self.launch.is_some()||self.prompt.is_some(){return false;}
        if self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())&&!self.saved{return false;}
        let action=match purpose{
            ReaderAssistantKind::Translation=>ReaderAction::Translate{target_language:self.language.to_owned()},
            ReaderAssistantKind::Conversation=>{let Some(question)=question else{return false;};ReaderAction::Chat{question:question.trim().to_owned()}},
            ReaderAssistantKind::Summary=>ReaderAction::Summarize,
        };
        if let ReaderAction::Chat{question}=&action{
            if question.is_empty()||question.len()>reader_assistant_owner::MAX_QUESTION||question.contains('\0'){return false;}
        }
        let purpose=action.purpose();if !self.can_action(purpose){return false;}
        let cmd=match self.phase{
            Some(ReaderPhase::Ready)=>Command::Prepare(action,self.thread_record.clone()),
            None|Some(ReaderPhase::Closed)=>{
                let Some(profile)=self.selected.and_then(|i|self.profiles.get(i)).cloned().filter(|p|p.allows(purpose))else{return false;};
                // A new provider session does not inherit another session's
                // live context. Old records remain in the literature history.
                if !self.continuing{self.thread_record=None;}
                Command::PrepareLaunch(profile,action)
            },
            _=>return false,
        };
        self.invalidate_owner_offer();self.active_request=None;self.active_question=None;self.stop_pending=false;self.awaiting_prompt=true;self.active_kind=Some(purpose);self.preparing=true;self.error=false;self.admission_denial=None;self.stream.clear();self.cached=None;self.terminal=None;self.pending_record=None;self.saved=false;
        let sent=self.sender.send(cmd).is_ok();if !sent{self.awaiting_prompt=false;self.preparing=false;self.error=true;}cx.notify();sent
    }
    fn stop_exact(&mut self,expected:ReaderRequestId,cx:&mut Context<Self>)->bool{
        if self.phase!=Some(ReaderPhase::Running)||self.active_request!=Some(expected)||self.stop_pending{return false;}
        self.invalidate_owner_offer();
        let sent=self.sender.send(Command::Stop(expected)).is_ok();
        self.stop_pending=sent;
        if !sent{self.error=true;}
        cx.notify();sent
    }
    // Dedicated owner-only seam. It requires this exact owned child, live
    // library generation and source. Ordinary workbench routes never call it.
    fn owner_current(&self,window:&Window,cx:&mut Context<Self>)->bool{
        if !self.live.load(Ordering::Acquire)||self.child_window!=window.window_handle().window_id().as_u64()
            ||!self.owner.is_current(cx){return false;}
        let Some(epoch)=self.library_epoch.upgrade()else{return false;};
        self.owner.update_entity(cx,|owner,_|{
            owner.root==self.root&&Arc::ptr_eq(&epoch,&owner.library_open_epoch)
                &&owner.reader_assistant_current_source().as_ref()==Some(&self.selection.source)
        }).unwrap_or(false)
    }
    fn needs_reader_settings(&self)->bool{self.profiles_loaded&&self.selected.is_none()}
    fn can_retry_reader_save(&self)->bool{
        self.purpose!=ReaderAssistantKind::Translation&&!self.saved&&!self.saving
            &&self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())
    }
    fn owner_offer(&self)->OwnerOffer{
        // Translation's existing explicit selection action automatically
        // starts its one-shot request. Don't add a manual approval/composer.
        if self.needs_reader_settings(){return OwnerOffer::Settings;}
        if self.purpose==ReaderAssistantKind::Translation{return OwnerOffer::None;}
        if self.launch.is_some(){return OwnerOffer::LaunchReview;}
        if self.prompt.is_some(){return OwnerOffer::PromptReview;}
        if self.can_retry_reader_save(){return OwnerOffer::RetrySave;}
        if self.phase==Some(ReaderPhase::Running)&&!self.stop_pending{
            if let Some(id)=self.active_request{return OwnerOffer::Stop(id);}
        }
        if self.can_action(self.purpose){
            match self.purpose{ReaderAssistantKind::Conversation=>OwnerOffer::Send,ReaderAssistantKind::Summary=>OwnerOffer::Summarize,_=>OwnerOffer::None}
        }else{OwnerOffer::None}
    }
    fn owner_review_projection(&self)->Result<Option<serde_json::Value>>{
        if self.purpose==ReaderAssistantKind::Translation{return Ok(None);}
        anyhow::ensure!(!(self.launch.is_some()&&self.prompt.is_some()),"Ambiguous reader review");
        if let Some(review)=self.launch.as_ref(){return launch_review_projection(review,&self.result_guard).map(Some);}
        if let Some(review)=self.prompt.as_ref(){return prompt_review_projection(review,&self.result_guard).map(Some);}
        Ok(None)
    }
    /// Private owned child's real local review projection. Ordinary browser
    /// APIs cannot call this; no approval wire or launch data is accepted back.
    pub(super) fn owner_projection(&mut self,window:&Window,cx:&mut Context<Self>)->Result<serde_json::Value>{
        if !self.owner_current(window,cx){self.owner_gate.retire();anyhow::bail!("Reading dialog owner changed");}
        let source=match &self.selection.anchor{
            ReaderAssistantAnchor::Pdf{page,..}=>serde_json::json!({"kind":"pdf","page":page}),
            ReaderAssistantAnchor::Html{..}=>serde_json::json!({"kind":"html"}),
            ReaderAssistantAnchor::Markdown{..}|ReaderAssistantAnchor::MarkdownRendered{..}=>serde_json::json!({"kind":"markdown"}),
        };
        let checked=|text:&str,limit:usize|->Result<String>{
            anyhow::ensure!(text.len()<=limit&&!text.contains('\0'),"Reading dialog projection exceeds limit");
            self.result_guard.check_bytes(text.as_bytes())?;
            Ok(text.to_owned())
        };
        let selected=checked(&self.selection.text,16*1024)?;
        let history=committed_thread_messages(self.thread_record.as_ref());
        anyhow::ensure!(history.len()<=512&&history.iter().map(|m|m.text.len()).sum::<usize>()<=2*1024*1024,"Reading dialog history exceeds limit");
        let messages=history.iter().map(|m|->Result<serde_json::Value>{Ok(serde_json::json!({"role":m.role,"text":checked(&m.text,256*1024)?}))}).collect::<Result<Vec<_>>>()?;
        let mut question=None;let mut answer=None;
        if let Some(record)=self.cached.as_ref(){
            if let Some(m)=record.messages.last().filter(|m|m.role==ReaderAssistantRole::Assistant){answer=Some(checked(&m.text,256*1024)?);}
        }else if let Some(terminal)=self.terminal.as_ref(){
            if !terminal_already_displayed(self.thread_record.as_ref(),terminal,self.saved){
                if terminal.key.kind==ReaderAssistantKind::Conversation{question=Some(checked(&terminal.user_text,16*1024)?);}
                answer=terminal.answer.as_deref().map(|text|checked(text,256*1024)).transpose()?;
            }
        }else{
            question=self.active_question.as_deref().map(|text|checked(text,16*1024)).transpose()?;
            if !self.stream.is_empty(){answer=Some(checked(&self.stream,256*1024)?);}
        }
        let review=self.owner_review_projection()?;
        let phase=if self.needs_reader_settings(){"missing-model"}
            else if review.is_some(){"review-required"}else if self.error{"failed"}
            else if let Some(denial)=self.admission_denial{match denial{AdmissionDenial::Context=>"context-limited",AdmissionDenial::Archive=>"archive-limited"}}
            else if self.saving{"saving"}
            else if self.cached.is_some(){"completed"}
            else if self.stop_pending{"stopping"}
            else if self.phase==Some(ReaderPhase::Running)&&self.active_request.is_some(){"running"}
            else if let Some(t)=self.terminal.as_ref(){if t.disposition==ReaderDisposition::Completed&&t.answer.is_some(){"completed"}else{"incomplete"}}
            else if self.preparing||self.awaiting_prompt{"loading"}
            else if self.phase==Some(ReaderPhase::Closed){"closed"}
            else{"ready"};
        // Only measured provider context is returned; do not infer usage from
        // selected text size, configured host cap or model profile.
        let context=self.budget.context.filter(|(_,size)|*size>0)
            .map(|(used,size)|serde_json::json!({"used":used.to_string(),"size":size.to_string()}));
        let offer=self.owner_offer();
        let(scope,revision,commands)=self.owner_gate.snapshot(offer)?;
        let continuation_notice=(self.purpose==ReaderAssistantKind::Conversation&&self.continuing&&!self.one_shot_finished
            &&matches!(self.phase,None|Some(ReaderPhase::Closed))).then(||i18n::text("reader.assistant.continue-policy").to_string());
        let value=serde_json::json!({"version":1,"scope":scope,"revision":revision,"purpose":self.purpose,
            "source":source,"selectedText":selected,"messages":messages,"question":question,"answer":answer,
            "phase":phase,"commands":commands,"review":review,"continuationNotice":continuation_notice,"context":context,"cached":self.cached.is_some(),"saved":self.saved});
        anyhow::ensure!(serde_json::to_vec(&value)?.len()<=16*1024*1024,"Reading dialog projection exceeds limit");
        Ok(value)
    }
    /// Called only by an explicit user gesture on this physical, active child
    /// (the eventual owning transport must verify that gesture as well).
    /// Sending enters the existing native launch/prompt reviews; no approval
    /// is implied by a WebView command. Stop carries the actual request ID.
    pub(super) fn owner_command(&mut self,window:&Window,cx:&mut Context<Self>,raw:&[u8])->Result<ReaderOwnerOutcome>{
        if !self.owner_current(window,cx){self.owner_gate.retire();anyhow::bail!("Reading dialog owner changed");}
        anyhow::ensure!(window.is_window_active(),"Reading dialog is not active");
        let offer=self.owner_offer();
        // Review details must still be fully projectable under the current
        // guard, even if the matching approval was displayed earlier.
        if matches!(offer,OwnerOffer::LaunchReview|OwnerOffer::PromptReview){
            anyhow::ensure!(self.owner_review_projection()?.is_some(),"Reader review unavailable");
        }
        let command=self.owner_gate.consume(offer,raw)?;
        let sent=match command{
            OwnerCommand::Send(question)=>self.action_with_question(ReaderAssistantKind::Conversation,Some(&question),cx),
            OwnerCommand::Stop(id)=>self.stop_exact(id,cx),
            OwnerCommand::Summarize=>self.action_with_question(ReaderAssistantKind::Summary,None,cx),
            OwnerCommand::ConfirmLaunch(approved)=>self.confirm_launch_exact(approved,cx),
            OwnerCommand::ConfirmPrompt(approved)=>self.confirm_prompt_exact(approved,cx),
            OwnerCommand::RetrySave=>{if !self.can_retry_reader_save(){false}else{self.save(cx);true}},
            OwnerCommand::Settings=>{
                anyhow::ensure!(self.needs_reader_settings(),"Reading role settings changed");
                self.invalidate_owner_offer();
                return Ok(ReaderOwnerOutcome::Settings(ReaderSettingsHandoff{scope:self.owner_gate.scope(),
                    generation:self.owner_generation,purpose:self.purpose}));
            }
        };
        anyhow::ensure!(sent,"Reading dialog action unavailable");Ok(ReaderOwnerOutcome::Dispatched)
    }
    fn confirm_launch(&mut self,approved:bool,cx:&mut Context<Self>){let _=self.confirm_launch_exact(approved,cx);}
    fn confirm_launch_exact(&mut self,approved:bool,cx:&mut Context<Self>)->bool{
        if self.launch.take().is_none(){return false;}
        self.invalidate_owner_offer();if !approved{self.awaiting_prompt=false;}
        if approved&&self.continuing{self.continuation_started=true;}self.preparing=approved;
        let sent=self.sender.send(Command::Launch(approved)).is_ok();
        if !sent{self.preparing=false;self.awaiting_prompt=false;self.error=true;}
        cx.notify();sent
    }
    fn confirm_prompt(&mut self,approved:bool,cx:&mut Context<Self>){let _=self.confirm_prompt_exact(approved,cx);}
    fn confirm_prompt_exact(&mut self,approved:bool,cx:&mut Context<Self>)->bool{
        let Some((question,_,_))=self.prompt.take()else{return false;};self.invalidate_owner_offer();
        self.active_question=(approved&&self.purpose==ReaderAssistantKind::Conversation).then_some(question);
        self.preparing=approved;
        let sent=self.sender.send(Command::Submit(approved)).is_ok();
        if !sent{self.preparing=false;self.active_question=None;self.error=true;}
        cx.notify();sent
    }
    fn save(&mut self,cx:&mut Context<Self>){
        if self.saved||self.saving{return;}
        let Some(t)=self.terminal.as_ref().filter(|t|t.disposition==ReaderDisposition::Completed)else{return;};
        let Some(answer)=t.answer.clone()else{return;};
        let mut messages=vec![];
        if t.key.kind==ReaderAssistantKind::Conversation{messages.push(ReaderAssistantMessage{role:ReaderAssistantRole::User,text:t.user_text.clone(),created_at_ms:t.admitted_at_ms});}
        messages.push(ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:answer,created_at_ms:t.finished_at_ms});
        if self.result_guard.check_bytes(t.selected_text.as_bytes()).is_err()||messages.iter().any(|m|self.result_guard.check_bytes(m.text.as_bytes()).is_err()){self.error=true;cx.notify();return;}
        if self.pending_record.is_none(){
            let (candidate,expected)=match self.thread_record.as_ref().filter(|r|t.key.kind==ReaderAssistantKind::Conversation&&r.key==t.key){
                Some(previous)=>{let mut next=previous.clone();let expected=next.revision;(next.append_messages(messages).map(|_|next),Some(expected))},
                None=>(ReaderAssistantRecord::new(t.key.clone(),t.selected_text.clone(),messages),None)
            };
            let Ok(record)=candidate else{self.error=true;cx.notify();return;};
            self.pending_record=Some((record,expected));
        }
        let (record,expected)=self.pending_record.as_ref().expect("prepared record").clone();
        let retained=record.clone();let is_summary=record.key.kind==ReaderAssistantKind::Summary;let is_translation=record.key.kind==ReaderAssistantKind::Translation;let source=self.selection.source.clone();let root=self.root.clone();let live=self.live.clone();let guard=self.result_guard.clone();
        let (tx,rx)=futures::channel::oneshot::channel();
        let started=self.owner.update_entity(cx,move|this,cx|->Result<HistoryStamp>{
            anyhow::ensure!(this.root==root&&this.reader_assistant_current_source().as_ref()==Some(&source),"Reader selection expired");
            let stamp=this.reader_assistant.stamp(&this.root,&source);
            this.start_job(i18n::text("reader.assistant.save"),true,move|lib,control|{
                let r=guard.check_bytes(record.selected_text.as_bytes()).and_then(|_|{
                    for m in &record.messages{guard.check_bytes(m.text.as_bytes())?;}
                    // The exact same stable ID and immutable body may already
                    // have committed before an interrupted completion signal.
                    // A retry recognizes the identical receipt, never creates
                    // a duplicate record or replaces a conflicting revision.
                    if lib.load_reader_assistant(&record.key.source.unit_id,&record.id).is_ok_and(|prior|prior==record){return Ok(());}
                    lib.save_reader_assistant(&record,expected,&||live.load(Ordering::Acquire)&&!control.cancelled())
                });let _=tx.send(r.is_ok());
                r?;Ok(jobs::Outcome::default())
            },cx)?;Ok(stamp)
        });
        let stamp=match started{Ok(Ok(stamp))=>stamp,_=>{self.error=true;cx.notify();return;}};
        self.invalidate_owner_offer();self.saving=true;
        cx.spawn(async move|weak,cx|{
            let saved=rx.await.unwrap_or(false);let _=weak.update(cx,|this,cx|{
                this.invalidate_owner_offer();this.saving=false;this.saved=saved;this.error=!saved;
                if saved{this.pending_record=None;if retained.key.kind==ReaderAssistantKind::Conversation{this.thread_record=Some(retained);}}
                if saved{let _=this.owner.update_entity(cx,|owner,cx|{
                    // Durable save is independent of the current UI. Do
                    // not open/replace history on another document or after
                    // a newer navigation/close/record selection.
                    if !owner.reader_assistant.current(&stamp,&owner.root,owner.reader_assistant_current_source().as_ref()){return;}
                    if is_translation{
                        // Cache quietly. Do not change the layout or switch
                        // the reader to history on every translation.
                        if owner.reader_assistant.history_visible{owner.refresh_reader_assistant_history(cx);}
                        return;
                    }
                    if let Some(r)=owner.reader.as_mut(){r.right_open=true;r.fit_pending=r.auto_fit;}else{owner.desktop.inspector_visible=true;}
                    if is_summary{
                        owner.reader_assistant.hide_history();
                        owner.reveal_reader_assistant_summary(cx);
                    }else{
                        owner.reader_assistant.hide_summary_if_visible();
                        owner.reader_assistant.history_visible=true;
                        owner.reader_inspector.reveal_history();
                        owner.refresh_reader_assistant_history(cx);
                    }
                });}cx.notify();
            });
        }).detach();cx.notify();
    }
}
fn committed_thread_messages(record:Option<&ReaderAssistantRecord>)->&[ReaderAssistantMessage]{
    record.filter(|r|r.key.kind==ReaderAssistantKind::Conversation).map_or(&[][..],|r|r.messages.as_slice())
}
fn terminal_already_displayed(record:Option<&ReaderAssistantRecord>,terminal:&ReaderTerminal,saved:bool)->bool{
    if !saved||terminal.disposition!=ReaderDisposition::Completed||terminal.key.kind!=ReaderAssistantKind::Conversation{return false;}
    let (Some(record),Some(answer))=(record,terminal.answer.as_ref())else{return false;};
    if record.key!=terminal.key||record.selected_text!=terminal.selected_text||record.messages.len()<2{return false;}
    let pair=&record.messages[record.messages.len()-2..];
    pair[0].role==ReaderAssistantRole::User&&pair[0].text==terminal.user_text&&pair[0].created_at_ms==terminal.admitted_at_ms
        &&pair[1].role==ReaderAssistantRole::Assistant&& &pair[1].text==answer&&pair[1].created_at_ms==terminal.finished_at_ms
}
impl Dialog{
    fn open_reader_settings(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let root=self.root.clone();let epoch=self.library_epoch.clone();
        let tab=if self.purpose==ReaderAssistantKind::Translation{desktop_ui::ServiceTab::Translation}else{desktop_ui::ServiceTab::Agent};
        if self.owner.on_closed(cx,move|owner,parent,cx|{
            if owner.root!=root||epoch.upgrade().is_none_or(|v|!Arc::ptr_eq(&v,&owner.library_open_epoch)){return;}
            if let Err(error)=owner.open_service_dialog(tab,parent,cx){owner.report(Err(error),"");cx.notify();}
        }).is_err(){self.error=true;cx.notify();return;}
        #[cfg(any(target_os="linux",target_os="freebsd"))]
        self.owner.return_active_child_focus(window,cx);
        let live=self.live.clone();let sender=self.sender.clone();
        window.defer(cx,move|window,cx|{if prepare_reader_dialog_close(window,cx,&live,&sender){window.remove_window();}});
    }
    fn translation_card(&self,g:ReaderDialogGeometry,palette:ReaderGlassPalette,cx:&mut Context<Self>)->gpui::Stateful<Div>{
        let missing=self.profiles_loaded&&self.selected.is_none();
        let busy=!self.one_shot_finished&&!self.error&&self.admission_denial.is_none()&&!missing;
        let mut content=div().w(px(g.inner)).flex().flex_col().gap(px(5.));
        if missing{
            content=content.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.no-translator-model")))
                .child(Button::new("reader-translator-settings").xsmall().label(i18n::text("reader.settings.open")).on_click(cx.listener(|this,_,window,cx|this.open_reader_settings(window,cx))));
        }else if let Some(record)=self.cached.as_ref(){
            content=content.children(record.messages.iter().filter(|m|m.role==ReaderAssistantRole::Assistant).map(|m|dialog_text(g.inner,palette.ink,m.text.clone())));
        }else if let Some(t)=self.terminal.as_ref(){
            if let Some(answer)=t.answer.as_ref(){content=content.child(dialog_text(g.inner,palette.ink,answer.clone()));}
            if t.disposition!=ReaderDisposition::Completed{content=content.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.incomplete")));}
        }else if !self.stream.is_empty(){
            content=content.child(dialog_text(g.inner,palette.ink,self.stream.clone()));
        }
        if busy{
            content=content.child(dialog_secondary(g.inner,palette,i18n::text(if self.phase==Some(ReaderPhase::Running){"reader.assistant.translating"}else{"reader.assistant.translation-sending"})));
        }
        if let Some(denial)=self.admission_denial{
            content=content.child(dialog_secondary(g.inner,palette,i18n::text(match denial{AdmissionDenial::Context=>"reader.assistant.context-budget-denied",AdmissionDenial::Archive=>"reader.assistant.archive-budget-denied"})));
        }
        if self.error{content=content.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.unavailable")));}
        div().id("reader-translation-result").w_full().flex_1().min_h_0().overflow_y_scroll().px(px(g.padding)).py(px(6.)).child(content)
    }
}
impl Render for Dialog{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let g=reader_dialog_geometry(f32::from(window.viewport_size().width));
        let palette=ReaderGlassPalette::for_dark(cx.theme().mode.is_dark());
        // The component Root paints the opaque OS theme behind its view;
        // GPUI has no per-view backdrop filter. Use a neutral translucent
        // frosted tint over that root, not actual background pixels or a
        // promise that platform-level acrylic/blur is available.
        let frosted=gpui::linear_gradient(135.,
            gpui::linear_color_stop(gpui::rgba(palette.top),0.),
            gpui::linear_color_stop(gpui::rgba(palette.bottom),1.));
        if self.purpose==ReaderAssistantKind::Translation{
            return div().id("reader-translation-dialog").size_full().min_w_0().min_h_0().flex().flex_col().bg(frosted)
                .track_focus(&self.focus).tab_index(0)
                .on_key_down(cx.listener(|this,event:&gpui::KeyDownEvent,window,cx|{
                    if event.keystroke.key=="escape"&&!event.keystroke.modifiers.modified()&&this.focus.is_focused(window)&&!window.default_prevented(){
                        let live=this.live.clone();let sender=this.sender.clone();
                        window.defer(cx,move|window,cx|{if prepare_reader_dialog_close(window,cx,&live,&sender){window.remove_window();}});
                        window.prevent_default();cx.stop_propagation();
                    }
                }))
                .child(self.translation_card(g,palette,cx)).into_any_element();
        }
        let busy=self.preparing||self.saving;
        let selection_width=(g.inner-12.).max(1.);
        let mut body=div().w(px(g.width)).min_w(px(g.width)).max_w(px(g.width)).flex_shrink_0()
            .px(px(g.padding)).py(px(6.)).flex().flex_col().gap(px(5.))
            .child(div().w(px(g.inner)).min_w(px(g.inner)).max_w(px(g.inner)).flex_shrink_0().rounded_md().px(px(6.)).py(px(5.))
                .bg(gpui::rgba(palette.selection))
                .child(dialog_secondary(selection_width,palette,self.selection.text.clone()).text_color(gpui::rgb(palette.ink))));
        if !self.one_shot_finished&&(self.phase.is_none()||self.phase==Some(ReaderPhase::Closed)){
            if self.continuing{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.continue-policy")));}
            if self.profiles_loaded&&self.selected.is_none(){
                body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.no-assistant-model")))
                    .child(Button::new("reader-assistant-settings").xsmall().label(i18n::text("reader.settings.open")).on_click(cx.listener(|this,_,window,cx|this.open_reader_settings(window,cx))));
            }

        }
        // The persistent conversation is the committed local record, not
        // the transient current terminal. Keep it visible across the next
        // reviewed question, streaming answer, cancel or failed save.
        body=body.children(committed_thread_messages(self.thread_record.as_ref()).iter().map(|message|dialog_message(g.inner,palette,message)));
        if let Some(review)=self.launch.as_ref(){
            // Each item remains complete and wrapping in the scrolling body;
            // the exact approval action stays in the non-scrolling footer.
            body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.launch-review")))
                .child(dialog_text(g.inner,palette.ink,approval_visible(&review.name)))
                .child(dialog_secondary(g.inner,palette,review.program.clone()))
                .child(dialog_secondary(g.inner,palette,approval_visible(&serde_json::to_string(&review.args).unwrap_or_else(|_|format!("{:?}",review.args)))))
                .child(dialog_secondary(g.inner,palette,review.digest.clone()).font_family("monospace"))
                .child(dialog_secondary(g.inner,palette,approval_visible(&review.route)))
                .children(review.auxiliaries.iter().map(|s|dialog_secondary(g.inner,palette,s.clone())))
                .children(review.model.as_ref().map(|s|dialog_secondary(g.inner,palette,approval_visible(s))))
                .children(review.persistent_auth.then(||dialog_secondary(g.inner,palette,i18n::text("reader.assistant.auth-review"))));
        }else if let Some((prompt,history_wire,config))=self.prompt.as_ref(){
            body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.prompt-review"))).child(dialog_text(g.inner,palette.ink,approval_visible(prompt)));
            if let Some(config)=config{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.history-current-config"))).child(dialog_text(g.inner,palette.ink,approval_visible(config)));}
            if let Some(wire)=history_wire{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.history-egress-review")))
                .child(dialog_text(g.inner,palette.ink,approval_visible(wire)));}
        }else{
            if let Some(record)=self.cached.as_ref(){
                body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.cached"))).children(record.messages.iter().map(|m|dialog_text(g.inner,palette.ink,m.text.clone())));
            }else if let Some(t)=self.terminal.as_ref(){
                if !terminal_already_displayed(self.thread_record.as_ref(),t,self.saved){
                    if t.key.kind==ReaderAssistantKind::Conversation{body=body.child(dialog_text(g.inner,palette.ink,t.user_text.clone()));}
                    body=body.children(t.answer.as_ref().map(|answer|dialog_text(g.inner,palette.ink,answer.clone())));
                }
                if t.disposition==ReaderDisposition::Completed&&t.answer.is_some(){
                    if self.saved||self.saving{
                        body=body.child(dialog_secondary(g.inner,palette,i18n::text(if self.saved{"reader.assistant.saved"}else{"reader.assistant.saving"})));
                    }else{
                        body=body.child(div().w_full().flex_shrink_0().flex().justify_end().child(Button::new("reader-assistant-retry").xsmall().h(px(24.)).label(i18n::compact("reader.assistant.retry")).on_click(cx.listener(|this,_,_,cx|this.save(cx)))));
                    }
                }else{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.incomplete")));}
            }else if !self.stream.is_empty(){body=body.child(dialog_text(g.inner,palette.ink,self.stream.clone()));}
            if busy{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.loading")));}
            if let Some(denial)=self.admission_denial{
                body=body.child(dialog_secondary(g.inner,palette,i18n::text(match denial{
                    AdmissionDenial::Context=>"reader.assistant.context-budget-denied",
                    AdmissionDenial::Archive=>"reader.assistant.archive-budget-denied",
                })));
            }
            if self.error{body=body.child(dialog_secondary(g.inner,palette,i18n::text("reader.assistant.unavailable")));}
        }
        let enable_action=self.can_action(self.purpose);
        let running=self.phase==Some(ReaderPhase::Running);
        // A review has one exact pair of actions, not disabled composer
        // controls below a second scrolling confirmation row.

        let footer=div().w(px(g.width)).min_w(px(g.width)).max_w(px(g.width)).flex_shrink_0().flex().flex_col().gap(px(4.))
            .px(px(g.padding)).py(px(6.)).border_t_1().border_color(gpui::rgba(palette.edge))
            .children(matches!(self.phase,Some(ReaderPhase::Ready|ReaderPhase::Running)).then(||{
                let usage=self.budget.context.map_or_else(||"—".to_owned(),|(used,size)|format!("{used} / {size}"));
                let host=self.budget.host_limit.map_or_else(||"—".to_owned(),|n|n.to_string());
                dialog_secondary(g.inner,palette,format!("{}  {} · {}  {}",i18n::text("reader.assistant.context-usage"),usage,i18n::text("reader.assistant.host-limit"),host))
                    .w(px(g.inner)).min_w(px(g.inner)).max_w(px(g.inner)).flex_shrink_0()
            }));
        let footer=if self.launch.is_some(){
            footer.child(div().w(px(g.inner)).min_w_0().flex().items_center().justify_end().gap(px(g.gap))
                .child(Button::new("reader-assistant-deny-launch").xsmall().h(px(24.)).label(i18n::compact("reader.assistant.cancel")).on_click(cx.listener(|this,_,_,cx|this.confirm_launch(false,cx))))
                .child(Button::new("reader-assistant-allow-launch").xsmall().h(px(24.)).label(i18n::compact("reader.assistant.allow")).on_click(cx.listener(|this,_,_,cx|this.confirm_launch(true,cx)))))
        }else if self.prompt.is_some(){
            footer.child(div().w(px(g.inner)).min_w_0().flex().items_center().justify_end().gap(px(g.gap))
                .child(Button::new("reader-assistant-deny-prompt").xsmall().h(px(24.)).label(i18n::compact("reader.assistant.cancel")).on_click(cx.listener(|this,_,_,cx|this.confirm_prompt(false,cx))))
                .child(Button::new("reader-assistant-allow-prompt").xsmall().h(px(24.)).label(i18n::compact("reader.assistant.allow")).on_click(cx.listener(|this,_,_,cx|this.confirm_prompt(true,cx)))))
        }else{
            // Only the Assistant has an editable question input. Translation
            // has a finite language menu and explicit one-shot action; the
            // independent summary action never inherits either input.
            let purpose=self.purpose;
            let action=if running{
                Some(Button::new("reader-assistant-stop").xsmall().h(px(24.)).w(px(if purpose==ReaderAssistantKind::Conversation{26.}else{g.action}))
                    .when(purpose==ReaderAssistantKind::Conversation,|b|b.child(ds::icon("pause",ds::INK,16.)))
                    .when(purpose!=ReaderAssistantKind::Conversation,|b|b.label(i18n::compact("reader.assistant.stop")))
                    .disabled(self.active_request.is_none()||self.stop_pending).on_click(cx.listener(|this,_,_,cx|{if let Some(id)=this.active_request{this.stop_exact(id,cx);}})) )
            }else if !self.one_shot_finished{
                let (id,label)=match purpose{
                    ReaderAssistantKind::Translation=>("reader-assistant-translate","reader.assistant.translate"),
                    ReaderAssistantKind::Conversation=>("reader-assistant-chat","reader.assistant.chat"),
                    ReaderAssistantKind::Summary=>("reader-assistant-summarize","reader.assistant.summarize"),
                };
                Some(Button::new(id).xsmall().h(px(24.)).w(px(if purpose==ReaderAssistantKind::Summary{g.inner.min(126.)}else if purpose==ReaderAssistantKind::Conversation{26.}else{g.action}))
                    .disabled(!enable_action)
                    .when(purpose==ReaderAssistantKind::Conversation,|b|b.child(ds::icon("send",ds::INK,16.)))
                    .when(purpose!=ReaderAssistantKind::Conversation,|b|b.label(i18n::compact(label))).on_click(cx.listener(move|this,_,_,cx|this.action(purpose,cx))))
            }else{None};
            match purpose{
                ReaderAssistantKind::Translation=>{
                    let label=self.language_label();
                    let language=if self.one_shot_finished{
                        dialog_secondary(g.inner,palette,label).into_any_element()
                    }else{
                        let weak=cx.weak_entity();
                        Button::new("reader-translation-language").xsmall().h(px(24.)).w(px(g.question))
                            .disabled(!self.can_choose_language()).label(label).dropdown_menu(move|mut menu,_,_|{
                                for &(tag,name) in TRANSLATION_LANGUAGES{
                                    let weak=weak.clone();
                                    menu=menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{
                                        let _=weak.update(cx,|this,cx|{if this.can_choose_language(){this.language=tag;cx.notify();}});
                                    }));
                                }menu
                            }).into_any_element()
                    };
                    footer.child(div().w(px(g.inner)).min_w_0().flex().items_center().gap(px(g.gap)).child(language).children(action))
                }
                ReaderAssistantKind::Conversation=>{
                    let can_type=self.selected.is_some()||!self.profiles_loaded;
                    if let Some(question)=self.question.as_ref().filter(|_|can_type){
                        let mut input=Input::new(question).xsmall().h(px(26.)).text_size(px(11.5));
                        if let Some(button)=action{input=input.suffix(button);}
                        footer.child(div().w(px(g.inner)).min_w_0().child(input))
                    }else{div()}
                },
                ReaderAssistantKind::Summary=>if let Some(action)=action{
                    footer.child(div().w(px(g.inner)).min_w_0().flex().items_center().justify_end().child(action))
                }else{div()},
            }
        };
        div().id("reader-assistant-dialog").size_full().min_w_0().min_h_0().flex().flex_col().overflow_hidden().bg(frosted).text_color(gpui::rgb(palette.ink))
            .track_focus(&self.focus).tab_index(0)
            .on_key_down(cx.listener(|this,event:&gpui::KeyDownEvent,window,cx|{
                if event.keystroke.key!="escape"||event.keystroke.modifiers.modified()||window.default_prevented()
                    ||!this.focus.contains_focused(window,cx){return;}
                // Let the question input (including IME/selection) and any
                // active popup handle Escape. Only the bare dialog focus
                // is an unconditional shortcut to close this owned window.
                if !this.focus.is_focused(window){return;}
                let live=this.live.clone();let sender=this.sender.clone();
                window.defer(cx,move|window,cx|{
                    if prepare_reader_dialog_close(window,cx,&live,&sender){window.remove_window();}
                });
                window.prevent_default();cx.stop_propagation();
            }))
            .child(div().id("reader-assistant-dialog-body").w(px(g.width)).min_w(px(g.width)).max_w(px(g.width)).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().child(body))
            .child(footer).into_any_element()
    }
}

#[cfg(test)]
mod compact_reader_dialog_tests{
    use super::*;
    #[test]
    fn angular_review_projection_is_complete_and_uses_existing_visible_escaping()->Result<()>{
        let guard=ResultGuard::default();
        let review=LaunchSummary{name:"Local reader".into(),program:"reader.exe".into(),route:"Direct network".into(),
            digest:"a".repeat(64),args:vec!["--test".into(),"complete argument".into()],persistent_auth:true,
            auxiliaries:vec![format!("helper.exe · {}","b".repeat(64))],model:Some("model".into())};
        let value=launch_review_projection(&review,&guard)?;
        assert_eq!(value["program"],serde_json::json!("reader.exe"));
        assert_eq!(value["arguments"],serde_json::json!(approval_visible(&serde_json::to_string(&review.args)?)));
        assert_eq!(value["digest"],serde_json::json!(review.digest));
        let config=serde_json::json!({"reported_model":"model"}).to_string();
        let prompt=("question\nnext".into(),Some("complete previous conversation <quoted>".into()),Some(config.clone()));
        let projected=prompt_review_projection(&prompt,&guard)?;
        assert_eq!(projected["question"],serde_json::json!(approval_visible(&prompt.0)));
        assert_eq!(projected["history"],serde_json::json!(approval_visible(prompt.1.as_ref().unwrap())));
        assert_eq!(projected["configuration"],serde_json::json!(approval_visible(&config)));
        Ok(())
    }
    #[test]
    fn angular_review_projection_refuses_hidden_credentials_and_truncation(){
        let guard=ResultGuard::default();
        let forbidden=b"secret-value".to_vec();
        guard.replace_matcher(Arc::new(move|bytes|bytes.windows(forbidden.len()).any(|part|part==forbidden.as_slice())));
        assert!(reviewed_text(&guard,"prefix secret-value suffix",1024,1024,true).is_err());
        assert!(reviewed_text(&guard,"long\ncontrol",4,1024,true).is_err());
        assert!(reviewed_text(&guard,"\n",16,1,true).is_err());
        let review=("question".into(),None,Some(r#"{"reported_model":"secret-value"}"#.into()));
        assert!(prompt_review_projection(&review,&guard).is_err());
    }

    #[test]
    fn reader_role_requires_explicit_default_and_never_selects_another_role(){
        let profile=|id:&str,translate:bool|ProfileChoice{id:id.into(),revision:1,name:id.into(),model:Some("model".into()),translate,assist:true};
        let rows=[profile("assistant",false),profile("translator",true)];
        let tr=ReaderAssistantKind::Translation;let assistant=ReaderAssistantKind::Conversation;
        assert_eq!(configured_reader_profile(&rows,None,tr),None);
        assert_eq!(configured_reader_profile(&rows,Some("assistant"),tr),None);
        assert_eq!(configured_reader_profile(&rows,Some("translator"),tr),Some(1));
        assert_eq!(configured_reader_profile(&rows,Some("assistant"),assistant),Some(0));
        assert_eq!(configured_reader_profile(&rows[1..],None,tr),None);
    }
    #[test]
    fn missing_model_notice_requires_loaded_empty_role_candidates(){
        for purpose in [ReaderAssistantKind::Translation,ReaderAssistantKind::Conversation,ReaderAssistantKind::Summary]{
            assert_eq!(missing_reader_model_key(purpose,false,0),None);
            assert_eq!(missing_reader_model_key(purpose,true,1),None);
        }
        assert_eq!(missing_reader_model_key(ReaderAssistantKind::Translation,true,0),Some("reader.assistant.no-translator-model"));
        for purpose in [ReaderAssistantKind::Conversation,ReaderAssistantKind::Summary]{
            assert_eq!(missing_reader_model_key(purpose,true,0),Some("reader.assistant.no-assistant-model"));
        }
    }
    #[test]
    fn reader_dialog_modes_split_translation_input_and_selection_actions(){
        let actions=reader_selection_actions();
        assert_eq!(actions.map(|(kind,_,_,_)|kind),[ReaderAssistantKind::Translation,ReaderAssistantKind::Conversation,ReaderAssistantKind::Summary]);
        assert_ne!(actions[0].1,actions[1].1);assert_ne!(actions[1].1,actions[2].1);assert_ne!(actions[0].1,actions[2].1);
        assert!(!reader_dialog_has_question(ReaderAssistantKind::Translation));
        assert!(reader_dialog_has_question(ReaderAssistantKind::Conversation));
        assert!(!reader_dialog_has_question(ReaderAssistantKind::Summary));
        assert!(READER_ONE_SHOT_WIDTH<READER_DIALOG_WIDTH);
        assert!(TRANSLATION_LANGUAGES.iter().any(|(tag,_)|*tag=="zh-CN")&&TRANSLATION_LANGUAGES.iter().any(|(tag,_)|*tag=="en"));
        let tags=TRANSLATION_LANGUAGES.iter().map(|(tag,_)|*tag).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(tags.len(),TRANSLATION_LANGUAGES.len());
    }
    #[test]
    fn reader_dialog_compact_width_and_control_rows_fit_measured_viewport(){
        assert!((360. ..=400.).contains(&READER_DIALOG_WIDTH));
        assert!(READER_DIALOG_WIDTH<490.&&READER_DIALOG_HEIGHT<360.);
        for width in [100.,240.,READER_DIALOG_MIN_WIDTH,READER_DIALOG_WIDTH,400.,490.]{
            let g=reader_dialog_geometry(width);
            assert!((g.inner+2.*g.padding-g.width).abs()<0.01);
            assert!(g.action>0.&&g.question>0.);
            assert!((g.question+g.action+g.gap-g.inner).abs()<0.01);
        }
    }
    fn luminance(rgb:u32)->f64{
        let channel=|shift:u32|{let v=((rgb>>shift)&255)as f64/255.;
            if v<=0.04045{v/12.92}else{((v+0.055)/1.055).powf(2.4)}};
        0.2126*channel(16)+0.7152*channel(8)+0.0722*channel(0)
    }
    fn composite(tint:u32,back:u32)->u32{
        let a=(tint&255)as f64/255.;
        [0u32,8,16].into_iter().fold(0,|out,shift|{
            let front=((tint>>(shift+8))&255)as f64;
            let back=((back>>shift)&255)as f64;
            out|(((front*a+back*(1.-a)).round()as u32)<<shift)
        })
    }
    #[test]
    fn reader_dialog_glass_text_remains_readable_over_dark_or_light_backing(){
        for dark in [false,true]{
            let p=ReaderGlassPalette::for_dark(dark);
            for tint in [p.top,p.bottom,p.selection,p.selected,p.hover]{
                assert!((tint&255)<255,"tint must retain actual alpha in the composited UI");
                for backdrop in [0x000000,0xffffff]{
                    let bg=luminance(composite(tint,backdrop));
                    for color in [p.ink,p.secondary]{
                        let fg=luminance(color);
                        assert!((fg.max(bg)+0.05)/(fg.min(bg)+0.05)>=4.5,"insufficient text contrast");
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod persistent_history_tests{
    use super::*;
    fn source()->ReaderAssistantSource{
        ReaderAssistantSource{unit_id:uuid::Uuid::new_v4().to_string(),attachment_id:uuid::Uuid::new_v4().to_string(),
            attachment_version:1,delta_id:None,sha256:"a".repeat(64)}
    }
    fn pair(question:&str,answer:&str,at:u64)->Vec<ReaderAssistantMessage>{
        vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:question.into(),created_at_ms:at},
            ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:answer.into(),created_at_ms:at+1}]
    }
    fn record(source:&ReaderAssistantSource,label:&str)->Result<ReaderAssistantRecord>{
        let text="Selected text";
        let key=ReaderAssistantKey::new(source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:text.len() as u64},text,None,"b".repeat(64),ReaderAssistantKind::Conversation)?;
        ReaderAssistantRecord::new(key,text.into(),pair(label,"First answer",1))
    }
    fn listing(root:&Path,source:&ReaderAssistantSource,records:&[&ReaderAssistantRecord])->Result<ReaderAssistantUi>{
        let mut v=ReaderAssistantUi{history_visible:true,..Default::default()};let stamp=v.begin_refresh(root,source);
        let rows=records.iter().map(|r|r.descriptor()).collect::<Result<Vec<_>>>()?;
        assert!(v.finish_refresh(&stamp,root,Some(source),Ok(rows)));
        Ok(v)
    }
    #[test]
    fn selection_summary_projection_filters_other_records_and_fences_stale_source()->Result<()>{
        let root=Path::new("fixture/library");let source=source();let other=record(&source,"Conversation")?;
        let key=ReaderAssistantKey::new(source.clone(),other.key.anchor.clone(),&other.selected_text,None,"c".repeat(64),ReaderAssistantKind::Summary)?;
        let summary=ReaderAssistantRecord::new(key,other.selected_text.clone(),vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"Actual selection summary".into(),created_at_ms:1}])?;
        let rows=vec![other.descriptor()?,summary.descriptor()?];
        let history=listing(root,&source,&[&other,&summary])?;
        assert_eq!(history.rows.iter().map(|r|r.id.as_str()).collect::<Vec<_>>(),vec![other.id.as_str()]);
        let mut v=ReaderAssistantUi{summary_visible:true,..Default::default()};let list=v.begin_refresh(root,&source);
        assert!(v.finish_refresh(&list,root,Some(&source),Ok(rows.clone())));
        assert_eq!(v.rows.iter().map(|r|r.id.as_str()).collect::<Vec<_>>(),vec![summary.id.as_str()]);
        assert!(v.begin_record(root,&source,other.id.clone(),other.revision).is_none());
        let read=v.begin_record(root,&source,summary.id.clone(),summary.revision).unwrap();let mut changed=source.clone();changed.attachment_version+=1;
        assert!(!v.finish_record(&read,root,Some(&changed),Ok(summary.clone())));
        v.hide_history();assert!(!v.finish_record(&read,root,Some(&source),Ok(summary.clone())));
        v.summary_visible=true;let list=v.begin_refresh(root,&source);
        assert!(v.finish_refresh(&list,root,Some(&source),Ok(rows)));
        let read=v.begin_record(root,&source,summary.id.clone(),summary.revision).unwrap();
        assert!(v.finish_record(&read,root,Some(&source),Ok(summary.clone())));
        assert_eq!(v.record.as_ref(),Some(&summary));Ok(())
    }
    #[test]
    fn reader_history_latest_record_open_wins_and_stale_failure_is_inert()->Result<()>{
        let root=Path::new("fixture/library");let source=source();let first=record(&source,"First question")?;let second=record(&source,"Second question")?;
        let mut v=listing(root,&source,&[&first,&second])?;
        let a=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();
        let b=v.begin_record(root,&source,second.id.clone(),second.revision).unwrap();
        assert!(!v.finish_record(&a,root,Some(&source),Ok(first.clone())));
        assert!(!v.finish_record(&a,root,Some(&source),Err(anyhow::anyhow!("stale failed load"))));
        assert!(!v.error&&v.record.is_none());
        assert!(v.finish_record(&b,root,Some(&source),Ok(second.clone())));
        assert_eq!(v.record.as_ref(),Some(&second));
        assert!(!v.finish_record(&a,root,Some(&source),Ok(first)));
        assert_eq!(v.record.as_ref(),Some(&second));
        assert!(!v.finish_record(&b,root,Some(&source),Err(anyhow::anyhow!("duplicate completion"))));
        assert!(!v.error);Ok(())
    }
    #[test]
    fn reader_history_back_close_reopen_and_save_completion_require_exact_view()->Result<()>{
        let root=Path::new("fixture/library");let other=Path::new("fixture/other-library");let source=source();let mut replacement=source.clone();replacement.attachment_version+=1;
        let first=record(&source,"First question")?;let mut v=listing(root,&source,&[&first])?;
        let save=v.stamp(root,&source);assert!(v.current(&save,root,Some(&source)));
        assert!(!v.current(&save,other,Some(&source))&&!v.current(&save,root,Some(&replacement)));
        let load=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();
        assert!(!v.current(&save,root,Some(&source)),"newer detail selection outranks save refresh");
        assert!(!v.finish_record(&load,other,Some(&source),Ok(first.clone())));
        assert!(!v.finish_record(&load,root,Some(&replacement),Ok(first.clone())));
        v.back();assert!(!v.finish_record(&load,root,Some(&source),Ok(first.clone())));
        assert!(v.record.is_none()&&!v.error);
        let load=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();let save=v.stamp(root,&source);
        v.hide_history();assert!(!v.finish_record(&load,root,Some(&source),Ok(first.clone())));
        assert!(!v.current(&save,root,Some(&source)),"late save must not reopen owner-hidden history");
        v.history_visible=true;let list=v.begin_refresh(root,&source);v.hide_history();
        assert!(!v.finish_refresh(&list,root,Some(&source),Ok(vec![first.descriptor()?])));
        v.history_visible=true;let list=v.begin_refresh(root,&source);
        assert!(v.finish_refresh(&list,root,Some(&source),Ok(vec![first.descriptor()?])));
        let load=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();let save=v.stamp(root,&source);
        v.clear();v.history_visible=true;let fresh=v.begin_refresh(root,&source);
        assert!(!v.current(&save,root,Some(&source)),"same document reopened is not original display generation");
        assert!(!v.finish_record(&load,root,Some(&source),Ok(first.clone())));
        assert!(v.finish_refresh(&fresh,root,Some(&source),Ok(vec![first.descriptor()?])));
        let load=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();
        let mut stale=first.clone();stale.revision+=1;
        assert!(v.finish_record(&load,root,Some(&source),Ok(stale)));assert!(v.error&&v.record.is_none());
        Ok(())
    }
    #[test]
    fn generic_sidebar_hide_invalidates_save_and_read_even_before_history_opens()->Result<()>{
        let root=Path::new("fixture/library");let source=source();let first=record(&source,"Question")?;
        let mut v=ReaderAssistantUi::default();
        let save=v.stamp(root,&source);assert!(!v.history_visible&&v.pending_read.is_none());
        v.sidebar_visibility_changed(true);assert!(v.current(&save,root,Some(&source)),"opening ordinary inspector is not a hide");
        v.sidebar_visibility_changed(false);assert!(!v.current(&save,root,Some(&source)),"late save cannot reopen explicitly hidden ordinary sidebar");
        v=listing(root,&source,&[&first])?;
        let read=v.begin_record(root,&source,first.id.clone(),first.revision).unwrap();let save=v.stamp(root,&source);
        v.sidebar_visibility_changed(false);
        assert!(!v.history_visible&&v.pending_read.is_none());
        assert!(!v.current(&save,root,Some(&source))&&!v.finish_record(&read,root,Some(&source),Ok(first)));
        Ok(())
    }

    #[test]
    fn reader_persistent_messages_survive_next_turn_and_terminal_is_not_duplicated()->Result<()>{
        let source=source();let mut thread=record(&source,"First question")?;
        let terminal=ReaderTerminal{request:ReaderRequestId{session:uuid::Uuid::new_v4(),request:uuid::Uuid::new_v4(),turn:2},
            key:thread.key.clone(),selected_text:thread.selected_text.clone(),user_text:"Second question".into(),answer:Some("Second answer".into()),
            disposition:ReaderDisposition::Completed,cache_reusable:false,admitted_at_ms:3,finished_at_ms:4};
        // Same committed thread projection has no dependency on a current
        // terminal: it is used before review and during the next stream.
        assert_eq!(committed_thread_messages(Some(&thread)),pair("First question","First answer",1).as_slice());
        assert!(!terminal_already_displayed(Some(&thread),&terminal,false));
        assert!(!terminal_already_displayed(Some(&thread),&terminal,true),"a matching key alone is not a persisted terminal");
        thread.append_messages(pair("Second question","Second answer",3))?;
        assert_eq!(committed_thread_messages(Some(&thread)).len(),4);
        assert!(terminal_already_displayed(Some(&thread),&terminal,true));
        assert!(!terminal_already_displayed(Some(&thread),&terminal,false));
        let mut another=terminal;another.user_text="Different question".into();
        assert!(!terminal_already_displayed(Some(&thread),&another,true));
        let key=ReaderAssistantKey::new(source,thread.key.anchor.clone(),&thread.selected_text,Some("en".into()),"c".repeat(64),ReaderAssistantKind::Translation)?;
        let translation=ReaderAssistantRecord::new(key,thread.selected_text.clone(),vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"Translation".into(),created_at_ms:1}])?;
        assert!(committed_thread_messages(Some(&translation)).is_empty());Ok(())
    }
}
