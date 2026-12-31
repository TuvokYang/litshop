//! Native owner controls, borrowed from the existing scheduler (one writer).
//! Selecting a coordinator or historical task never launches it automatically.
use super::*;
use litshop_research::{
    native_research_owner::{NativeMainAction,NativeMainLaunchReview,NativeMainView,NativeResearchNotice},
    study_scheduler::{CoordinatorProgress,MainWorkflowSelection,read_main_coordinator},
    task_manual_session::{ManualAction,ManualSessionView,TaskManualHistory,TaskManualLaunchReview},
    agent_chat_catalog::{ChatMessageCursor,ChatMessageChunk},
    research_progress_service::{ResearchProgressView,ArchiveAvailability,HistoryOrigin,HistoryChunk,HistoryCursor,MAX_HISTORY_PAGE},
};
use litshop_plugins::{acp::{AcpEvent,AcpConnectFailure},acp_sessions::SessionPhase};

#[derive(Default)]
pub(super) struct NativeOwnerUi{
    pub main_selected:bool,
    main_input:Option<Entity<InputState>>,
    main_input_epoch:Option<String>,
    manual_input:Option<(String,u64,Option<String>,Entity<InputState>)>,
    main:Option<NativeMainView>,
    manual:Option<ManualSessionView>,
    pending_main:bool,
    pending_manual:Option<(String,u64)>,
    progress:Option<CoordinatorProgress>,
    history:Vec<HistoryChunk>,
    manual_history:Vec<ChatMessageChunk>,
    main_live:Option<(String,u64,String)>,
    main_epoch:Option<String>,
    main_live_human:Option<(String,u64,String)>,
    main_cursor:Option<HistoryCursor>,
    main_next:Option<HistoryCursor>,
    main_page:Option<HistoryCursor>,
    main_back:Vec<HistoryCursor>,
    main_scope:Option<(String,u64,String)>,
    main_availability:Option<ArchiveAvailability>,
    main_key:Option<(String,u64,SessionPhase,Option<u64>,Option<u64>)>,
    main_checked:bool,
    manual_source:Option<(String,u64,String,u64)>,
    manual_key:Option<(String,u64)>,
    manual_cursor:Option<ChatMessageCursor>,
    manual_page:Option<ChatMessageCursor>,
    manual_next:Option<ChatMessageCursor>,
    manual_back:Vec<ChatMessageCursor>,
    manual_checked:bool,
    _main_sub:Option<gpui::Subscription>,
    _manual_sub:Option<gpui::Subscription>,
}
impl NativeOwnerUi{
    pub fn main_id(&self)->Option<&str>{self.progress.as_ref().map(|p|p.conversation_id.as_str())}
    pub(super) fn main_actor_epoch(&self)->Option<&str>{self.progress.as_ref()?.actor.as_ref().map(|a|a.session_epoch.as_str())}
    pub fn main_title(&self)->Option<String>{self.progress.as_ref()?.title.as_ref().map(|v|approval_visible(&v.value))}
    fn ensure_main_input(&mut self,window:&mut Window,cx:&mut Context<AgentWindow>){
        let epoch=self.main.as_ref().map(|v|v.epoch.clone());
        if self.main_input.is_some()&&self.main_input_epoch==epoch{return}
        self.main_input_epoch=epoch;
        let input=cx.new(|cx|InputState::new(window,cx).auto_grow(COMPOSER_MIN_ROWS,COMPOSER_MAX_ROWS).placeholder(i18n::text("agent.message")));
        self._main_sub=Some(cx.observe(&input,|_,_,cx|cx.notify()));self.main_input=Some(input);
    }
    fn ensure_manual_input(&mut self,task:&StudyTask,window:&mut Window,cx:&mut Context<AgentWindow>){
        let epoch=self.manual.as_ref().filter(|v|v.header.source.task_id==task.id&&v.header.source.task_revision==task.revision&&!v.worker_reaped).map(|v|v.epoch.clone());
        if self.manual_input.as_ref().is_some_and(|(id,revision,old_epoch,_)|id==&task.id&&*revision==task.revision&&*old_epoch==epoch){return}
        let input=cx.new(|cx|InputState::new(window,cx).auto_grow(COMPOSER_MIN_ROWS,COMPOSER_MAX_ROWS).placeholder(i18n::text("agent.message")));
        self._manual_sub=Some(cx.observe(&input,|_,_,cx|cx.notify()));self.manual_input=Some((task.id.clone(),task.revision,epoch,input));
        // The immutable history scope is independent of a new input epoch.
        // Selection and revision fences are checked in refresh_manual_history.
    }
    fn main_stamp(&self)->Option<(String,u64,SessionPhase,Option<u64>,Option<u64>)>{
        self.main.as_ref().map(|v|(v.epoch.clone(),v.progress.revision,v.phase,v.active_turn,v.completed_turn))
    }
    fn refresh_main_history(&mut self,p:&StudyProject)->Result<()>{
        self.history.clear();self.main_next=None;self.main_page=None;self.main_checked=false;self.main_availability=None;
        let snap=p.snapshot()?;let current=||true;
        let inspected=read_main_coordinator(p,&snap)?;self.progress=inspected.main;
        let Some(main)=self.progress.as_ref()else{self.main_checked=true;self.main_scope=None;return Ok(())};
        let scope_key=(snap.id.clone(),snap.generation,main.conversation_id.clone());
        if self.main_scope.as_ref()!=Some(&scope_key){
            self.main_scope=Some(scope_key);self.main_cursor=None;self.main_back.clear();
        }
        let mut view=ResearchProgressView::open(p,&snap.id,snap.generation,&current)?;
        let scope=view.header(&current)?.scope;
        let first=view.coordinator_history(&scope,&main.conversation_id,main.revision,None,MAX_HISTORY_PAGE,&current)?;
        self.main_availability=Some(first.availability);
        if first.availability!=ArchiveAvailability::Available{self.main_checked=true;return Ok(())}
        let cursor=self.main_cursor.clone().filter(|c|c.turn_index<first.total_turns)
            .or_else(||(first.total_turns>4).then(||HistoryCursor{turn_index:first.total_turns-4,origin:HistoryOrigin::Human,byte_offset:0}))
            .unwrap_or(HistoryCursor{turn_index:0,origin:HistoryOrigin::Human,byte_offset:0});
        let rows=if cursor.turn_index==0&&cursor.byte_offset==0&&cursor.origin==HistoryOrigin::Human{first}else{
            view.coordinator_history(&scope,&main.conversation_id,main.revision,Some(cursor.clone()),MAX_HISTORY_PAGE,&current)?
        };
        self.main_page=Some(cursor);self.main_next=rows.next;self.history=rows.chunks;self.main_checked=true;Ok(())
    }
    fn refresh_manual_history(&mut self,p:&StudyProject,task:&StudyTask)->Result<()>{
        self.manual_checked=false;
        let snap=p.snapshot()?;let source=(snap.id,snap.generation,task.id.clone(),task.revision);
        if self.manual_source.as_ref()!=Some(&source){
            self.manual_history.clear();self.manual_key=None;self.manual_cursor=None;self.manual_page=None;
            self.manual_next=None;self.manual_back.clear();self.manual_source=Some(source.clone());
        }
        let h=TaskManualHistory::open(p)?;
        let Some(header)=h.current(&task.id,task.revision)? else {
            self.manual_history.clear();self.manual_key=None;self.manual_page=None;self.manual_next=None;self.manual_checked=true;return Ok(())
        };
        anyhow::ensure!(header.source.project_id==source.0&&header.source.project_generation==source.1&&header.source.task_id==source.2&&header.source.task_revision==source.3,"Manual history source changed");
        let key=(header.chat.id.clone(),header.chat.revision);
        let cursor=self.manual_cursor.clone().filter(|c|c.message_index<header.chat.message_count)
            .unwrap_or(ChatMessageCursor{message_index:header.chat.message_count.saturating_sub(16),byte_offset:0});
        if self.manual_key.as_ref()==Some(&key)&&self.manual_page.as_ref()==Some(&cursor){
            self.manual_checked=true;return Ok(())
        }
        self.manual_history.clear();self.manual_page=None;self.manual_next=None;self.manual_key=None;
        let page=h.page(&header.chat.id,header.chat.revision,cursor.clone(),32)?.context("Manual history revision changed")?;
        anyhow::ensure!(page.header==header.chat,"Manual history scope changed");
        self.manual_history=page.chunks;self.manual_next=page.next;self.manual_page=Some(cursor);
        self.manual_key=Some(key);self.manual_checked=true;Ok(())
    }
}

