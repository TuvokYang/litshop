//! Owner-scoped reading assistant. The worker owns the ACP adapter; the
//! document pane never executes a model or accepts an unreviewed prompt.
use super::*;
use crate::reader_assistant_selection::Selection;
use gpui_component::{Disableable,Sizable,button::Button};
use crate::{design_system as ds,i18n,owned_dialog};
use litshop_core::reader_assistant::{ReaderAssistantAnchor,ReaderAssistantDescriptor,ReaderAssistantKind,ReaderAssistantKey,ReaderAssistantMessage,ReaderAssistantRecord,ReaderAssistantRole,ReaderAssistantSource};
use litshop_research::reader_assistant_runtime::{ReaderAction,ReaderAssistantLaunch,ReaderAssistantRuntime,ReaderDisposition,ReaderPhase,ReaderPromptReview,ReaderRequestId,ReaderTerminal,ReaderSaveAuthority,ReaderCacheNoticeStamp,ReaderModelTransitionOutcome,ReaderRetainedLaunchReview,ReaderRetainedConfigurationChanged,ReaderTransitionConfigurationUnchanged,reader_profile_eligible};
use litshop_plugins::{agent_profiles::{AgentRegistry,ConfigValue},execution_result_guard::ResultGuard,agent_settings_projection::reader_maintenance::{ConfigNotice,ConfigStamp,ConfigWarning}};