#[derive(Debug,PartialEq,Eq)]
struct HistorySlice {text:String,input:bool,continued:bool,truncated:bool}
fn history_slices<K:Eq>(chunks:impl IntoIterator<Item=(K,usize,bool,bool,bool,String)>)->Vec<HistorySlice>{
    let mut out:Vec<HistorySlice>=Vec::new();
    let mut last:Option<(K,usize,bool,usize)>=None;
    for (key,offset,complete,input,truncated,text) in chunks{
        let end=offset.saturating_add(text.len());
        let joins=last.as_ref().is_some_and(|(k,n,done,_)|k==&key&&*n==offset&&!*done);
        let first_offset=if joins{last.as_ref().map_or(offset,|(_,_,_,start)|*start)}else{offset};
        if joins{
            if let Some(row)=out.last_mut(){
                row.text.push_str(&text);row.truncated|=truncated;
                // Preserve a marker if the first chunk began on a prior page.
                row.continued=first_offset!=0||!complete;
            }
        }else{
            out.push(HistorySlice{text,input,continued:offset!=0||!complete,truncated});
        }
        last=Some((key,end,complete,first_offset));
    }
    out
}
fn render_history_slice(window:&Window,row:HistorySlice,owner_input:bool)->Div{
    // An archived provider-input slot is not evidence that the owner authored
    // it (the host can request internal coordination). Never infer authorship
    // from text or display internal IDs as a special guessed message.
    let origin=if row.input{if owner_input{message_row::Origin::ConversationUser}else{message_row::Origin::TaskInstruction}}else{message_row::Origin::ApiResponse};
    div().w_full().flex().flex_col().gap_1()
        .child(message_row::text(window,origin,&row.text))
        .children((row.input&&!owner_input).then(||muted(i18n::compact("study.native.recorded-input"))))
        .children(row.continued.then(||muted(i18n::compact("study.native.history-continuation"))))
        .children(row.truncated.then(||muted(i18n::text("agent.history-truncated"))))
}
fn login_required(failure:Option<AcpConnectFailure>)->bool{
    matches!(failure,Some(AcpConnectFailure::AuthenticationRequired|AcpConnectFailure::AuthenticationUnavailable|AcpConnectFailure::AuthenticationDeclined|AcpConnectFailure::AuthenticationFailed))
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct NativeSelectionStamp{
    root:PathBuf,project:String,generation:u64,main:bool,
    task:Option<(String,u64)>,
}
impl NativeSelectionStamp{
    fn current(s:&SchedulerUi,main:bool)->Option<Self>{
        if main!=s.native_owner.main_selected||s.group_overview{return None}
        let task=if main{None}else{let t=s.selected_task()?;Some((t.id.clone(),t.revision))};
        Some(Self{root:s.root.clone()?,project:s.project_id.clone()?,generation:s.project_generation,main,task})
    }
    fn check(&self,s:&SchedulerUi)->Result<()>{anyhow::ensure!(Self::current(s,self.main).as_ref()==Some(self),"Research selection changed");Ok(())}
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct NativeControlStamp{
    selection:NativeSelectionStamp,epoch:String,revision:u64,phase:litshop_plugins::acp_sessions::SessionPhase,
    turn:Option<u64>,completed_turn:Option<u64>,
}
impl NativeControlStamp{
    fn current(s:&SchedulerUi,main:bool)->Option<Self>{
        let selection=NativeSelectionStamp::current(s,main)?;
        let (epoch,revision,phase,turn,completed_turn)=if main{
            let v=s.native_owner.main.as_ref()?;
            (v.epoch.clone(),v.progress.revision,v.phase,v.active_turn,v.completed_turn)
        }else{
            let v=s.native_owner.manual.as_ref()?;let (id,revision)=selection.task.as_ref()?;
            if &v.header.source.task_id!=id||v.header.source.task_revision!=*revision||v.header.source.project_id!=selection.project||v.header.source.project_generation!=selection.generation||v.worker_reaped{return None}
            (v.epoch.clone(),v.header.chat.revision,v.phase,v.active_turn,None)
        };
        Some(Self{selection,epoch,revision,phase,turn,completed_turn})
    }
    fn check(&self,s:&SchedulerUi)->Result<()>{anyhow::ensure!(Self::current(s,self.selection.main).as_ref()==Some(self),"Research session changed; action not sent");Ok(())}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum HistoryMove{First,Previous,Next,Recent}
impl HistoryMove{
    fn label(self)->&'static str{match self{Self::First=>"study.native.history-first",Self::Previous=>"study.native.history-previous",Self::Next=>"study.native.history-next",Self::Recent=>"study.native.history-recent"}}
    fn main_id(self)->&'static str{match self{Self::First=>"main-history-first",Self::Previous=>"main-history-previous",Self::Next=>"main-history-next",Self::Recent=>"main-history-recent"}}
    fn manual_id(self)->&'static str{match self{Self::First=>"manual-history-first",Self::Previous=>"manual-history-previous",Self::Next=>"manual-history-next",Self::Recent=>"manual-history-recent"}}
}
fn push_back_cursor<T>(stack:&mut Vec<T>,cursor:T){if stack.len()>=128{stack.remove(0);}stack.push(cursor);}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum NativeComposerIntent{Send,Cancel}
enum LaunchChoice{Main(NativeMainLaunchReview),Manual(TaskManualLaunchReview)}
struct NativeLaunchDialog{
    owner:DialogOwner<AgentWindow>,
    root:PathBuf,project_id:String,generation:u64,
    review:Option<LaunchChoice>,
    title:String,summary:String,
    error:Option<String>,
}
impl Render for NativeLaunchDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().min_h_0().gap_3().p_4()
            .child(heading(i18n::text("study.task.launch-review")))
            .child(div().text_sm().child(self.title.clone()))
            .child(div().id("native-owner-launch-exact").flex_1().min_h_0().overflow_y_scroll().whitespace_normal().text_sm().child(self.summary.clone()))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(approval_visible(e))))
            .child(div().flex().justify_end().gap_2()
                .child(button("native-owner-launch-cancel",i18n::action("agent.cancel")).on_click(cx.listener(|_,_,w,_|w.remove_window())))
                .child(button("native-owner-launch-confirm",i18n::action("study.native.connect")).on_click(cx.listener(|this,_,w,cx|{
                    let Some(review)=this.review.take()else{return};
                    let root=this.root.clone();let project_id=this.project_id.clone();let generation=this.generation;
                    let result=this.owner.update_entity(cx,move|window,cx|{
                        let s=&mut window.scheduler_ui;
                        anyhow::ensure!(s.root.as_ref()==Some(&root)&&s.project_id.as_ref()==Some(&project_id)&&s.project_generation==generation,"Research launch changed");
                        s.assert_project()?;
                        match review{
                            LaunchChoice::Main(r)=>{s.current_runner()?.start_native_coordinator(r,true)?;s.native_owner.pending_main=true;}
                            LaunchChoice::Manual(r)=>{let source=(r.source().task_id.clone(),r.source().task_revision);s.current_runner()?.start_native_manual(r,true,|_|None)?;s.native_owner.pending_manual=Some(source);}
                        }
                        cx.notify();Ok(())
                    }).and_then(|r|r);
                    match result{Ok(())=>w.remove_window(),Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}}
                }))))
    }
}
fn launch_summary(launch:&litshop_plugins::agent_profiles::AgentLaunchReview)->String{
    format!("{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}",
        i18n::text("study.task.profile"),approval_visible(&launch.profile().name),
        i18n::text("study.task.program"),approval_visible(&launch.program().to_string_lossy()),
        i18n::text("study.task.hash"),launch.sha256(),
        i18n::text("study.task.route"),approval_visible(&launch.network_summary()),
        i18n::text("study.task.env"),launch.profile().environment_refs.iter().map(|s|approval_visible(s)).collect::<Vec<_>>().join(", "),
        i18n::text("study.native.launch-limits"))
}

impl SchedulerUi{
    pub(super) fn poll_native_owner(&mut self)->bool{
        let main_selected=self.native_owner.main_selected;
        let before=self.native_owner.main_stamp();
        let manual_before=self.native_owner.manual.as_ref().map(|v|(v.epoch.clone(),v.header.chat.revision,v.active_turn,v.phase,v.archive_failed,v.worker_reaped,v.connection_failure));
        let mut changed=false;
        if let Some(r)=self.runner.as_mut(){
            // A fresh one-use view is issued by the native runtime. Keep the
            // control intent stamp; do not reuse an old token or infer actions.
            self.native_owner.main=r.native_coordinator_status().ok().flatten();
            self.native_owner.manual=r.native_manual_status().ok();
            changed|=std::mem::take(&mut self.native_owner.pending_main);
            changed|=self.native_owner.pending_manual.take().is_some();
            let epoch=self.native_owner.main.as_ref().map(|v|v.epoch.clone());
            if self.native_owner.main_epoch!=epoch {
                self.native_owner.main_epoch=epoch.clone();self.native_owner.main_live_human=None;self.native_owner.main_live=None;
            }
            match r.native_coordinator_updates(){
                Ok(updates)=>for u in updates{
                    if let (Some(v),Some(turn),AcpEvent::AgentText{text})=(self.native_owner.main.as_ref(),u.turn,u.event){
                        if u.local_id!=v.progress.conversation_id||v.active_turn!=Some(turn){continue}
                        let entry=self.native_owner.main_live.get_or_insert((v.epoch.clone(),turn,String::new()));
                        if entry.0!=v.epoch||entry.1!=turn{*entry=(v.epoch.clone(),turn,String::new());}
                        let remaining=128*1024usize-entry.2.len().min(128*1024);
                        let mut bytes=text.len().min(remaining);while !text.is_char_boundary(bytes){bytes-=1;}
                        entry.2.push_str(&text[..bytes]);changed=true;
                    }
                },
                Err(_)=>{if self.error.as_deref()!=Some(i18n::text("study.native.unavailable")){self.error=Some(i18n::text("study.native.unavailable").into());changed=true;}}
            }
            for notice in r.native_owner_notices(){match notice{
                NativeResearchNotice::Reclaim(_)=>{}, // durable decision appears in task list
                NativeResearchNotice::ReclaimUnavailable|NativeResearchNotice::CoordinatorUnavailable|NativeResearchNotice::ManualUnavailable=>{
                    self.error=Some(i18n::text("study.native.unavailable").into());changed=true;
                }
            }}
        }else{self.native_owner.main=None;self.native_owner.manual=None;self.native_owner.pending_main=false;self.native_owner.pending_manual=None;self.native_owner.main_live=None;self.native_owner.main_live_human=None;}
        let now=self.native_owner.main_stamp();
        if let Some(v)=self.native_owner.main.as_ref(){self.native_owner.progress=Some(v.progress.clone());}
        let manual_now=self.native_owner.manual.as_ref().map(|v|(v.epoch.clone(),v.header.chat.revision,v.active_turn,v.phase,v.archive_failed,v.worker_reaped,v.connection_failure));
        if manual_before!=manual_now{
            if let Some(v)=self.native_owner.manual.as_ref(){
                if login_required(v.connection_failure){self.error=Some(i18n::text("study.native.login-required").into());}
                else if v.archive_failed{self.error=Some(i18n::text("study.native.history-failed").into());}
            }
        }
        if manual_before!=manual_now||self.native_owner.manual.as_ref().is_some_and(|v|v.active_turn.is_some()){self.invalidate_archive_tail();}
        // One bounded history page per meaningful change; an owner examining
        // an earlier cursor is not silently jumped to another message.
        if main_selected&&(self.native_owner.main_key!=now||!self.native_owner.main_checked){
            let result=self.assert_project().and_then(|p|self.native_owner.refresh_main_history(&p));
            if result.is_err(){self.native_owner.history.clear();self.native_owner.main_availability=Some(ArchiveAvailability::Unavailable);self.native_owner.main_checked=true;self.error=Some(i18n::text("study.native.history-unavailable").into());}
            self.native_owner.main_key=now.clone();changed=true;
        }
        if main_selected{
            if self.refresh_handoff_history(None).is_err()&&self.error.as_deref()!=Some(i18n::text("study.native.history-unavailable")){
                self.error=Some(i18n::text("study.native.history-unavailable").into());changed=true;
            }
        }
        if let Some(t)=self.selected_task().filter(|t|!t.status.is_active()&&t.status!=TaskStatus::Pending).cloned(){
            let scope=self.project_id.as_ref().map(|p|(p.clone(),self.project_generation,t.id.clone(),t.revision));
            if self.native_owner.manual_source!=scope||manual_before!=manual_now||!self.native_owner.manual_checked{
                let result=self.assert_project().and_then(|p|self.native_owner.refresh_manual_history(&p,&t));
                if result.is_err(){self.native_owner.manual_source=scope;self.native_owner.manual_history.clear();self.native_owner.manual_key=None;self.native_owner.manual_checked=true;self.error=Some(i18n::text("study.native.history-unavailable").into());}
                self.invalidate_archive_tail();changed=true;
            }
        }
        changed||before!=now||manual_before!=manual_now||self.native_owner.main.as_ref().is_some_and(|v|v.active_turn.is_some())||self.native_owner.manual.as_ref().is_some_and(|v|v.active_turn.is_some())
    }
}
impl AgentWindow{
    pub(crate) fn select_native_coordinator(&mut self,root:PathBuf,name:String,generation:u64,window:&mut Window,cx:&mut Context<Self>){
        self.open_scheduler_board(root.clone(),name,generation,window,cx);
        if !self.scheduler_ui.owns_project(&root){return}
        self.scheduler_ui.selected=None;self.scheduler_ui.history=None;self.scheduler_ui.archive=None;self.scheduler_ui.native_owner.main_selected=true;self.scheduler_ui.group_overview=false;
        let result=(||{if self.scheduler_ui.runner.is_none(){self.scheduler_ui.initialize("")?;}
            let p=self.scheduler_ui.assert_project()?;self.scheduler_ui.native_owner.refresh_main_history(&p)?;Ok(())})();
        self.report(result,cx);self.scheduler_ui.native_owner.ensure_main_input(window,cx);cx.notify();
    }
    pub(super) fn ensure_native_owner_composer(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.scheduler_ui.native_owner.main_selected{self.scheduler_ui.native_owner.ensure_main_input(window,cx);}
        else if let Some(task)=self.scheduler_ui.selected_task().filter(|t|!t.status.is_active()&&t.status!=TaskStatus::Pending).cloned(){
            self.scheduler_ui.native_owner.ensure_manual_input(&task,window,cx);
        }
    }
    fn open_native_launch(&mut self,expected:&NativeSelectionStamp,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let state=&mut self.scheduler_ui;expected.check(state)?;let main=expected.main;
        anyhow::ensure!(state.input_action_available(),"Research owner review unavailable");
        let p=state.assert_project()?;let snapshot=p.snapshot()?;
        let (review,title,summary)=if main{
            anyhow::ensure!(state.native_owner.main_selected,"Select Coordinator");
            let binding=p.role_routing()?.selected(&snapshot,litshop_research::study_project::StudyAgentRole::Coordinator).context(i18n::text("study.native.choose-coordinator"))?.id.clone();
            let r=state.current_runner()?.prepare_native_coordinator(&p,&binding,MainWorkflowSelection{metadata:true,checklist:true,delegate:true,result_proposal:true})?;
            let title=i18n::text("study.agent.coordinator").to_string();
            let detail=format!("{}\n\n{}\n\n{}",launch_summary(r.review().launch()),i18n::text("study.native.main-scope"),approval_visible(r.review().prompt()));
            (LaunchChoice::Main(r),title,detail)
        }else{
            let task=state.selected_task().cloned().context("Select a historical task")?;
            let assigned=task.assigned_agent.as_ref().context(i18n::text("study.task.choose-agent"))?;
            let r=state.current_runner()?.prepare_native_manual(&p,&task.id,task.revision,&assigned.profile_id,assigned.profile_revision)?;
            let detail=format!("{}\n\n{}",launch_summary(r.launch()),i18n::text("study.native.manual-scope"));
            (LaunchChoice::Manual(r),approval_visible(&task.title),detail)
        };
        let root=p.root().to_owned();let project_id=snapshot.id;let generation=snapshot.generation;
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.task.launch-review"),560.,420.).min_size(420.,340.),move|owner,_,_|NativeLaunchDialog{owner,root,project_id,generation,review:Some(review),title,summary,error:None})?;
        Ok(())
    }
    fn native_owner_submit(&mut self,expected:&NativeControlStamp,intent:NativeComposerIntent,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;expected.check(s)?;let main=expected.selection.main;
        let input=if main{s.native_owner.main_input.clone()}else{s.native_owner.manual_input.as_ref().map(|(_,_,_,input)|input.clone())}.context("Research composer unavailable")?;
        let text=input.read(cx).value().to_string();
        if main{
            anyhow::ensure!(s.native_owner.main_selected,"Coordinator changed");
            let view=s.native_owner.main.take().context("Coordinator unavailable")?;
            let epoch=view.epoch.clone();let displayed=if view.can_send(){Some(s.result_guard.project_prompt(&text)?)}else{None};
            let action=match intent{NativeComposerIntent::Cancel=>{anyhow::ensure!(view.can_cancel(),"Coordinator stop unavailable");NativeMainAction::Cancel},NativeComposerIntent::Send=>{anyhow::ensure!(view.can_send()&&!text.trim().is_empty(),"Coordinator send unavailable");NativeMainAction::Send(text)}};
            let admitted=s.current_runner()?.native_coordinator_control(view,action,true)?;
            if let Some(turn)=admitted{
                if let Some(displayed)=displayed{s.native_owner.main_live_human=Some((epoch,turn,displayed));}
                input.update(cx,|v,cx|v.set_value("",window,cx));s.native_owner.main_live=None;s.native_owner.main_cursor=None;s.native_owner.main_back.clear();s.native_owner.main_checked=false;
            }
        }else{
            let view=s.native_owner.manual.take().context("Manual session unavailable")?;
            anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");
            let action=match intent{NativeComposerIntent::Cancel=>{anyhow::ensure!(view.can_cancel(),"Manual stop unavailable");ManualAction::Cancel},NativeComposerIntent::Send=>{anyhow::ensure!(view.can_send()&&!text.trim().is_empty(),"Manual send unavailable");ManualAction::Send(text)}};
            let receipt=s.current_runner()?.native_manual_control(view,action,true)?;
            if receipt.admitted_turn.is_some(){
                input.update(cx,|v,cx|v.set_value("",window,cx));
                s.native_owner.manual_cursor=None;s.native_owner.manual_back.clear();s.native_owner.manual_checked=false;
                if !receipt.history_persisted{anyhow::bail!("{}",i18n::text("study.native.sent-not-archived"));}
            }
        }
        cx.notify();Ok(())
    }
    fn native_owner_close(&mut self,expected:&NativeControlStamp)->Result<()>{
        let s=&mut self.scheduler_ui;expected.check(s)?;let main=expected.selection.main;
        if main{let view=s.native_owner.main.take().context("Coordinator unavailable")?;s.current_runner()?.native_coordinator_control(view,NativeMainAction::Close,true)?;}
        else{let view=s.native_owner.manual.take().context("Manual session unavailable")?;anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");s.current_runner()?.native_manual_control(view,ManualAction::Close,true)?;}
        Ok(())
    }
    fn native_manual_reclaim(&mut self,expected:&NativeControlStamp)->Result<()>{
        let s=&mut self.scheduler_ui;expected.check(s)?;anyhow::ensure!(!expected.selection.main,"Manual task required");
        let view=s.native_owner.manual.take().context("Manual session unavailable")?;
        anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");
        s.current_runner()?.native_manual_request_reclaim(view,i18n::text("study.native.reclaim-reason").into(),true)?;Ok(())
    }
    fn native_owner_composer(&self,main:bool,cx:&mut Context<Self>)->Option<Div>{
        let state=&self.scheduler_ui;let ui=&state.native_owner;
        let selection=NativeSelectionStamp::current(state,main)?;
        let input=if main{ui.main_input.clone()?}else{let(t,revision,_,input)=ui.manual_input.as_ref()?;if selection.task.as_ref()!=Some(&(t.clone(),*revision)){return None}input.clone()};
        let stamp=NativeControlStamp::current(state,main);
        let (present,send,cancel,close)=if main{ui.main.as_ref().filter(|_|stamp.is_some()).map(|v|(true,v.can_send(),v.can_cancel(),v.can_close())).unwrap_or_default()}
        else{ui.manual.as_ref().filter(|_|stamp.is_some()).map(|v|(true,v.can_send(),v.can_cancel(),v.can_close())).unwrap_or_default()};
        let typed=!input.read(cx).value().trim().is_empty();
        let pending=if main{ui.pending_main}else{ui.pending_manual.as_ref()==selection.task.as_ref()&&ui.pending_manual.is_some()};
        let other_manual=!main&&ui.manual.as_ref().is_some_and(|v|!v.worker_reaped)&&!present;
        let can_connect=!present&&!pending&&!other_manual&&state.input_action_available();
        let transition=if pending{Some(SessionPhase::Opening)}else if present{stamp.as_ref().map(|v|v.phase)}else{None};
        let close_stamp=stamp.clone();let reclaim_stamp=stamp.clone();let action_stamp=stamp;
        let intent=if cancel{NativeComposerIntent::Cancel}else{NativeComposerIntent::Send};
        Some(div().w_full().flex_none().flex().justify_center().pb_3().child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).rounded_lg().border_1().border_color(rgb(ds::LINE)).flex().flex_col().p_3()
            .child(Input::new(&input).appearance(false).disabled(!send).w_full())
            .child(div().h(px(34.)).flex().items_center().gap_1()
                .children(can_connect.then(||button(if main{"native-main-connect"}else{"native-manual-connect"},i18n::action("study.native.connect")).on_click(cx.listener(move|this,_,w,cx|{let r=this.open_native_launch(&selection,w,cx);this.report(r,cx);}))))
                .children(transition.filter(|p|matches!(p,SessionPhase::Opening|SessionPhase::Closing)).map(|p|muted(i18n::text(if p==SessionPhase::Opening{"study.native.connecting"}else{"study.native.closing"}))))
                .children(other_manual.then(||muted(i18n::text("study.native.other-manual-active"))))
                .children(reclaim_stamp.filter(|_|!main&&send&&ui.main.as_ref().is_some_and(NativeMainView::can_send)).map(|stamp|button("native-manual-reclaim",i18n::action("study.native.reclaim")).on_click(cx.listener(move|this,_,_,cx|{let r=this.native_manual_reclaim(&stamp);this.report(r,cx);}))))
                .child(div().flex_1())
                .children(close_stamp.filter(|_|close).map(|stamp|ds::chat_action(if main{"native-main-close"}else{"native-manual-close"},"close",i18n::action("study.agent.close"),true).on_click(cx.listener(move|this,_,_,cx|{let r=this.native_owner_close(&stamp);this.report(r,cx);}))))
                .children(action_stamp.map(|stamp|session_controls::composer_action(if main{"native-main-send"}else{"native-manual-send"},if cancel{"stop"}else{"send"},i18n::action(if cancel{"study.task.stop"}else{"agent.send"}),cancel||send&&typed,true)
                    .on_click(cx.listener(move|this,_,w,cx|{if cancel||send&&typed{let r=this.native_owner_submit(&stamp,intent,w,cx);this.report(r,cx);}})))))))
    }
    fn native_main_history_page(&mut self,selection:&NativeSelectionStamp,scope:Option<(String,u64,String)>,revision:Option<u64>,page:Option<HistoryCursor>,direction:HistoryMove)->Result<()>{
        let s=&mut self.scheduler_ui;selection.check(s)?;
        let ui=&mut s.native_owner;
        anyhow::ensure!(ui.main_scope==scope&&ui.progress.as_ref().map(|p|p.revision)==revision&&ui.main_page==page,"Coordinator history page changed");
        match direction{
            HistoryMove::First=>{ui.main_back.clear();ui.main_cursor=Some(HistoryCursor{turn_index:0,origin:HistoryOrigin::Human,byte_offset:0});}
            HistoryMove::Previous=>ui.main_cursor=Some(ui.main_back.pop().context("No previous history page")?),
            HistoryMove::Next=>{let next=ui.main_next.clone().context("No next history page")?;let current=ui.main_page.clone().context("History page unavailable")?;push_back_cursor(&mut ui.main_back,current);ui.main_cursor=Some(next);}
            HistoryMove::Recent=>{ui.main_back.clear();ui.main_cursor=None;}
        }
        let p=s.assert_project()?;s.native_owner.refresh_main_history(&p)
    }
    fn native_manual_history_page(&mut self,selection:&NativeSelectionStamp,key:Option<(String,u64)>,page:Option<ChatMessageCursor>,direction:HistoryMove)->Result<()>{
        let s=&mut self.scheduler_ui;selection.check(s)?;
        let t=s.selected_task().cloned().context("Historical task unavailable")?;
        let ui=&mut s.native_owner;
        anyhow::ensure!(ui.manual_key==key&&ui.manual_page==page,"Manual history page changed");
        match direction{
            HistoryMove::First=>{ui.manual_back.clear();ui.manual_cursor=Some(ChatMessageCursor::default());}
            HistoryMove::Previous=>ui.manual_cursor=Some(ui.manual_back.pop().context("No previous history page")?),
            HistoryMove::Next=>{let next=ui.manual_next.clone().context("No next history page")?;let current=ui.manual_page.clone().context("History page unavailable")?;push_back_cursor(&mut ui.manual_back,current);ui.manual_cursor=Some(next);}
            HistoryMove::Recent=>{ui.manual_back.clear();ui.manual_cursor=None;}
        }
        let p=s.assert_project()?;let result=s.native_owner.refresh_manual_history(&p,&t);s.invalidate_archive_tail();result
    }
    fn main_history_controls(&self,cx:&mut Context<Self>)->Option<Div>{
        let selection=NativeSelectionStamp::current(&self.scheduler_ui,true)?;
        let ui=&self.scheduler_ui.native_owner;
        let first=ui.main_page.as_ref().is_some_and(|p|p.turn_index>0||p.byte_offset>0||p.origin!=HistoryOrigin::Human);
        let moves=[(HistoryMove::First,first),(HistoryMove::Previous,!ui.main_back.is_empty()),(HistoryMove::Next,ui.main_next.is_some()),(HistoryMove::Recent,ui.main_cursor.is_some()||ui.main_availability==Some(ArchiveAvailability::Unavailable))];
        let controls=moves.into_iter().filter_map(|(direction,enabled)|enabled.then(||{
            let selection=selection.clone();let scope=ui.main_scope.clone();let revision=ui.progress.as_ref().map(|p|p.revision);let page=ui.main_page.clone();
            button(direction.main_id(),i18n::action(direction.label())).on_click(cx.listener(move|this,_,_,cx|{
                let result=this.native_main_history_page(&selection,scope.clone(),revision,page.clone(),direction);this.report(result,cx);
            }))
        })).collect::<Vec<_>>();
        (!controls.is_empty()).then(||div().w_full().flex().items_center().justify_center().gap_2().children(controls))
    }
    fn manual_history_controls(&self,cx:&mut Context<Self>)->Option<Div>{
        let selection=NativeSelectionStamp::current(&self.scheduler_ui,false)?;
        let ui=&self.scheduler_ui.native_owner;
        let first=ui.manual_page.as_ref().is_some_and(|p|p.message_index>0||p.byte_offset>0);
        let moves=[(HistoryMove::First,first),(HistoryMove::Previous,!ui.manual_back.is_empty()),(HistoryMove::Next,ui.manual_next.is_some()),(HistoryMove::Recent,ui.manual_cursor.is_some())];
        let controls=moves.into_iter().filter_map(|(direction,enabled)|enabled.then(||{
            let selection=selection.clone();let key=ui.manual_key.clone();let page=ui.manual_page.clone();
            button(direction.manual_id(),i18n::action(direction.label())).on_click(cx.listener(move|this,_,_,cx|{
                let result=this.native_manual_history_page(&selection,key.clone(),page.clone(),direction);this.report(result,cx);
            }))
        })).collect::<Vec<_>>();
        (!controls.is_empty()).then(||div().w_full().flex().items_center().justify_center().gap_2().children(controls))
    }
    pub(super) fn render_native_coordinator(&self,window:&Window,cx:&mut Context<Self>)->Div{
        let ui=&self.scheduler_ui.native_owner;
        let title=ui.main_title().unwrap_or_else(||i18n::text("study.agent.coordinator").to_string());
        let exact=ui.main_scope.as_ref().is_some_and(|(project,generation,id)|self.scheduler_ui.project_id.as_ref()==Some(project)&&self.scheduler_ui.project_generation==*generation&&ui.main_id()==Some(id.as_str()));
        let slices=history_slices(ui.history.iter().filter(|_|exact).map(|c|((c.session_epoch.clone(),c.turn,c.origin),c.byte_offset,c.message_complete,c.origin==HistoryOrigin::Human,c.source_truncated,c.text.clone())));
        let rows=slices.into_iter().map(|row|render_history_slice(window,row,false));
        let follow=ui.main_cursor.is_none();
        let live_human=ui.main_live_human.as_ref().filter(|(epoch,turn,_)|follow&&ui.main.as_ref().is_some_and(|v|&v.epoch==epoch&&v.active_turn==Some(*turn))&&!ui.history.iter().any(|h|&h.session_epoch==epoch&&h.turn==*turn&&h.origin==HistoryOrigin::Human));
        let live=ui.main_live.as_ref().filter(|(epoch,turn,text)|follow&&!text.is_empty()&&ui.main.as_ref().is_some_and(|v|&v.epoch==epoch&&v.active_turn==Some(*turn))&&!ui.history.iter().any(|h|&h.session_epoch==epoch&&h.turn==*turn&&h.origin==HistoryOrigin::Assistant));
        div().flex_1().min_h_0().min_w_0().w_full().flex().flex_col().items_center()
            .child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).flex().items_center().gap_2().py_2()
                .child(ds::icon("agent-coordinator",ds::MUTED,24.)).child(div().text_sm().child(title)))
            .children(ui.progress.as_ref().and_then(|p|p.summary.as_ref()).map(|v|div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).text_sm().text_color(rgb(ds::MUTED)).child(approval_visible(&v.value))))
            .child(div().id("native-coordinator-transcript").w_full().max_w(px(CHAT_COLUMN_WIDTH)).min_w_0().flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3()
                .children(self.main_history_controls(cx))
                .children((ui.main_availability==Some(ArchiveAvailability::Unavailable)).then(||muted(i18n::text("study.native.history-unavailable"))))
                .children((ui.main_availability==Some(ArchiveAvailability::Missing)).then(||muted(i18n::text("study.native.history-missing"))))
                .children(rows)
                .children(ui.main_id().and_then(|id|self.render_task_handoffs(id,cx)))
                .children(live_human.map(|(_,_,text)|message_row::text(window,message_row::Origin::ConversationUser,text)))
                .children(live.map(|(_,_,text)|message_row::text(window,message_row::Origin::ApiResponse,text))))
            .children(self.native_owner_composer(true,cx))
    }
    pub(super) fn render_native_manual_history(&self,task:&StudyTask,window:&Window,cx:&mut Context<Self>)->Option<Div>{
        let ui=&self.scheduler_ui.native_owner;
        let scope=(self.scheduler_ui.project_id.clone()?,self.scheduler_ui.project_generation,task.id.clone(),task.revision);
        if ui.manual_source.as_ref()!=Some(&scope){return None;}
        let live=ui.manual.as_ref().filter(|v|ui.manual_cursor.is_none()&&v.header.source.project_id==scope.0&&v.header.source.project_generation==scope.1&&v.header.source.task_id==scope.2&&v.header.source.task_revision==scope.3&&v.active_turn.is_some()&&!v.preview.is_empty());
        let slices=history_slices(ui.manual_history.iter().map(|c|(c.message_index,c.byte_offset,c.message_complete,c.human,false,c.text.clone())));
        let controls=self.manual_history_controls(cx);
        if slices.is_empty()&&live.is_none()&&controls.is_none(){return None;}
        Some(div().w_full().min_w_0().flex().flex_col().gap_3()
            .children(controls)
            .children(slices.into_iter().map(|row|render_history_slice(window,row,true)))
            .children(live.map(|v|div().flex().flex_col().gap_1().child(message_row::text(window,message_row::Origin::ApiResponse,&v.preview)).children(v.preview_truncated.then(||muted(i18n::text("agent.history-truncated")))))))
    }
    pub(super) fn render_native_manual_composer(&self,task:&StudyTask,cx:&mut Context<Self>)->Option<Div>{
        if task.status.is_active()||task.status==TaskStatus::Pending{return None}
        self.native_owner_composer(false,cx)
    }
}