// GPUI's scroll content must have an explicit cross-axis width. A
// min-content text measure otherwise collapses to single glyph columns in
// the narrow inspector. These blocks consume available width and never
// shrink vertically: only the bounded viewport scrolls.
fn assistant_text(text:impl Into<SharedString>)->Div{
    div().w_full().min_w_0().flex_shrink_0().whitespace_normal().text_sm().line_height(px(20.)).child(text.into())
}
fn assistant_muted(text:impl Into<SharedString>)->Div{
    assistant_text(text).text_color(rgb(ds::MUTED))
}
fn assistant_selection(text:impl Into<SharedString>)->Div{
    assistant_muted(text).text_xs().line_height(px(18.))
}
fn assistant_message(message:&ReaderAssistantMessage)->Div{
    div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap_1()
        .child(assistant_muted(i18n::text(match message.role{ReaderAssistantRole::User=>"reader.assistant.question",ReaderAssistantRole::Assistant=>"reader.assistant.answer"})))
        .child(assistant_text(message.text.clone()))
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
fn generation_boundary(record:&ReaderAssistantRecord,index:usize)->bool{
    record.model_transitions().iter().any(|step|step.retained_message_count() as usize==index)
}
fn history_generation_messages(width:f32,record:&ReaderAssistantRecord)->Vec<Div>{
    let mut rows=Vec::new();
    for (index,message) in record.messages.iter().enumerate(){
        if generation_boundary(record,index){rows.push(history_muted(width,i18n::text("reader.assistant.generation-boundary")));}
        rows.push(history_message(width,message));
    }
    rows
}
fn dialog_generation_messages(record:Option<&ReaderAssistantRecord>)->Vec<Div>{
    let mut rows=Vec::new();
    if let Some(record)=record.filter(|r|r.key.kind==ReaderAssistantKind::Conversation){
        for (index,message) in record.messages.iter().enumerate(){
            if generation_boundary(record,index){rows.push(assistant_muted(i18n::text("reader.assistant.generation-boundary")));}
            rows.push(assistant_message(message));
        }
    }
    rows
}
fn assistant_history_button(id:impl Into<ElementId>,text:i18n::ActionText)->Stateful<Div>{
    button(id,text).flex_shrink_0().whitespace_nowrap().line_height(px(18.))
}
#[derive(Default)]
pub(crate) struct ReaderAssistantUi {
    pub history_visible:bool,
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
    pub(super) fn hide_history(&mut self){self.back();self.history_visible=false;}
    pub(super) fn sidebar_visibility_changed(&mut self,visible:bool){
        // Even if history has not yet opened, a genuine owner hide must
        // supersede a save's previously captured auto-refresh witness.
        if !visible{self.hide_history();}
    }
    fn begin_refresh(&mut self,root:&Path,source:&ReaderAssistantSource)->HistoryStamp{
        self.back();self.source=Some(source.clone());self.rows.clear();self.loading=true;self.stamp(root,source)
    }
    fn finish_refresh(&mut self,stamp:&HistoryStamp,root:&Path,current:Option<&ReaderAssistantSource>,rows:Result<Vec<ReaderAssistantDescriptor>>)->bool{
        if !self.history_visible||!self.current(stamp,root,current)||self.source.as_ref()!=Some(&stamp.source){return false;}
        self.loading=false;
        match rows{Ok(rows)=>self.rows=rows,Err(_)=>self.error=true}true
    }
    fn begin_record(&mut self,root:&Path,source:&ReaderAssistantSource,id:String,revision:u64)->Option<RecordRead>{
        if !self.history_visible||self.source.as_ref()!=Some(source)||!self.rows.iter().any(|r|r.id==id&&r.revision==revision&&r.key.source==*source){return None;}
        self.back();let read=RecordRead{stamp:self.stamp(root,source),id,revision};self.pending_read=Some(read.clone());Some(read)
    }
    fn finish_record(&mut self,read:&RecordRead,root:&Path,current:Option<&ReaderAssistantSource>,record:Result<ReaderAssistantRecord>)->bool{
        if !self.history_visible||!self.current(&read.stamp,root,current)||self.pending_read.as_ref()!=Some(read){return false;}
        self.pending_read=None;
        match record{Ok(record) if record.key.source==read.stamp.source&&record.id==read.id&&record.revision==read.revision=>self.record=Some(record),_=>self.error=true}true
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
    pub(super) fn open_reader_assistant(&mut self,selection:Selection,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.reader_assistant_current_source().as_ref()==Some(&selection.source),"Selection has expired");
        // Retain the precise source under a modal owner. Provider and prompt
        // review are completed in the small independent child, not implied by
        // picking an annotation or opening this window.
        let root=self.root.clone();let guard=crate::agent_ui::shared_reader_result_guard(cx);
        let spec=owned_dialog::DialogSpec::new(i18n::text("reader.assistant.open"),490.,360.).icon("chat").min_size(420.,320.);
        owned_dialog::open(window,cx,spec,move|owner,w,cx|Dialog::new(owner,root,selection,guard,None,w,cx))?;
        Ok(())
    }
    fn continue_reader_assistant(&mut self,id:&str,revision:u64,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let source=self.reader_assistant_current_source().context("Reader closed")?;
        let record=self.reader_assistant.record.as_ref().filter(|r|self.reader_assistant.history_visible&&r.id==id&&r.revision==revision
            &&r.key.source==source&&r.key.kind==ReaderAssistantKind::Conversation).context("Reading conversation changed")?.clone();
        let selection=Selection::new(source,record.key.anchor.clone(),record.selected_text.clone())?;
        let root=self.root.clone();let guard=crate::agent_ui::shared_reader_result_guard(cx);
        let spec=owned_dialog::DialogSpec::new(i18n::text("reader.assistant.continue"),490.,360.).icon("chat").min_size(420.,320.);
        // No provider starts until the existing owner launch review.
        owned_dialog::open(window,cx,spec,move|owner,w,cx|Dialog::new(owner,root,selection,guard,Some(record),w,cx))?;Ok(())
    }
    pub(super) fn toggle_reader_assistant_history(&mut self,cx:&mut Context<Self>){
        if self.reader_assistant.history_visible {
            self.reader_assistant.hide_history();cx.notify();return;
        }
        self.reader_assistant.history_visible=true;
        if let Some(r)=self.reader.as_mut(){r.right_open=true;r.fit_pending=r.auto_fit;}else{self.desktop.inspector_visible=true;}
        self.refresh_reader_assistant_history(cx);
    }
    fn refresh_reader_assistant_history(&mut self,cx:&mut Context<Self>){
        let Some(source)=self.reader_assistant_current_source()else{return;};
        let stamp=self.reader_assistant.begin_refresh(&self.root,&source);
        let root=self.root.clone();let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            let source_for_job=source.clone();let root_for_job=root.clone();
            let rows=executor.spawn(async move{litshop_core::LibraryReader::open(root_for_job)?.list_reader_assistant(&source_for_job)}).await;
            let _=weak.update(cx,|this,cx|{
                let current=this.reader_assistant_current_source();
                if this.reader_assistant.finish_refresh(&stamp,&this.root,current.as_ref(),rows){cx.notify();}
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
                if this.reader_assistant.history_visible&&this.reader_assistant.current(&stamp,&this.root,this.reader_assistant_current_source().as_ref()){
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
            .child(div().w_full().min_w_0().h(px(34.)).flex_shrink_0().px_2().flex().items_center().gap_1().child(div().flex_1().min_w_0().truncate().text_sm().child(i18n::text("reader.assistant.history")))
                .child(ds::action("reader-assistant-refresh","refresh",i18n::action("reader.assistant.refresh"),false).on_click(cx.listener(|this,_,_,cx|this.refresh_reader_assistant_history(cx))))
                .child(ds::action("reader-assistant-close-history","close",i18n::action("reader.assistant.close"),false).on_click(cx.listener(|this,_,_,cx|{this.reader_assistant.hide_history();cx.notify();}))));
        let mut body=div().w(px(pane_width-1.)).min_w_0().flex_shrink_0().p_2().flex().flex_col().gap_2();
        if v.loading&&valid{body=body.child(history_muted(content_width,i18n::text("reader.assistant.loading")));}
        else if !valid||v.error{body=body.child(history_muted(content_width,i18n::text("reader.assistant.unavailable")));}
        else if v.rows.is_empty(){body=body.child(history_muted(content_width,i18n::text("reader.assistant.empty")));}
        else if let Some(record)=v.record.as_ref().filter(|r|Some(&r.key.source)==current.as_ref()){
            body=body.child(div().w_full().min_w_0().flex_shrink_0().flex().items_center().gap_2()
                .child(assistant_history_button("reader-assistant-back",i18n::action("reader.assistant.back")).on_click(cx.listener(|this,_,_,cx|{this.reader_assistant.back();cx.notify();})))
                .children((record.key.kind==ReaderAssistantKind::Conversation).then(||{
                    let id=record.id.clone();let revision=record.revision;
                    assistant_history_button("reader-assistant-continue",i18n::action("reader.assistant.continue")).on_click(cx.listener(move|this,_,window,cx|{
                        let result=this.continue_reader_assistant(&id,revision,window,cx);this.report(result,"");
                    }))
                })))
                .child(history_muted(content_width,record.selected_text.clone()).text_xs().line_height(px(18.)))
                .children(history_generation_messages(content_width,record));
        }else{
            body=body.children(v.rows.iter().filter(|r|Some(&r.key.source)==current.as_ref()).enumerate().map(|(i,r)|{
                let id=r.id.clone();let revision=r.revision;let key=r.key.clone();
                let delete_id=id.clone();let confirm_id=id.clone();
                let confirm=v.pending_delete.as_ref()==Some(&(id.clone(),revision));
                div().w(px(content_width)).min_w_0().flex_shrink_0().flex().flex_col().gap_1().p_1().border_b_1().border_color(rgb(ds::LINE))
                    .child(div().w_full().min_w_0().flex_shrink_0().flex().items_center().gap_1()
                        .child(div().text_xs().flex_1().min_w_0().truncate().child(i18n::text(if r.key.kind==ReaderAssistantKind::Translation{"reader.assistant.translate"}else{"reader.assistant.chat"})))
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
        match purpose{ReaderAssistantKind::Translation=>self.translate,ReaderAssistantKind::Conversation=>self.assist}
    }
}
#[path="reader_maintenance_controls.rs"] mod maintenance;
use maintenance::{Controls as MaintenanceControls,Observation as MaintenanceObservation,BudgetChoice};
use litshop_plugins::agent_settings_projection::reader_maintenance::Strategy as MaintenanceStrategy;
use litshop_research::reader_assistant_runtime::ReaderMaintenanceStamp;

struct LaunchSummary {name:String,program:String,route:String,digest:String,args:Vec<String>,persistent_auth:bool,auxiliaries:Vec<String>,model:Option<String>,transition:bool,full_pdf:Option<(u64,u32,u32,bool)>}
struct PromptSummary{
    text:String,wire:String,configuration:Option<String>,
    stamp:Option<ReaderCacheNoticeStamp>,transition:bool,full_pdf:bool,
}
impl PromptSummary{
    fn from_review(review:&ReaderPromptReview)->Result<Self>{
        let stamp=review.accepted_configuration_notice();
        let transition=review.model_transition_notice();
        anyhow::ensure!(transition.is_none()||transition==stamp,"Reader configuration notice identity changed");
        Ok(Self{text:review.user_text().into(),wire:review.outgoing_prompt().into(),
            configuration:review.reviewed_history_configuration().map(str::to_owned),stamp,transition:transition.is_some(),full_pdf:review.includes_full_pdf_context()})
    }
}
fn policy_stamp(stamp:ReaderCacheNoticeStamp)->ConfigStamp{
    ConfigStamp{actor:stamp.actor,revision:stamp.revision,fingerprint:stamp.fingerprint}
}
/// The shared policy tracks actual accepted generations. We deliberately
/// retain its pending notice until an exact provider-scoped output or
/// successful terminal is observed, not just Ready or local queue admission.
#[derive(Default)]
struct ReaderNoticeUi{
    latch:ConfigWarning,current:Option<ReaderCacheNoticeStamp>,
    // A cold historical transition has no previous live actor stamp.
    // This single exceptional notice is not a second config policy.
    initial_history:Option<ReaderCacheNoticeStamp>,
}
impl ReaderNoticeUi{
    fn review(&mut self,stamp:Option<ReaderCacheNoticeStamp>,transition:bool)->bool{
        let Some(stamp)=stamp else{return false};
        let previous=self.current;
        let rotated=previous.is_some_and(|old|old.actor!=stamp.actor);
        let initial_pending=self.initial_history.is_some_and(|old|old.fingerprint==stamp.fingerprint);
        match self.latch.accepted(policy_stamp(stamp),rotated){
            Ok(notice)=>{
                self.current=Some(stamp);
                self.initial_history=if initial_pending||transition&&notice==ConfigNotice::Initial{Some(stamp)}else{None};
                self.initial_history==Some(stamp)||self.latch.pending_notice()==Some(policy_stamp(stamp))
            }
            // The warning is advisory. A bounded retired-actor ledger or
            // failed projection never invents a cache fact or a send denial.
            Err(_)=>transition||previous.is_some_and(|old|old.fingerprint!=stamp.fingerprint),
        }
    }
    fn started(&mut self,stamp:ReaderCacheNoticeStamp)->bool{
        if self.current!=Some(stamp){return false;}
        if self.latch.pending_notice()==Some(policy_stamp(stamp)){let _=self.latch.mark_shown(policy_stamp(stamp));}
        if self.initial_history==Some(stamp){self.initial_history=None;}true
    }
}
#[derive(Clone,PartialEq,Eq)]
struct RetainedChoice{record_id:String,record_revision:u64,profile_id:String,profile_revision:u64,full_pdf:bool}
enum Command {PrepareLaunch(ProfileChoice,ReaderAction,Option<ReaderAssistantRecord>,bool),Launch(bool),Prepare(ReaderAction),Submit(bool,Option<ReaderCacheNoticeStamp>),Stop,RetireIdleAssistant(ReaderMaintenanceStamp),Shutdown}
enum Event {Profiles(Vec<ProfileChoice>),Launch(LaunchSummary),Prompt(PromptSummary),Phase(ReaderPhase),Chunk(String),
    Started(ReaderCacheNoticeStamp),Terminal(ReaderTerminal,bool,Option<ReaderModelTransitionOutcome>),Cache(ReaderAssistantRecord),Maintenance(Option<MaintenanceObservation>),ConfigurationChanged,Error}
fn reader_profiles(registry:&Path,history_only:bool)->Result<Vec<ProfileChoice>>{
    Ok(AgentRegistry::load(registry)?.profiles.into_iter().filter_map(|p|{
        let translate=reader_profile_eligible(&p,ReaderAssistantKind::Translation);
        let assist=reader_profile_eligible(&p,ReaderAssistantKind::Conversation);
        if !translate&&!assist||history_only&&!assist{return None;}
        let models=p.config_choices.iter().filter(|c|matches!(c.id.as_str(),"model"|"model_id"|"modelId"|"__litshop_legacy_model")).filter_map(|c|if let ConfigValue::Select(s)=&c.value{Some(s.clone())}else{None}).collect::<Vec<_>>();
        Some(ProfileChoice{id:p.id,revision:p.revision,name:p.name,model:if models.len()==1{models.into_iter().next()}else{None},translate,assist})
    }).collect())
}
fn spawn_worker(root:PathBuf,selection:Selection,guard:ResultGuard,live:Arc<AtomicBool>,retained:Option<ReaderAssistantRecord>)->(mpsc::Sender<Command>,mpsc::Receiver<Event>){
    let (sender,rx)=mpsc::channel();let (tx,receiver)=mpsc::channel();
    std::thread::spawn(move||{
        let result=(||->Result<()>{
            let registry=litshop_plugins::agent_profiles::default_registry_path()?;
            let history_only=retained.is_some();
            tx.send(Event::Profiles(reader_profiles(&registry,history_only)?))?;
            let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;
            let mut launch=None::<ReaderRetainedLaunchReview>;let mut request=None::<ReaderPromptReview>;
            let mut session=None::<uuid::Uuid>;let mut current=None::<ReaderRequestId>;let mut phase=None::<ReaderPhase>;let mut pending_action=None::<ReaderAction>;let mut session_kind=None::<ReaderAssistantKind>;
            let mut retained_choice=None::<RetainedChoice>;let mut observed_change=None::<RetainedChoice>;
            let mut active_notice=None::<(ReaderRequestId,ReaderCacheNoticeStamp)>;
            let mut active_transition=false;
            let mut last_maintenance=None::<MaintenanceObservation>;
            let run=(||->Result<()>{
                while live.load(Ordering::Acquire){
                    match rx.recv_timeout(Duration::from_millis(60)){
                        Ok(Command::Shutdown)|Err(mpsc::RecvTimeoutError::Disconnected)=>break,
                        Err(mpsc::RecvTimeoutError::Timeout)=>{},
                        Ok(command)=>{
                            let effect=(||->Result<()>{
                                match command{
                                    Command::PrepareLaunch(p,action,retained,full_pdf)=>{
                                        anyhow::ensure!(session.is_none()&&source_current(&root,&selection.source),"Reading source changed");
                                        anyhow::ensure!(p.allows(action.purpose()),"Profile is not eligible for this reader role");
                                        let l=ReaderAssistantLaunch::prepare(&registry,&p.id,selection.source.clone(),selection.anchor.clone(),selection.text.clone(),action.purpose(),p.model.as_deref())?;
                                        if l.launch().profile().revision!=p.revision{
                                            tx.send(Event::Profiles(reader_profiles(&registry,history_only)?))?;
                                            anyhow::bail!("Agent profile changed; select the current saved profile");
                                        }
                                        let reader=litshop_core::LibraryReader::open(&root)?;
                                        let l=if full_pdf{
                                            l.with_verified_full_pdf_context(&reader,&guard,&||live.load(Ordering::Acquire)&&source_current(&root,&selection.source))?
                                        }else{l};
                                        retained_choice=retained.as_ref().map(|record|RetainedChoice{record_id:record.id.clone(),record_revision:record.revision,profile_id:p.id.clone(),profile_revision:p.revision,full_pdf});
                                        let l=if let Some(record)=retained.as_ref(){
                                            anyhow::ensure!(action.purpose()==ReaderAssistantKind::Conversation,"A translation cannot inherit a reading dialogue");
                                            let exact_observed=retained_choice.is_some()&&retained_choice==observed_change;
                                            l.review_retained_launch(&reader,record,&guard,exact_observed)?
                                        }else{
                                            let l=if full_pdf{l}else{l.with_verified_document_context(&reader,&guard)?};
                                            if let ReaderAction::Translate{target_language}=&action{
                                                if let Some(record)=runtime.cached_translation(&l,target_language,&reader,&||live.load(Ordering::Acquire)&&source_current(&root,&selection.source))?{
                                                    tx.send(Event::Cache(record))?;return Ok(());
                                                }
                                            }
                                            ReaderRetainedLaunchReview::Same(l)
                                        };
                                        let review=l.launch();
                                        let summary=LaunchSummary{name:review.profile().name.clone(),program:crate::path_display::visible_path(review.program()),digest:review.sha256().to_owned(),args:review.profile().args.clone(),route:review.network_summary(),persistent_auth:review.profile().persistent_auth_home,auxiliaries:review.auxiliary_hashes().iter().map(|(path,sha)|format!("{} · {}",crate::path_display::visible_path(path),sha)).collect(),model:p.model.clone(),transition:l.is_transition(),full_pdf:l.full_pdf_review_summary()};
                                        launch=Some(l);pending_action=Some(action);tx.send(Event::Launch(summary))?;
                                    }
                                    Command::Launch(approved)=>{
                                        let review=launch.take().context("Launch review expired")?;
                                        if approved{
                                            let l=review.approve(true)?;
                                            anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                            let current=live.clone();let scope_root=root.clone();let scope_source=selection.source.clone();
                                            let purpose=l.purpose();
                                            session=Some(runtime.open(l,true,Arc::new(move||current.load(Ordering::Acquire)&&source_current(&scope_root,&scope_source)))?);
                                            session_kind=Some(purpose);
                                        }else{pending_action=None;tx.send(Event::Phase(ReaderPhase::Closed))?;}
                                    }
                                    Command::Prepare(action)=>{
                                        anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                        anyhow::ensure!(session_kind==Some(action.purpose()),"Reader action has a different reviewed role");
                                        let r=runtime.prepare_request(session.context("Model not connected")?,action)?;
                                        tx.send(Event::Prompt(PromptSummary::from_review(&r)?))?;request=Some(r);
                                    }
                                    Command::Submit(approved,notice)=>{
                                        let r=request.take().context("Prompt review expired")?;
                                        if approved{
                                            anyhow::ensure!(source_current(&root,&selection.source),"Reading source changed");
                                            let accepted=r.accepted_configuration_notice();
                                            let transition=r.model_transition_notice();
                                            let r=if let Some(exact)=transition{
                                                anyhow::ensure!(notice==Some(exact),"Model transition notice review expired");
                                                r.acknowledge_model_transition_notice(exact)?
                                            }else{
                                                anyhow::ensure!(notice.is_none(),"Unexpected transition notice");r
                                            };
                                            let req=runtime.submit(r,true)?;
                                            current=Some(req);active_transition=transition.is_some();active_notice=accepted.map(|stamp|(req,stamp));
                                        }else if session_kind==Some(ReaderAssistantKind::Translation)||r.includes_retained_history(){
                                            // Declining the first retained-history prompt or one-shot translation closes this newly opened actor.
                                            runtime.close(session.context("Translation actor unavailable")?)?;
                                            tx.send(Event::Phase(ReaderPhase::Closing))?;
                                        }else{tx.send(Event::Phase(ReaderPhase::Ready))?;}
                                    }
                                    Command::Stop=>{if let (Some(id),Some(r))=(session,current){runtime.stop(id,r)?;}}
                                    Command::RetireIdleAssistant(stamp)=>{
                                        anyhow::ensure!(session_kind==Some(ReaderAssistantKind::Conversation)&&session.is_some()
                                            &&current.is_none()&&request.is_none()&&pending_action.is_none(),"Reader Assistant has an active or pending turn");
                                        runtime.retire_idle_assistant(stamp)?;
                                    }
                                    Command::Shutdown=>{}
                                }Ok(())
                            })();if let Err(error)=effect{
                                if error.is::<ReaderRetainedConfigurationChanged>(){observed_change=retained_choice.clone();let _=tx.send(Event::ConfigurationChanged);}
                                else if error.is::<ReaderTransitionConfigurationUnchanged>(){observed_change=None;let _=tx.send(Event::ConfigurationChanged);}
                                else{let _=tx.send(Event::Error);}
                            }
                        }
                    }
                    if let Some(id)=session{
                        let poll=runtime.poll(id)?;
                        if let Some((req,stamp))=active_notice{
                            // Only actual guarded output scoped to this
                            // physical request or its genuine Completed
                            // terminal consumes the advisory pending notice.
                            if poll.request==Some(req)&&(poll.text_chunks.iter().any(|c|!c.is_empty())
                                ||poll.terminal.as_ref().is_some_and(|t|t.request==req&&t.disposition==ReaderDisposition::Completed)){
                                tx.send(Event::Started(stamp))?;active_notice=None;
                            }
                        }
                        for chunk in poll.text_chunks{tx.send(Event::Chunk(chunk))?;}
                        if let Some(terminal)=poll.terminal{
                            current=None;active_notice=None;
                            if terminal.disposition==ReaderDisposition::Completed&&active_transition{observed_change=None;}
                            tx.send(Event::Terminal(terminal,active_transition,poll.model_transition))?;active_transition=false;
                        }
                        // Closed status alone is not removal: wait until the
                        // worker has actually returned and released its profile
                        // lease before accepting another one-shot connection.
                        if poll.worker_reaped&&runtime.reap_closed(id)?{
                            session=None;session_kind=None;current=None;pending_action=None;request=None;active_notice=None;active_transition=false;
                            if last_maintenance.take().is_some(){tx.send(Event::Maintenance(None))?;}
                            phase=Some(ReaderPhase::Closed);tx.send(Event::Phase(ReaderPhase::Closed))?;
                            tx.send(Event::Profiles(reader_profiles(&registry,history_only)?))?;
                            if poll.phase==ReaderPhase::Failed{tx.send(Event::Error)?;}
                            continue;
                        }
                        // Actual current observation only. Reference lookup
                        // runs off-frame once per exact actor/config/model;
                        // no catalog/network call on ordinary render/poll.
                        let next_maintenance=if session_kind==Some(ReaderAssistantKind::Conversation){
                            runtime.maintenance_observation(id).map(|actual|{
                                let reference=if let Some(prior)=last_maintenance.as_ref().filter(|o|o.actual.stamp==actual.stamp&&o.actual.model==actual.model){
                                    prior.reference.clone()
                                }else{actual.model.as_deref().and_then(|model|maintenance::reference(&registry,model,&guard))};
                                MaintenanceObservation{actual,reference}
                            })
                        }else{None};
                        if next_maintenance!=last_maintenance{last_maintenance=next_maintenance.clone();tx.send(Event::Maintenance(next_maintenance))?;}
                        let visible_phase=if matches!(poll.phase,ReaderPhase::Closed|ReaderPhase::Failed){ReaderPhase::Closing}else{poll.phase};
                        if phase!=Some(visible_phase){phase=Some(visible_phase);tx.send(Event::Phase(visible_phase))?;}
                        if poll.phase==ReaderPhase::Ready{
                            if let Some(action)=pending_action.take(){
                                if source_current(&root,&selection.source){
                                    match runtime.prepare_request(id,action){
                                        Ok(r)=>{tx.send(Event::Prompt(PromptSummary::from_review(&r)?))?;request=Some(r);},
                                        Err(error) if error.is::<ReaderRetainedConfigurationChanged>()=>{observed_change=retained_choice.clone();let _=tx.send(Event::ConfigurationChanged);},
                                        Err(error) if error.is::<ReaderTransitionConfigurationUnchanged>()=>{observed_change=None;let _=tx.send(Event::ConfigurationChanged);},
                                        Err(_)=>{let _=tx.send(Event::Error);}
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

struct Dialog {
    owner:owned_dialog::DialogOwner<Workbench>,
    root:PathBuf,selection:Selection,
    live:Arc<AtomicBool>,sender:mpsc::Sender<Command>,receiver:mpsc::Receiver<Event>,
    profiles:Vec<ProfileChoice>,selected:Option<usize>,lang:Entity<InputState>,question:Entity<InputState>,
    preparing:bool,launch:Option<LaunchSummary>,prompt:Option<PromptSummary>,phase:Option<ReaderPhase>,active_kind:Option<ReaderAssistantKind>,error:bool,
    continuing:bool,configuration_changed:bool,notice:ReaderNoticeUi,show_notice:bool,transition_unsaveable:bool,transition_terminal:bool,full_pdf:bool,
    maintenance:MaintenanceControls,
    result_guard:ResultGuard,stream:String,terminal:Option<ReaderTerminal>,cached:Option<ReaderAssistantRecord>,thread_record:Option<ReaderAssistantRecord>,pending_record:Option<(ReaderAssistantRecord,Option<u64>)>,saved:bool,saving:bool,
}
impl Drop for Dialog {fn drop(&mut self){self.live.store(false,Ordering::Release);let _=self.sender.send(Command::Shutdown);}}
impl Dialog {
    fn new(owner:owned_dialog::DialogOwner<Workbench>,root:PathBuf,selection:Selection,guard:ResultGuard,retained:Option<ReaderAssistantRecord>,w:&mut Window,cx:&mut Context<Self>)->Self{
        let live=Arc::new(AtomicBool::new(true));let (sender,receiver)=spawn_worker(root.clone(),selection.clone(),guard.clone(),live.clone(),retained.clone());
        let continuing=retained.is_some();
        let lang=cx.new(|cx|InputState::new(w,cx).default_value(if i18n::locale()==i18n::Locale::ZhCn{"zh-CN"}else{"en"}));
        let question=cx.new(|cx|InputState::new(w,cx).placeholder(i18n::text("reader.assistant.question")));
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            loop{executor.timer(Duration::from_millis(80)).await;let keep=weak.update(cx,|this,cx|this.poll(cx));if !keep.unwrap_or(false){break;}}
        }).detach();
        Self{owner,root,selection,live,sender,receiver,profiles:vec![],selected:None,lang,question,preparing:true,launch:None,prompt:None,phase:None,active_kind:None,error:false,continuing,configuration_changed:false,notice:ReaderNoticeUi::default(),show_notice:false,transition_unsaveable:false,transition_terminal:false,full_pdf:false,maintenance:MaintenanceControls::default(),result_guard:guard,stream:String::new(),terminal:None,cached:None,thread_record:retained,pending_record:None,saved:false,saving:false}
    }
    fn poll(&mut self,cx:&mut Context<Self>)->bool{
        let mut changed=false;
        for _ in 0..128{match self.receiver.try_recv(){
            Ok(event)=>{changed=true;match event{
                Event::Profiles(rows)=>{
                    let selected=self.selected.and_then(|i|self.profiles.get(i)).map(|p|p.id.clone());
                    self.selected=selected.and_then(|id|rows.iter().position(|p|p.id==id));
                    self.profiles=rows;self.preparing=false;
                },
                Event::Launch(review)=>{self.launch=Some(review);self.preparing=false;},
                Event::Prompt(review)=>{
                    self.show_notice=self.notice.review(review.stamp,review.transition);
                    self.prompt=Some(review);self.preparing=false;
                },
                Event::Phase(p)=>{self.phase=Some(p);self.preparing=matches!(p,ReaderPhase::Opening|ReaderPhase::Running|ReaderPhase::Closing);
                    if p==ReaderPhase::Closed{
                        if self.maintenance.stopping{self.maintenance.stopping=false;self.maintenance.stopped=true;}
                        self.maintenance.replace_observation(None);self.active_kind=None;
                    }
                    if p==ReaderPhase::Failed{self.error=true;}},
                Event::Chunk(chunk)=>{if self.stream.len().saturating_add(chunk.len())<=256*1024{self.stream.push_str(&chunk);}},
                Event::Started(stamp)=>{if self.notice.started(stamp){self.show_notice=false;}},
                Event::Terminal(t,transition,outcome)=>{
                    // An explicitly requested completed reply belongs in the
                    // selected literature unit. Persist automatically; no
                    // extra Save required. Keep the exact retry candidate if
                    // the sole writer is busy, fails, or reports conflict.
                    let completed=t.disposition==ReaderDisposition::Completed&&t.answer.is_some()&&t.save_authority.permits_save();
                    self.transition_terminal=transition;self.transition_unsaveable=false;
                    self.pending_record=None;
                    if completed&&transition{
                        match outcome{
                            Some(ReaderModelTransitionOutcome::Candidate(record)) if exact_transition_candidate(self.thread_record.as_ref(),&record,&t)=>{
                                self.pending_record=Some((record,None));
                            }
                            _=>{self.transition_unsaveable=true;}
                        }
                    }else if outcome.is_some(){self.transition_unsaveable=true;}
                    self.terminal=Some(t);self.preparing=false;self.saved=false;
                    if completed&&!self.transition_unsaveable{self.save(cx);}
                },
                Event::Cache(record)=>{self.cached=Some(record);self.active_kind=None;self.preparing=false;self.saved=true;},
                Event::ConfigurationChanged=>{self.configuration_changed=true;self.preparing=false;self.launch=None;self.prompt=None;},
                Event::Maintenance(view)=>{self.maintenance.replace_observation(view);}
                Event::Error=>{self.maintenance.stopping=false;self.error=true;self.preparing=false;self.launch=None;self.prompt=None;}
            }},
            Err(mpsc::TryRecvError::Empty)=>break,
            Err(mpsc::TryRecvError::Disconnected)=>{self.preparing=false;cx.notify();return false;}
        }}
        if changed{cx.notify();}true
    }
    fn can_action(&self,purpose:ReaderAssistantKind)->bool{
        if self.maintenance.stopping||self.maintenance.stopped&&purpose==ReaderAssistantKind::Conversation{return false;}
        if self.continuing&&purpose!=ReaderAssistantKind::Conversation{return false;}
        if self.preparing||self.saving||self.launch.is_some()||self.prompt.is_some()||
            self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())&&!self.saved{return false;}
        match self.phase{
            Some(ReaderPhase::Ready)=>self.active_kind==Some(purpose),
            None|Some(ReaderPhase::Closed)=>self.selected.and_then(|i|self.profiles.get(i)).is_some_and(|p|p.allows(purpose)),
            _=>false,
        }
    }
    fn action(&mut self,translate:bool,cx:&mut Context<Self>){
        if self.preparing||self.saving||self.launch.is_some()||self.prompt.is_some(){return;}
        if self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some())&&!self.saved{return;}
        let action=if translate{ReaderAction::Translate{target_language:self.lang.read(cx).value().trim().to_owned()}}else{ReaderAction::Chat{question:self.question.read(cx).value().trim().to_owned()}};
        let purpose=action.purpose();if !self.can_action(purpose){return;}
        let cmd=match self.phase{
            Some(ReaderPhase::Ready)=>Command::Prepare(action),
            None|Some(ReaderPhase::Closed)=>{
                let Some(profile)=self.selected.and_then(|i|self.profiles.get(i)).cloned().filter(|p|p.allows(purpose))else{return;};
                // Pass only the local record acknowledged by the actual
                // sole writer. A fresh actor must independently review its
                // exact history/config, never inherit the old remote actor.
                let retained=if purpose==ReaderAssistantKind::Conversation{self.thread_record.clone()}else{self.thread_record=None;None};
                // Maintenance preferences/observations belong only to the retired physical actor.
                self.maintenance=MaintenanceControls::default();
                Command::PrepareLaunch(profile,action,retained,self.full_pdf&&purpose==ReaderAssistantKind::Conversation)
            },
            _=>return,
        };
        self.active_kind=Some(purpose);self.preparing=true;self.error=false;self.configuration_changed=false;self.transition_unsaveable=false;self.transition_terminal=false;self.show_notice=false;self.stream.clear();self.cached=None;self.terminal=None;self.pending_record=None;self.saved=false;
        if self.sender.send(cmd).is_err(){self.preparing=false;self.error=true;}cx.notify();
    }
    fn maintenance_enabled(&self)->bool{
        self.active_kind==Some(ReaderAssistantKind::Conversation)&&self.phase==Some(ReaderPhase::Ready)
            &&!self.preparing&&!self.saving&&self.launch.is_none()&&self.prompt.is_none()
            &&!self.maintenance.stopping&&!self.maintenance.stopped
            &&!self.terminal.as_ref().is_some_and(|t|t.disposition==ReaderDisposition::Completed&&t.answer.is_some()&&!self.saved)
    }
    fn select_maintenance_budget(&mut self,choice:BudgetChoice,cx:&mut Context<Self>){
        if !self.maintenance_enabled(){return}
        self.maintenance.budget=choice;cx.notify();
    }
    fn select_maintenance_strategy(&mut self,strategy:MaintenanceStrategy,cx:&mut Context<Self>){
        if !self.maintenance_enabled(){return}
        if strategy==MaintenanceStrategy::Stop{
            let Some(stamp)=self.maintenance.idle_stamp()else{return};
            if self.sender.send(Command::RetireIdleAssistant(stamp)).is_err(){self.error=true;cx.notify();return;}
            // Explicit Stop is the one supported action. Do not mark stopped
            // until actual worker return/lease release; no next prompt.
            self.maintenance.stopping=true;
        }
        // Other modes are owner preferences only; their unavailable
        // decision cannot schedule a prompt or trigger a hidden close.
        self.maintenance.strategy=strategy;cx.notify();
    }
    fn confirm_launch(&mut self,approved:bool,cx:&mut Context<Self>){
        if self.launch.take().is_none(){return;}self.preparing=approved;let _=self.sender.send(Command::Launch(approved));cx.notify();
    }
    fn confirm_prompt(&mut self,approved:bool,cx:&mut Context<Self>){
        let Some(review)=self.prompt.take()else{return;};
        let notice=if approved&&review.transition{review.stamp}else{None};
        self.preparing=approved;let _=self.sender.send(Command::Submit(approved,notice));cx.notify();
    }
    fn save(&mut self,cx:&mut Context<Self>){
        if self.saved||self.saving||self.transition_unsaveable||self.transition_terminal&&self.pending_record.is_none(){return;}
        let Some(t)=self.terminal.as_ref().filter(|t|t.disposition==ReaderDisposition::Completed&&t.save_authority.permits_save())else{return;};
        let Some(answer)=t.answer.clone()else{return;};
        let save_authority=t.save_authority.clone();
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
        let retained=record.clone();let source=self.selection.source.clone();let root=self.root.clone();let live=self.live.clone();let guard=self.result_guard.clone();
        let (tx,rx)=futures::channel::oneshot::channel();
        let started=self.owner.update_entity(cx,move|this,cx|->Result<HistoryStamp>{
            anyhow::ensure!(this.root==root&&this.reader_assistant_current_source().as_ref()==Some(&source),"Reader selection expired");
            let stamp=this.reader_assistant.stamp(&this.root,&source);
            this.start_job(i18n::text("reader.assistant.save"),true,move|lib,control|{
                let refused=AtomicBool::new(false);
                let pinned_root=lib.root().to_owned();
                let current=||live.load(Ordering::Acquire)&&!control.cancelled();
                let r=guard.check_bytes(record.selected_text.as_bytes()).and_then(|_|{
                    for m in &record.messages{guard.check_bytes(m.text.as_bytes())?;}
                    // The exact same stable ID and immutable body may already
                    // have committed before an interrupted completion signal.
                    // A retry recognizes the identical receipt, never creates
                    // a duplicate record or replaces a conflicting revision.
                    if lib.load_reader_assistant(&record.key.source.unit_id,&record.id).is_ok_and(|prior|prior==record){return Ok(());}
                    // Existing sole-writer save checks this guard before
                    // staging, after sidecar write and before manifest commit.
                    lib.save_reader_assistant(&record,expected,&||{
                        if !current(){return false;}
                        let valid=save_authority.check(&pinned_root,&record.key,&guard,&current).is_ok();
                        if !valid&&current()&&save_authority.requires_full_pdf_proof(){refused.store(true,Ordering::Release);}
                        valid
                    })
                });let _=tx.send((r.is_ok(),refused.load(Ordering::Acquire)));
                r?;Ok(jobs::Outcome::default())
            },cx)?;Ok(stamp)
        });
        let stamp=match started{Ok(Ok(stamp))=>stamp,_=>{self.error=true;cx.notify();return;}};
        self.saving=true;
        cx.spawn(async move|weak,cx|{
            let (saved,refused)=rx.await.unwrap_or((false,false));let _=weak.update(cx,|this,cx|{
                this.saving=false;this.saved=saved;this.error=!saved&&!refused;
                if refused{
                    if let Some(t)=this.terminal.as_mut(){t.save_authority=ReaderSaveAuthority::SourceChanged;}
                    this.pending_record=None;
                }
                if saved{this.pending_record=None;if retained.key.kind==ReaderAssistantKind::Conversation{this.thread_record=Some(retained);}}
                if saved{let _=this.owner.update_entity(cx,|owner,cx|{
                    // Durable save is independent of the current UI. Do
                    // not open/replace history on another document or after
                    // a newer navigation/close/record selection.
                    if !owner.reader_assistant.current(&stamp,&owner.root,owner.reader_assistant_current_source().as_ref()){return;}
                    owner.reader_assistant.history_visible=true;
                    if let Some(r)=owner.reader.as_mut(){r.right_open=true;r.fit_pending=r.auto_fit;}else{owner.desktop.inspector_visible=true;}
                    owner.refresh_reader_assistant_history(cx);
                });}cx.notify();
            });
        }).detach();cx.notify();
    }
    fn close(&mut self,w:&mut Window,cx:&mut Context<Self>){
        self.live.store(false,Ordering::Release);let _=self.sender.send(Command::Shutdown);
        w.defer(cx,|w,cx|if owned_dialog::prepare_child_close(w,cx){w.remove_window()});
    }
}
fn exact_transition_candidate(previous:Option<&ReaderAssistantRecord>,record:&ReaderAssistantRecord,t:&ReaderTerminal)->bool{
    let (Some(previous),Some(step))=(previous,record.model_transitions().last())else{return false;};
    t.save_authority.permits_save()&&record.revision==1&&record.id!=previous.id&&record.key==t.key&&record.selected_text==t.selected_text
        &&step.previous_record_id()==previous.id.as_str()&&step.previous_revision()==previous.revision
        &&step.retained_message_count() as usize==previous.messages.len()
        &&record.messages.len()==previous.messages.len()+2&&record.messages.starts_with(&previous.messages)
        &&terminal_already_displayed(Some(record),t,true)&&record.validate().is_ok()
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
impl Render for Dialog{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let dialog_width=f32::from(window.viewport_size().width).max(1.);
        let footer_width=(dialog_width-16.).max(1.);
        let field_width=(footer_width-68.).max(1.);
        let busy=self.preparing||self.saving;
        let mut body=div().w_full().min_w_0().flex_shrink_0().px_3().py_2().flex().flex_col().gap_2()
            .child(assistant_selection(self.selection.text.clone()));
        if self.phase.is_none()||self.phase==Some(ReaderPhase::Closed){
            if self.continuing{body=body.child(assistant_muted(i18n::text("reader.assistant.continue-policy")));}
            if matches!(&self.selection.anchor,ReaderAssistantAnchor::Pdf{..}){
                body=body.child(div().w_full().min_w_0().flex_shrink_0().flex().items_center().flex_wrap().gap_2()
                    .child(Button::new("reader-assistant-full-pdf").small().disabled(busy||self.launch.is_some()||self.prompt.is_some())
                        .label(i18n::compact(if self.full_pdf{"reader.assistant.full-pdf-on"}else{"reader.assistant.full-pdf-off"}))
                        .on_click(cx.listener(|this,_,_,cx|{if matches!(this.phase,None|Some(ReaderPhase::Closed))&&!this.preparing&&!this.saving&&this.launch.is_none()&&this.prompt.is_none(){
                            this.full_pdf=!this.full_pdf;this.error=false;cx.notify();
                        }})))
                    .child(div().flex_1().min_w_0().whitespace_normal().text_xs().child(i18n::text("reader.assistant.full-pdf-note"))));
            }
            body=body.children(self.profiles.iter().enumerate().map(|(i,p)|{
                div().id(("reader-assistant-profile",i)).w_full().min_w_0().h(px(28.)).flex_shrink_0().px_2().flex().items_center().gap_2().rounded_sm()
                    .when(self.selected==Some(i),|d|d.bg(rgb(ds::SELECTED))).hover(|d|d.bg(rgb(ds::HOVER)))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(p.name.clone()))
                    .children(p.translate.then(||muted(i18n::text("reader.assistant.translate")).flex_shrink_0().whitespace_nowrap()))
                    .children(p.assist.then(||muted(i18n::text("reader.assistant.chat")).flex_shrink_0().whitespace_nowrap()))
                    .children(p.model.as_ref().map(|m|muted(m.clone()).min_w_0().max_w(px(120.)).truncate()))
                    .when(!busy&&self.launch.is_none(),|d|d.cursor_pointer().on_click(cx.listener(move|this,_,_,cx|{this.selected=Some(i);cx.notify();})))
            }));
        }
        if self.full_pdf&&self.active_kind==Some(ReaderAssistantKind::Conversation)&&self.phase.is_some(){
            body=body.child(div().w_full().min_w_0().flex_shrink_0().text_xs().whitespace_normal().text_color(rgb(ds::MUTED)).child(i18n::text("reader.assistant.full-pdf-on")));
        }
        if (self.active_kind==Some(ReaderAssistantKind::Conversation)||self.maintenance.stopped)
            &&self.launch.is_none()&&self.prompt.is_none(){
            body=body.child(self.maintenance.render(self.maintenance_enabled(),cx));
        }
        // The persistent conversation is the committed local record, not
        // the transient current terminal. Keep it visible across the next
        // reviewed question, streaming answer, cancel or failed save.
        body=body.children(dialog_generation_messages(self.thread_record.as_ref()));
        if let Some(review)=self.launch.as_ref(){
            // Each item remains complete and wrapping in the scrolling body;
            // the exact approval action stays in the non-scrolling footer.
            body=body.child(assistant_muted(i18n::text("reader.assistant.launch-review")))
                .child(assistant_text(approval_visible(&review.name)))
                .child(assistant_muted(review.program.clone()))
                .child(assistant_muted(approval_visible(&serde_json::to_string(&review.args).unwrap_or_else(|_|format!("{:?}",review.args)))))
                .child(assistant_selection(review.digest.clone()).font_family("monospace"))
                .child(assistant_muted(approval_visible(&review.route)))
                .children(review.auxiliaries.iter().map(|s|assistant_selection(s.clone())))
                .children(review.model.as_ref().map(|s|assistant_muted(approval_visible(s))))
                .children(review.transition.then(||assistant_muted(i18n::text("reader.assistant.new-generation-review"))))
                .children(review.persistent_auth.then(||assistant_muted(i18n::text("reader.assistant.auth-review"))))
                .children(review.full_pdf.map(|(bytes,pages,blank,file_api)|div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap_1()
                    .child(assistant_text(i18n::format_text("reader.assistant.full-pdf-review",&[
                        ("bytes",bytes.to_string()),("pages",pages.to_string()),("blank",blank.to_string())])))
                    .children(file_api.then(||assistant_muted(i18n::text("reader.assistant.full-pdf-file-api"))))));
        }else if let Some(review)=self.prompt.as_ref(){
            body=body.child(assistant_muted(i18n::text("reader.assistant.prompt-review"))).child(assistant_text(approval_visible(&review.text)));
            if self.show_notice{body=body.child(assistant_muted(i18n::text("reader.assistant.cache-config-notice")));}
            if review.transition{body=body.child(assistant_muted(i18n::text("reader.assistant.new-generation-review")));}
            if let Some(config)=review.configuration.as_ref(){body=body.child(assistant_muted(i18n::text(if review.full_pdf{"reader.assistant.full-pdf-capacity"}else{"reader.assistant.history-current-config"}))).child(assistant_text(approval_visible(config)));}
            // The actual complete outbound envelope remains visible.
            body=body.child(assistant_text(approval_visible(&review.wire)));
        }else{
            if let Some(record)=self.cached.as_ref(){
                body=body.child(assistant_muted(i18n::text("reader.assistant.cached"))).children(record.messages.iter().map(|m|assistant_text(m.text.clone())));
            }else if let Some(t)=self.terminal.as_ref(){
                if !terminal_already_displayed(self.thread_record.as_ref(),t,self.saved){
                    if t.key.kind==ReaderAssistantKind::Conversation{body=body.child(assistant_text(t.user_text.clone()));}
                    body=body.children(t.answer.as_ref().map(|answer|assistant_text(answer.clone())));
                }
                if t.disposition==ReaderDisposition::Completed&&t.answer.is_some(){
                    if !t.save_authority.permits_save(){
                        body=body.child(assistant_muted(i18n::text("reader.assistant.pdf-save-refused")));
                    }else if self.transition_unsaveable{
                        body=body.child(assistant_muted(i18n::text("reader.assistant.transition-save-unavailable")));
                    }else if self.saved||self.saving{
                        body=body.child(assistant_muted(i18n::text(if self.saved{"reader.assistant.saved"}else{"reader.assistant.saving"})));
                    }else{
                        body=body.child(div().w_full().flex_shrink_0().flex().justify_end().child(Button::new("reader-assistant-retry").small().label(i18n::compact("reader.assistant.retry")).on_click(cx.listener(|this,_,_,cx|this.save(cx)))));
                    }
                }else{body=body.child(assistant_muted(i18n::text("reader.assistant.incomplete")));}
            }else if !self.stream.is_empty(){body=body.child(assistant_text(self.stream.clone()));}
            if busy{body=body.child(assistant_muted(i18n::text("reader.assistant.loading")));}
            if self.configuration_changed{body=body.child(assistant_muted(i18n::text("reader.assistant.configuration-reopen")));}
            if self.error{body=body.child(assistant_muted(i18n::text(if self.full_pdf&&self.active_kind==Some(ReaderAssistantKind::Conversation){"reader.assistant.full-pdf-unavailable"}else{"reader.assistant.unavailable"})));}
        }
        let enable_translate=self.can_action(ReaderAssistantKind::Translation);
        let enable_assistant=self.can_action(ReaderAssistantKind::Conversation);
        // A review has one exact pair of actions, not disabled composer
        // controls below a second scrolling confirmation row.
        let footer=div().w(px(dialog_width)).min_w_0().flex_shrink_0().flex().flex_col().gap_1().p_2().border_t_1().border_color(rgb(ds::LINE));
        let footer=if self.launch.is_some(){
            footer.child(div().w(px(footer_width)).min_w_0().flex().items_center().justify_end().gap_2()
                .child(Button::new("reader-assistant-deny-launch").small().label(i18n::compact("reader.assistant.cancel")).on_click(cx.listener(|this,_,_,cx|this.confirm_launch(false,cx))))
                .child(Button::new("reader-assistant-allow-launch").small().label(i18n::compact("reader.assistant.allow")).on_click(cx.listener(|this,_,_,cx|this.confirm_launch(true,cx)))))
        }else if self.prompt.is_some(){
            footer.child(div().w(px(footer_width)).min_w_0().flex().items_center().justify_end().gap_2()
                .child(Button::new("reader-assistant-deny-prompt").small().label(i18n::compact("reader.assistant.cancel")).on_click(cx.listener(|this,_,_,cx|this.confirm_prompt(false,cx))))
                .child(Button::new("reader-assistant-allow-prompt").small().label(i18n::compact("reader.assistant.allow")).on_click(cx.listener(|this,_,_,cx|this.confirm_prompt(true,cx)))))
        }else{
            footer.child(div().w(px(footer_width)).min_w_0().flex().items_center().gap_2().child(div().w(px(field_width)).flex_shrink_0().min_w_0().child(Input::new(&self.lang).disabled(!enable_translate)))
                .child(Button::new("reader-assistant-translate").small().disabled(!enable_translate).label(i18n::compact("reader.assistant.translate")).on_click(cx.listener(|this,_,_,cx|this.action(true,cx)))))
                .child(div().w(px(footer_width)).min_w_0().flex().items_center().gap_2().child(div().w(px(field_width)).flex_shrink_0().min_w_0().child(Input::new(&self.question).disabled(!enable_assistant)))
                    .child(Button::new("reader-assistant-chat").small().disabled(!enable_assistant).label(i18n::compact("reader.assistant.chat")).on_click(cx.listener(|this,_,_,cx|this.action(false,cx)))))
                .child(div().w(px(footer_width)).min_w_0().flex().items_center().justify_end().gap_2()
                    .children((self.phase==Some(ReaderPhase::Running)).then(||Button::new("reader-assistant-stop").small().label(i18n::compact("reader.assistant.stop")).on_click(cx.listener(|this,_,_,_|{let _=this.sender.send(Command::Stop);}))))
                    .child(Button::new("reader-assistant-close").small().label(i18n::compact("reader.assistant.close")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx)))))
        };
        div().size_full().min_w_0().min_h_0().flex().flex_col().overflow_hidden().bg(rgb(ds::SURFACE))
            .child(div().id("reader-assistant-dialog-body").w_full().min_w_0().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().child(body))
            .child(footer)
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
    fn reader_notice_is_advisory_and_retires_only_exact_actual_started_configuration(){
        let stamp=|actor:u8,revision:u64,config:u8|ReaderCacheNoticeStamp{actor:[actor;16],revision,fingerprint:[config;32]};
        let a=stamp(1,1,1);let b=stamp(2,1,2);let same_b=stamp(3,1,2);
        let mut notice=ReaderNoticeUi::default();
        assert!(!notice.review(None,false));assert!(!notice.review(Some(a),false)); // initial ordinary connection
        assert!(notice.started(a));assert!(notice.review(Some(b),false));
        // Opening, denied prompt, or queued send produces no Started event.
        assert!(notice.review(Some(b),false));assert!(!notice.started(a));
        assert!(notice.review(Some(same_b),false),"same config replacement before business start keeps pending");
        assert!(notice.started(same_b));assert!(!notice.review(Some(same_b),false));
        assert!(!notice.review(Some(stamp(4,1,2)),false),"same accepted config on another actual actor does not warn again");
        // Cold history with no prior actual stamp gets one explicit notice.
        let mut cold=ReaderNoticeUi::default();assert!(cold.review(Some(b),true));
        assert!(cold.review(Some(b),true));assert!(cold.started(b));assert!(!cold.review(Some(b),true));
    }
    #[test]
    fn reader_transition_candidate_never_falls_back_to_unlinked_terminal()->Result<()>{
        let old=record(&source(),"Old question")?;
        let mut base=old.key.clone();base.model_key="c".repeat(64);
        let candidate=old.successor_for_model_transition(uuid::Uuid::new_v4().to_string(),base,"d".repeat(64),pair("New question","New answer",3))?;
        let terminal=ReaderTerminal{request:ReaderRequestId{session:uuid::Uuid::new_v4(),request:uuid::Uuid::new_v4(),turn:1},
            key:candidate.key.clone(),selected_text:candidate.selected_text.clone(),user_text:"New question".into(),answer:Some("New answer".into()),
            disposition:ReaderDisposition::Completed,cache_reusable:false,save_authority:ReaderSaveAuthority::Ordinary,admitted_at_ms:3,finished_at_ms:4};
        assert!(exact_transition_candidate(Some(&old),&candidate,&terminal));
        assert!(generation_boundary(&candidate,2)&&!generation_boundary(&candidate,1));
        assert!(!exact_transition_candidate(None,&candidate,&terminal));
        let mut stale=old.clone();stale.append_messages(pair("Changed old question","Changed old answer",3))?;
        assert!(!exact_transition_candidate(Some(&stale),&candidate,&terminal));
        let unrelated=ReaderAssistantRecord::new(candidate.key.clone(),candidate.selected_text.clone(),pair("New question","New answer",3))?;
        assert!(!exact_transition_candidate(Some(&old),&unrelated,&terminal));
        let mut refused=terminal;refused.save_authority=ReaderSaveAuthority::SourceChanged;
        assert!(!exact_transition_candidate(Some(&old),&candidate,&refused),
            "a genuine completed reply may lack persistence authority");
        Ok(())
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
            disposition:ReaderDisposition::Completed,cache_reusable:false,save_authority:ReaderSaveAuthority::Ordinary,admitted_at_ms:3,finished_at_ms:4};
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