#[cfg(test)]
mod native_history_tests {
    use super::{history_slices,push_back_cursor};
    #[test]
    fn contiguous_utf8_chunks_group_without_inventing_messages(){
        let rows=history_slices([
            (("epoch-a",1,true),0,false,true,false,"前".into()),
            (("epoch-a",1,true),"前".len(),true,true,false,"后".into()),
            (("epoch-a",1,false),0,true,false,true,"答".into()),
            (("epoch-b",1,true),0,true,true,false,"新".into()),
        ]);
        assert_eq!(rows.len(),3);assert_eq!(rows[0].text,"前后");assert!(!rows[0].continued);
        assert!(rows[1].truncated);assert_eq!(rows[2].text,"新");
    }
    #[test]
    fn continuation_and_discontinuous_offsets_are_not_reassembled(){
        let rows=history_slices([
            (1,4,false,true,false,"abcd".into()),
            (1,8,true,true,false,"ef".into()),
            (2,0,false,false,false,"first".into()),
            (2,20,true,false,false,"gap".into()),
        ]);
        assert_eq!(rows.len(),3);assert_eq!(rows[0].text,"abcdef");assert!(rows[0].continued);
        assert_eq!(rows[1].text,"first");assert!(rows[1].continued);assert!(rows[2].continued);
    }
    #[test]
    fn cursor_back_stack_is_bounded_and_preserves_exact_order(){
        let mut cursors=vec![];
        for n in 0..150{push_back_cursor(&mut cursors,(n,n*8));}
        assert_eq!(cursors.len(),128);assert_eq!(cursors.first(),Some(&(22,176)));
        assert_eq!(cursors.pop(),Some((149,1192)));
    }
}
