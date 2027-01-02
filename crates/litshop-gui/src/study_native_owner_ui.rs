//! Native owner controls, borrowed from the existing scheduler (one writer).
//! Selecting a coordinator or historical task never launches it automatically.
use super::*;
#[path="native_graph_control_ui.rs"] mod graph_control_ui;
#[path="native_resident_verification_ui.rs"] mod resident_verification_ui;
#[path="native_group_read_scope_ui.rs"] mod group_read_ui;
#[path="task_replacement_ui.rs"] mod replacement_ui;
pub(in crate::agent_ui) use replacement_ui::reserved_replacement_command;
#[path="native_webview_agent_actions.rs"] pub(crate) mod webview_actions;
use group_read_ui::{GroupReadDraft,attached_literature,reviewed_read_text,READ_PAGE};
use litshop_research::{
    native_research_owner::{NativeMainAction,NativeMainLaunchReview,NativeMainView,NativeResearchNotice},
    delegated_run_policy::{DelegatedRoleSelection,DelegatedRunScopeReview,DelegatedRunScopeStatus,delegated_read_tool_choices},
    study_project::{StudyAgentBinding,LiteratureSnapshot},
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
    replacement:Option<replacement_ui::ReplacementView>,
    pending_main:bool,
    pending_manual:Option<(String,u64)>,
    group_status:Option<DelegatedRunScopeStatus>,
    resident_view:Option<litshop_research::study_runner::NativeResidentOwnerView>,
    group_reviewed_summary:Option<(String,Vec<String>)>,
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
    manual_archived_source:bool,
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
    fn group_epoch(&self)->Option<&str>{
        let v=self.main.as_ref()?;
        (v.progress.actor.as_ref().is_some_and(|a|a.session_epoch==v.epoch)
            &&matches!(v.phase,SessionPhase::Ready|SessionPhase::Running)
            &&v.progress.phase==litshop_research::study_scheduler::CoordinatorPhase::RecordedActive).then_some(v.epoch.as_str())
    }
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
    fn refresh_manual_history(&mut self,p:&StudyProject,task:&StudyTask,replacement:Option<&litshop_research::study_scheduler::TaskReplacementReceipt>)->Result<()>{
        self.manual_checked=false;
        let snap=p.snapshot()?;let source=(snap.id,snap.generation,task.id.clone(),task.revision);
        if self.manual_source.as_ref()!=Some(&source){
            self.manual_history.clear();self.manual_key=None;self.manual_cursor=None;self.manual_page=None;
            self.manual_next=None;self.manual_back.clear();self.manual_source=Some(source.clone());
        }
        let h=TaskManualHistory::open(p)?;
        let mut header=h.current(&task.id,task.revision)?;let mut archived=false;let mut expected_revision=source.3;
        // Archiving changes scheduler task revision but must not hide the
        // old exact terminal manual dialogue. Never infer from the new task
        // or reuse an old manual actor as the current live actor.
        if header.is_none(){if let Some(r)=replacement.filter(|r|task.status==TaskStatus::Invalidated&&r.old_task_id==task.id&&r.sequence==task.revision&&r.project_id==source.0&&r.project_generation==source.1){
            if let Some(old)=h.current(&task.id,r.old_revision)?{
                anyhow::ensure!(old.source.status==r.old_status&&old.source.attempt_id.as_deref()==Some(r.old_attempt_id.as_str()),"Archived manual history receipt changed");
                expected_revision=r.old_revision;archived=true;header=Some(old);
            }
        }}
        if archived!=self.manual_archived_source{self.manual_cursor=None;self.manual_back.clear();self.manual_archived_source=archived;}
        let Some(header)=header else {
            self.manual_history.clear();self.manual_key=None;self.manual_page=None;self.manual_next=None;self.manual_checked=true;return Ok(())
        };
        anyhow::ensure!(header.source.project_id==source.0&&header.source.project_generation==source.1&&header.source.task_id==source.2&&header.source.task_revision==expected_revision,"Manual history source changed");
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
#[derive(Clone)]
struct GroupRoleChoice{binding:StudyAgentBinding,profile:AgentProfile,selected:bool,allow_auth:bool,reads:GroupReadDraft}
impl GroupRoleChoice{
    fn needs_auth(&self)->bool{!self.profile.environment_refs.is_empty()||self.profile.persistent_auth_home}
    fn selectable(&self)->bool{self.profile.enabled&&self.binding.role.is_delegatable()&&!self.binding.retired}
}
struct GroupScopeDialog{
    owner:DialogOwner<AgentWindow>,selection:NativeSelectionStamp,epoch:String,
    rows:Vec<GroupRoleChoice>,limit:usize,parallel:usize,
    read_attached:Vec<LiteratureSnapshot>,read_attached_ids:BTreeSet<String>,read_open:Option<usize>,read_search:Entity<InputState>,read_limit:usize,
    review:Option<DelegatedRunScopeReview>,details:Vec<String>,
    active:Option<DelegatedRunScopeStatus>,error:Option<String>,settled:bool,
}
impl GroupScopeDialog{
    fn ready(&self)->bool{
        let selected=self.rows.iter().filter(|row|row.selected).collect::<Vec<_>>();
        !self.settled&&!selected.is_empty()&&selected.len()<=64&&selected.iter().all(|row|row.selectable()&&(!row.needs_auth()||row.allow_auth)&&row.reads.valid(&self.read_attached_ids))
            &&(1..=self.limit).contains(&self.parallel)
    }
    fn close(&mut self,window:&mut Window,cx:&mut Context<Self>){
        // A successful approval is terminal even if native close fails.
        // Restore the exact Win32 owner outside the button's event dispatch.
        let weak=cx.weak_entity();
        window.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}
            else{let _=weak.update(cx,|this,cx|{this.error=Some(i18n::text("agent.settings.close-owner-unavailable").into());cx.notify();});}
        });
    }
    fn prepare(&mut self,cx:&mut Context<Self>){
        if !self.ready()||self.review.is_some(){return;}
        let selected=self.rows.iter().filter(|row|row.selected).cloned().collect::<Vec<_>>();
        let selection=self.selection.clone();let epoch=self.epoch.clone();let parallel=self.parallel;
        let result=self.owner.update_entity(cx,move|owner,_|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;anyhow::ensure!(s.native_owner.group_epoch()==Some(epoch.as_str()),"Coordinator actor changed");
            let project=s.assert_project()?;let snapshot=project.snapshot()?;
            let requested=selected.iter().map(|r|DelegatedRoleSelection{binding_id:r.binding.id.clone(),allow_profile_auth:r.allow_auth}).collect();
            let reads=selected.iter().filter_map(|r|r.reads.selection(&r.binding.id)).collect::<Vec<_>>();
            let lifecycle_only=reads.is_empty();
            let review=if lifecycle_only{s.current_runner()?.prepare_native_delegated_runs(&project,requested,parallel)?}
                else{s.current_runner()?.prepare_native_delegated_runs_with_reads(&project,requested,reads,parallel)?};
            anyhow::ensure!(review.project_id()==selection.project&&review.project_generation()==selection.generation&&review.coordinator_epoch()==epoch
                &&review.max_parallel()==parallel&&review.lifecycle_only()==lifecycle_only&&review.roles().len()==selected.len(),"Group launch review changed");
            anyhow::ensure!(review.roles().iter().all(|r|selected.iter().any(|p|r.binding()==&p.binding&&r.launch().profile()==&p.profile&&r.allows_profile_auth()==p.allow_auth
                &&r.read_scope().map(|s|s.selection())==p.reads.selection(&p.binding.id).as_ref())),
                "Role, read scope or model profile changed; reopen this review");
            let details=review.roles().iter().map(|r|->Result<String>{
                let binding=r.binding();let launch=r.launch();
                // Only names of auth references, never resolve secret values.
                let auth=i18n::text(if r.allows_profile_auth(){"study.native.group-auth-allowed"}else{"study.native.group-auth-denied"});
                let args=launch.profile().launch_args().ok().and_then(|a|serde_json::to_string(&a).ok()).and_then(|v|s.result_guard.project_prompt(&v).ok()).unwrap_or_else(||i18n::text("study.native.group-args-unavailable").into());
                let auxiliary=launch.auxiliary_hashes().iter().map(|(p,sha)|format!("{}: {}",approval_visible(&p.to_string_lossy()),sha)).collect::<Vec<_>>().join("\n");
                let mode=launch.effective_tool_transport()?;
                let transport=format!("{}: {}",i18n::text("agent.settings.transport"),i18n::text(if mode.uses_xml(){"agent.settings.xml"}else{"agent.settings.native"}));
                let base=format!("{} · {}\n{}\n{}\n{}: {}\n{}\n{}: {}\n{}",i18n::text(study_agent_roles_ui::role_key(binding.role)),approval_visible(&binding.name),
                    launch_summary(launch),transport,i18n::text("study.native.group-argv"),approval_visible(&args),auth,i18n::text("study.native.group-auth-home"),i18n::text(if launch.profile().persistent_auth_home{"study.native.group-auth-allowed"}else{"study.native.group-auth-denied"}),auxiliary);
                let read=match r.read_scope(){
                    Some(read)=>{
                        let requested=selected.iter().find(|p|p.binding==*binding).and_then(|p|p.reads.selection(&p.binding.id)).context("Group read selection changed")?;
                        reviewed_read_text(read,&snapshot,&requested)?
                    }
                    None=>i18n::text("study.native.group-lifecycle-only").into(),
                };
                Ok(format!("{base}\n{read}"))
            }).collect::<Result<Vec<_>>>()?;
            Ok::<_,anyhow::Error>((review,details))
        }).and_then(|r|r);
        match result{
            Ok((review,details))=>{self.review=Some(review);self.details=details;self.error=None;}
            Err(_)=>self.error=Some(i18n::text("study.native.group-review-failed").into()),
        }
        cx.notify();
    }
    fn approve(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(review)=self.review.take()else{return;};let selection=self.selection.clone();let epoch=self.epoch.clone();let details=self.details.clone();
        let expected_read_roles=review.roles().iter().filter(|r|r.read_scope().is_some()).count();
        let result=self.owner.update_entity(cx,move|owner,cx|{
            selection.check(&owner.scheduler_ui)?;
            anyhow::ensure!(owner.scheduler_ui.native_owner.group_epoch()==Some(epoch.as_str()),"Coordinator actor changed");
            let question_handler=owner.lifecycle_questions.delegated_handler(selection.project.clone());
            let s=&mut owner.scheduler_ui;
            s.current_runner()?.approve_native_delegated_runs(review,true,Some(question_handler))?;
            // Approval does not substitute for the verified live scope.
            let status=s.current_runner()?.native_delegated_runs_status();
            s.native_owner.group_reviewed_summary=status.as_ref().map(|v|(v.coordinator_epoch.clone(),details));
            s.native_owner.group_status=status;
            anyhow::ensure!(s.native_owner.group_status.as_ref().is_some_and(|v|v.coordinator_epoch==epoch&&v.read_role_count==expected_read_roles),"Approved group policy unavailable");
            cx.notify();Ok(())
        }).and_then(|r|r);
        match result{Ok(())=>{self.settled=true;self.close(window,cx);},Err(_)=>{self.error=Some(i18n::text("study.native.group-review-expired").into());cx.notify();}}
    }
    fn revoke(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let selection=self.selection.clone();let epoch=self.epoch.clone();let expected=self.active.clone();
        let result=self.owner.update_entity(cx,move|owner,cx|{
            let s=&mut owner.scheduler_ui;selection.check(s)?;
            let current=s.current_runner()?.native_delegated_runs_status();
            anyhow::ensure!(current==expected&&current.as_ref().is_some_and(|v|v.coordinator_epoch==epoch),"Group scope changed");
            s.current_runner()?.revoke_native_delegated_runs();
            let status=s.current_runner()?.native_delegated_runs_status();s.native_owner.group_status=status;
            s.native_owner.group_reviewed_summary=None;
            cx.notify();Ok(())
        }).and_then(|r|r);
        match result{Ok(())=>{self.settled=true;self.close(window,cx);},Err(_)=>{self.error=Some(i18n::text("study.native.group-review-expired").into());cx.notify();}}
    }
}
impl Render for GroupScopeDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let choosing=self.review.is_none()&&self.active.is_none()&&!self.settled;
        let ready=self.ready();let parallel=self.parallel;let limit=self.limit;
        let header=if let Some(active)=&self.active{format!("{} · {} {} · {} {} · {} {}/{}",i18n::text("study.native.group-enabled"),i18n::text("study.native.group-role-count"),active.role_count,i18n::text("study.native.group-read-role-count"),active.read_role_count,i18n::text("study.native.group-parallel"),active.effective_parallel,active.max_parallel)}
            else{format!("{} {}",i18n::text("study.native.group-parallel"),parallel)};
        div().size_full().min_h_0().flex().flex_col().gap_3().p_4()
            .child(div().text_sm().child(header))
            .child(muted(i18n::text("study.native.group-scope")))
            .child(muted(i18n::text("study.native.group-trusted-process")))
            .children(choosing.then(||div().flex().items_center().gap_2()
                .children((1..=limit).map(|value|{
                    let chosen=value==parallel;
                    div().id(("group-parallel",value)).h(px(30.)).min_w(px(36.)).rounded_md().border_1().border_color(rgb(ds::LINE)).flex().items_center().justify_center().cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))).when(chosen,|d|d.bg(rgb(ds::HOVER))).child(value.to_string())
                        .on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none()&&this.active.is_none()&&(1..=this.limit).contains(&value){this.parallel=value;cx.notify();}}))
                }))))
            .child(div().id("group-scope-rows").flex_1().min_h_0().min_w_0().overflow_y_scroll().flex().flex_col().gap_2()
                .children(choosing.then(||self.rows.iter().enumerate().map(|(index,row)|{
                    let selected=row.selected;let eligible=row.selectable();let auth=row.allow_auth;
                    div().w_full().min_w_0().rounded_md().bg(rgb(ds::SURFACE)).p_2().flex().flex_col().gap_2()
                        .child(div().flex().items_center().gap_2()
                            .child(ds::neutral_checkbox(("group-role",index),selected,eligible,i18n::text("study.native.group-role-count").into(),cx)
                                .when(eligible,|d|d.on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none()&&this.active.is_none(){if let Some(r)=this.rows.get_mut(index).filter(|r|r.selectable()){r.selected=!r.selected;if !r.selected{r.reads.clear();if this.read_open==Some(index){this.read_open=None;}}cx.notify();}}}))))
                            .child(ds::icon(study_agent_roles_ui::role_icon_name(row.binding.role),ds::MUTED,22.))
                            .child(div().flex_1().min_w_0().flex().flex_col()
                                .child(div().text_sm().child(approval_visible(&row.binding.name)))
                                .child(muted(format!("{} · {}",i18n::text(study_agent_roles_ui::role_key(row.binding.role)),approval_visible(&row.profile.name))))))
                        .children((selected&&row.needs_auth()).then(||div().flex().items_center().gap_2()
                            .child(ds::neutral_checkbox(("group-profile-auth",index),auth,true,i18n::text("study.native.group-auth-opt-in").into(),cx)
                                .on_click(cx.listener(move|this,_,_,cx|{if this.review.is_none()&&this.active.is_none(){if let Some(r)=this.rows.get_mut(index).filter(|r|r.selected&&r.needs_auth()){r.allow_auth=!r.allow_auth;cx.notify();}}})))
                            .child(div().flex_1().min_w_0().text_sm().child(i18n::text("study.native.group-auth-opt-in")))))
                        .children(selected.then(||self.render_role_reads(index,row,cx)))
                }).collect::<Vec<_>>()).into_iter().flatten())
                .children((!choosing).then(||self.details.iter().map(|detail|div().w_full().min_w_0().p_2().rounded_md().bg(rgb(ds::SURFACE)).text_sm().whitespace_normal().child(detail.clone())).collect::<Vec<_>>()).into_iter().flatten())
                .children((choosing&&self.rows.is_empty()).then(||muted(i18n::text("study.native.group-no-roles")))))
            .children(self.error.as_ref().map(|s|div().text_sm().text_color(rgb(ds::DANGER)).child(s.clone())))
            .child(div().flex().justify_end().gap_2()
                .child(button("group-close",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
                .children((choosing&&ready).then(||button("group-prepare",i18n::action("study.native.group-review")).on_click(cx.listener(|this,_,_,cx|this.prepare(cx)))))
                .children((self.review.is_some()&&!self.settled).then(||button("group-approve",i18n::action("study.native.group-approve")).on_click(cx.listener(|this,_,w,cx|this.approve(w,cx)))))
                .children((self.active.is_some()&&!self.settled).then(||button("group-revoke",i18n::action("study.native.group-revoke")).on_click(cx.listener(|this,_,w,cx|this.revoke(w,cx))))))
    }
}
enum LaunchChoice{Main(NativeMainLaunchReview),Manual(TaskManualLaunchReview)}
struct NativeLaunchDialog{
    owner:DialogOwner<AgentWindow>,
    root:PathBuf,project_id:String,generation:u64,
    review:Option<LaunchChoice>,
    title:String,summary:String,
    error:Option<String>,
}
impl NativeLaunchDialog{
    fn close(&mut self,window:&mut Window,cx:&mut Context<Self>){
        // A consumed launch review remains consumed even if closing the
        // exact owned window must be retried.
        let weak=cx.weak_entity();
        window.defer(cx,move|w,cx|{
            if owned_dialog::prepare_child_close(w,cx){w.remove_window();}
            else{let _=weak.update(cx,|this,cx|{this.error=Some(i18n::text("agent.settings.close-owner-unavailable").into());cx.notify();});}
        });
    }
}
impl Render for NativeLaunchDialog{
    fn render(&mut self,_:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        div().size_full().flex().flex_col().min_h_0().gap_3().p_4()
            .child(heading(i18n::text("study.task.launch-review")))
            .child(div().text_sm().child(self.title.clone()))
            .child(div().id("native-owner-launch-exact").flex_1().min_h_0().overflow_y_scroll().whitespace_normal().text_sm().child(self.summary.clone()))
            .children(self.error.as_ref().map(|e|div().text_sm().text_color(rgb(ds::DANGER)).child(approval_visible(e))))
            .child(div().flex().justify_end().gap_2()
                .child(button("native-owner-launch-cancel",i18n::action("agent.cancel")).on_click(cx.listener(|this,_,w,cx|this.close(w,cx))))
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
                    match result{Ok(())=>this.close(w,cx),Err(e)=>{this.error=Some(format!("{e:#}"));cx.notify();}}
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
        let telemetry_before=self.native_owner.main.as_ref().and_then(|v|v.telemetry.clone());
        let manual_telemetry_before=self.native_owner.manual.as_ref().and_then(|v|v.telemetry.clone());
        let manual_before=self.native_owner.manual.as_ref().map(|v|(v.epoch.clone(),v.header.chat.revision,v.active_turn,v.phase,v.archive_failed,v.worker_reaped,v.connection_failure));
        let mut changed=false;
        // Read only the actual live native resident view; durable delegation
        // alone never means a verifier is running.
        let resident_project=if self.native_owner.resident_view.is_some()||self.native_owner.progress.as_ref().is_some_and(|p|p.resident_verifier.is_some()){self.assert_project().ok()}else{None};
        if let Some(r)=self.runner.as_mut(){
            if let Some(project)=resident_project.as_ref(){
                let view=r.native_resident_owner_view(project).ok().flatten();
                changed|=self.native_owner.resident_view!=view;self.native_owner.resident_view=view;
            }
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
            let group=r.native_delegated_runs_status();
            changed|=self.native_owner.group_status!=group;
            if group.is_none(){self.native_owner.group_reviewed_summary=None;}
            self.native_owner.group_status=group;
            for notice in r.native_owner_notices(){match notice{
                NativeResearchNotice::Reclaim(_)=>{changed=true;}, // durable decision appears in task list
                NativeResearchNotice::DelegatedRunStarted{..}=>{changed=true;}
                NativeResearchNotice::DelegatedRunUnavailable{..}=>{self.error=Some(i18n::text("study.native.group-dispatch-unavailable").into());changed=true;}
                NativeResearchNotice::CoordinatorAuthenticationRequired{..}=>{self.error=Some(i18n::text("study.native.login-required").into());changed=true;}
                NativeResearchNotice::ResearchRecoveryRequired=>{self.error=Some(i18n::text("study.native.recovery-required").into());changed=true;}
                NativeResearchNotice::ReclaimUnavailable|NativeResearchNotice::CoordinatorUnavailable|NativeResearchNotice::ManualUnavailable=>{
                    self.error=Some(i18n::text("study.native.unavailable").into());changed=true;
                }
            }}
        }else{self.native_owner.main=None;self.native_owner.manual=None;self.native_owner.pending_main=false;self.native_owner.pending_manual=None;self.native_owner.group_status=None;self.native_owner.resident_view=None;self.native_owner.group_reviewed_summary=None;self.native_owner.main_live=None;self.native_owner.main_live_human=None;}
        let now=self.native_owner.main_stamp();
        // Idle usage/config updates on the same admitted actor must repaint,
        // independently of the exact one-use action/progress stamp.
        changed|=telemetry_before.as_ref()!=self.native_owner.main.as_ref().and_then(|v|v.telemetry.as_ref());
        changed|=manual_telemetry_before.as_ref()!=self.native_owner.manual.as_ref().and_then(|v|v.telemetry.as_ref());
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
                let replacement=if t.status==TaskStatus::Invalidated{self.runner.as_ref().and_then(|r|r.task_replacement_history(&t.id).ok()).and_then(|rows|rows.into_iter().find(|r|r.old_task_id==t.id&&r.sequence==t.revision))}else{None};
                let result=self.assert_project().and_then(|p|self.native_owner.refresh_manual_history(&p,&t,replacement.as_ref()));
                if result.is_err(){self.native_owner.manual_source=scope;self.native_owner.manual_history.clear();self.native_owner.manual_key=None;self.native_owner.manual_checked=true;self.error=Some(i18n::text("study.native.history-unavailable").into());}
                self.invalidate_archive_tail();changed=true;
            }
        }
        changed|=self.refresh_replacement_view();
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
    fn open_group_delegation(&mut self,selection:&NativeSelectionStamp,epoch:&str,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;selection.check(s)?;
        anyhow::ensure!(selection.main&&s.native_owner.group_epoch()==Some(epoch)&&s.input_action_available(),"Coordinator group scope unavailable");
        let project=s.assert_project()?;let snapshot=project.snapshot()?;
        let status=s.current_runner()?.native_delegated_runs_status();
        let limit=s.current_runner()?.max_active();
        let registry=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
        let rows=project.role_routing()?.bindings(&snapshot).into_iter().filter_map(|binding|{
            if binding.retired||!binding.role.is_delegatable(){return None}
            let profile=registry.profiles.iter().find(|p|p.id==binding.profile_id&&p.enabled&&binding.role.allows_profile(p))?.clone();
            let choices=delegated_read_tool_choices(&binding,&profile).unwrap_or_default();
            let reads=GroupReadDraft::new(choices.project_tools,choices.literature_tools);
            Some(GroupRoleChoice{binding,profile,selected:false,allow_auth:false,reads})
        }).collect::<Vec<_>>();
        let mut details=Vec::new();
        if let Some(active)=status.as_ref(){if active.coordinator_epoch==epoch{
            details=s.native_owner.group_reviewed_summary.as_ref().filter(|(e,_)|e==epoch).map(|(_,rows)|rows.clone()).unwrap_or_default();
        }}
        let read_attached=attached_literature(&snapshot);
        let read_attached_ids=read_attached.iter().map(|r|r.unit_id.clone()).collect();
        let selection=selection.clone();let epoch=epoch.to_owned();s.native_owner.group_status=status.clone();
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.native.group-title"),680.,520.).min_size(440.,360.),
            move|owner,window,cx|{
                window.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
                let read_search=cx.new(|cx|InputState::new(window,cx).placeholder(i18n::text("study.native.group-read-search")));
                cx.subscribe(&read_search,|this:&mut GroupScopeDialog,_,event,cx|{
                    if matches!(event,gpui_component::input::InputEvent::Change){this.read_limit=READ_PAGE;cx.notify();}
                }).detach();
                GroupScopeDialog{owner,selection,epoch,rows,limit,parallel:limit,read_attached,read_attached_ids,read_open:None,read_search,read_limit:READ_PAGE,review:None,details,active:status,error:None,settled:false}
            })?;
        Ok(())
    }
    fn group_delegation_action(&self,cx:&mut Context<Self>)->Option<gpui::Stateful<Div>>{
        let s=&self.scheduler_ui;let selection=NativeSelectionStamp::current(s,true)?;
        let epoch=s.native_owner.group_epoch()?.to_owned();
        let enabled=s.input_action_available();
        let active=s.native_owner.group_status.as_ref().is_some_and(|g|g.coordinator_epoch==epoch);
        let action=ds::chat_action("coordinator-group-delegation",if active{"shield"}else{"play"},
            i18n::action(if active{"study.native.group-enabled"}else{"study.native.group-title"}),enabled);
        Some(action.when(enabled,|d|d.on_click(cx.listener(move|this,_,window,cx|{
            let result=this.open_group_delegation(&selection,&epoch,window,cx);this.report(result,cx);
        }))))
    }
    fn open_native_launch(&mut self,expected:&NativeSelectionStamp,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.open_native_launch_with_closed(expected,window,cx,None)
    }
    /// Same actual reviewed native launch. The optional native-host token
    /// only observes the exact owned review child actually closing, never
    /// approval, provider start or task completion. Native UI path unchanged.
    fn open_native_launch_with_closed(&mut self,expected:&NativeSelectionStamp,window:&mut Window,cx:&mut Context<Self>,closed:Option<std::rc::Rc<std::cell::Cell<bool>>>)->Result<()>{
        let state=&mut self.scheduler_ui;expected.check(state)?;let main=expected.main;
        anyhow::ensure!(state.input_action_available(),"Research owner review unavailable");
        let p=state.assert_project()?;let snapshot=p.snapshot()?;
        let (review,title,summary)=if main{
            anyhow::ensure!(state.native_owner.main_selected,"Select Coordinator");
            let routing=p.role_routing()?;
            let binding=routing.selected(&snapshot,litshop_research::study_project::StudyAgentRole::Coordinator).context(i18n::text("study.native.choose-coordinator"))?.clone();
            let profiles=AgentRegistry::load(&litshop_plugins::agent_profiles::default_registry_path()?)?;
            let profile=profiles.profiles.iter().find(|v|v.id==binding.profile_id&&v.enabled).context("Coordinator profile unavailable")?;
            let xml=profile.review()?.effective_tool_transport()?.uses_xml();
            // Native/Both retain the existing selection. XML can prepare a
            // candidate only when that exact profile explicitly enables the
            // proposal tool. Neither path publishes without owner review.
            let result_proposal=!xml||profile.tool_ceiling().contains(litshop_research::research_result_tools::PROPOSE_TOOL);
            let r=state.current_runner()?.prepare_native_coordinator(&p,&binding.id,MainWorkflowSelection{metadata:true,checklist:true,delegate:true,result_proposal})?;
            anyhow::ensure!(r.review().uses_xml()==xml,"Coordinator transport changed; review again");
            let title=i18n::text("study.agent.coordinator").to_string();
            let transport=format!("{}: {}",i18n::text("agent.settings.transport"),i18n::text(if r.review().uses_xml(){"agent.settings.xml"}else{"agent.settings.native"}));
            let detail=format!("{}\n{}\n\n{}\n\n{}",launch_summary(r.review().launch()),transport,i18n::text("study.native.main-scope"),approval_visible(r.review().prompt()));
            (LaunchChoice::Main(r),title,detail)
        }else{
            let task=state.selected_task().cloned().context("Select a historical task")?;
            let assigned=task.assigned_agent.as_ref().context(i18n::text("study.task.choose-agent"))?;
            let r=state.current_runner()?.prepare_native_manual(&p,&task.id,task.revision,&assigned.profile_id,assigned.profile_revision)?;
            let detail=format!("{}\n\n{}",launch_summary(r.launch()),i18n::text("study.native.manual-scope"));
            (LaunchChoice::Manual(r),approval_visible(&task.title),detail)
        };
        let root=p.root().to_owned();let project_id=snapshot.id;let generation=snapshot.generation;
        owned_dialog::open(window,cx,DialogSpec::new(i18n::text("study.task.launch-review"),560.,420.).min_size(420.,340.),move|owner,window,cx|{
            window.on_window_should_close(cx,|w,cx|owned_dialog::prepare_child_close(w,cx));
            if let Some(closed)=closed{
                // Registry calls this only for the exact actual child close,
                // live parent owner and no replacement dialog. Registration
                // failure leaves token false, never fabricates settlement.
                let _=owner.on_closed(cx,move|_,_,_|closed.set(true));
            }
            NativeLaunchDialog{owner,root,project_id,generation,review:Some(review),title,summary,error:None}
        })?;
        Ok(())
    }
    fn native_owner_submit(&mut self,expected:&NativeControlStamp,intent:NativeComposerIntent,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;expected.check(s)?;let main=expected.selection.main;
        let input=if main{s.native_owner.main_input.clone()}else{s.native_owner.manual_input.as_ref().map(|(_,_,_,input)|input.clone())}.context("Research composer unavailable")?;
        let text=input.read(cx).value().to_string();
        if matches!(intent,NativeComposerIntent::Send){anyhow::ensure!(!replacement_ui::reserved_replacement_command(&text),"{}",i18n::text("study.replacement.unavailable"));}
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
        let command_available=!main&&can_connect&&state.replacement_available(&selection);
        let command=command_available&&replacement_ui::replacement_command(input.read(cx).value().as_ref());
        let command_scope=selection.clone();
        let transition=if pending{Some(SessionPhase::Opening)}else if present{stamp.as_ref().map(|v|v.phase)}else{None};
        let close_stamp=stamp.clone();let reclaim_stamp=stamp.clone();let action_stamp=stamp;
        let intent=if cancel{NativeComposerIntent::Cancel}else{NativeComposerIntent::Send};
        let capability_scope=selection.clone();
        let capability_epoch=NativeControlStamp::current(state,main).map(|s|s.epoch);
        let capability_id=ui.main_id().map(str::to_owned);
        let compact=self.study_column.width()<600.;
        let weak=cx.weak_entity();let menu_selection=selection.clone();
        // Connect and disconnect are the original exact owner handlers,
        // now in the existing Agent position rather than separate inline
        // buttons. Pending/unauthorized selections do not get a new grant.
        let agent=session_controls::flat_dropdown(if main{"native-main-agent"}else{"native-manual-agent"},"agent",
            if present{"Agent"}else{"Agent —"},i18n::text("agent.choose"),can_connect||close,compact,cx)
            .dropdown_menu_with_anchor(gpui::Corner::BottomLeft,move|menu,_,_|{
                let mut menu=menu;
                if can_connect{
                    let weak=weak.clone();let selection=menu_selection.clone();
                    menu=menu.item(PopupMenuItem::new(i18n::text("study.native.connect")).on_click(move|_,window,cx|{
                        let _=weak.update(cx,|this,cx|{let r=this.open_native_launch(&selection,window,cx);this.report(r,cx);});
                    }));
                }
                if let Some(stamp)=close_stamp.as_ref().filter(|_|close){
                    let weak=weak.clone();let stamp=stamp.clone();
                    menu=menu.item(PopupMenuItem::new(i18n::text("agent.disconnect")).on_click(move|_,_,cx|{
                        let _=weak.update(cx,|this,cx|{let r=this.native_owner_close(&stamp);this.report(r,cx);});
                    }));
                }
                menu
            });
        let missing_action=action_stamp.is_none()&&!command_available;
        let actions=session_controls::canonical_composer_action_row()
            .child(session_controls::study_composer_source_slots(cx))
            .child(self.composer_capabilities_button(if main{"native-main-capabilities"}else{"native-manual-capabilities"},move|this|{
                let s=&this.scheduler_ui;capability_scope.check(s).ok()?;
                let epoch=capability_epoch.as_deref()?;
                let current=NativeControlStamp::current(s,main)?;
                if current.epoch!=epoch||!matches!(current.phase,SessionPhase::Ready|SessionPhase::Running){return None}
                if !main{return Some(vec![])} // historical manual dialogue is tool-free
                s.runner.as_ref()?.composer_main_capabilities(&capability_scope.project,capability_scope.generation,capability_id.as_deref()?,epoch)
            },cx))
            .children(transition.filter(|p|matches!(p,SessionPhase::Opening|SessionPhase::Closing)).map(|p|muted(i18n::text(if p==SessionPhase::Opening{"study.native.connecting"}else{"study.native.closing"}))))
            .children(other_manual.then(||muted(i18n::text("study.native.other-manual-active"))))
            .children(reclaim_stamp.filter(|_|!main&&send&&ui.main.as_ref().is_some_and(NativeMainView::can_send)).map(|stamp|button("native-manual-reclaim",i18n::action("study.native.reclaim")).on_click(cx.listener(move|this,_,_,cx|{let r=this.native_manual_reclaim(&stamp);this.report(r,cx);}))))
            .child(div().flex_1().min_w_0())
            .child(session_controls::study_composer_voice_slot(cx))
            .children(command_available.then(||session_controls::composer_action_themed("native-manual-replacement","send",i18n::action("study.replacement.review"),command,true,cx)
                .on_click(cx.listener(move|this,_,w,cx|{if command{let result=this.open_replacement_dialog(&command_scope,w,cx);this.report(result,cx);}}))))
            .children(action_stamp.map(|stamp|session_controls::composer_action_themed(if main{"native-main-send"}else{"native-manual-send"},if cancel{"stop"}else{"send"},i18n::action(if cancel{"study.task.stop"}else{"agent.send"}),cancel||send&&typed,true,cx)
                .on_click(cx.listener(move|this,_,w,cx|{if cancel||send&&typed{let r=this.native_owner_submit(&stamp,intent,w,cx);this.report(r,cx);}}))))
            .children(missing_action.then(||session_controls::composer_action_themed("native-owner-send-unavailable","send",i18n::action("agent.send"),false,true,cx)));
        let telemetry=if main&&present{
            NativeControlStamp::current(state,true).and_then(|stamp|ui.main.as_ref().filter(|view|
                stamp.epoch==view.epoch&&view.progress.project_id==selection.project&&matches!(stamp.phase,SessionPhase::Ready|SessionPhase::Running)))
                .and_then(|view|view.telemetry.as_ref().map(|t|(t,view.epoch.as_str())))
        }else if !main&&present{
            // The manually opened terminal-task conversation has its own
            // actor and reviewed lease. It must never display main/history
            // observations from a different task or the original attempt.
            NativeControlStamp::current(state,false).and_then(|stamp|ui.manual.as_ref().filter(|view|
                stamp.epoch==view.epoch&&view.header.source.project_id==selection.project
                    &&view.header.source.project_generation==selection.generation
                    &&selection.task.as_ref().is_some_and(|(id,rev)|id==&view.header.source.task_id&&*rev==view.header.source.task_revision)
                    &&!view.archive_failed&&!view.worker_reaped&&matches!(stamp.phase,SessionPhase::Ready|SessionPhase::Running)))
                .and_then(|view|view.telemetry.as_ref().map(|t|(t,view.epoch.as_str())))
        }else{None};
        let frame=session_controls::canonical_composer_frame(cx).max_w(px(CHAT_COLUMN_WIDTH))
            .child(session_controls::canonical_composer_authority().child(session_controls::study_composer_unknown_authority(cx)))
            .child(session_controls::canonical_composer_surface(cx)
                .child(Input::new(&input).appearance(false).disabled(!send&&!command_available).w_full())
                .children(command_available.then(||muted(i18n::text("study.replacement.command-hint"))))
                .child(actions))
            .child(session_controls::study_composer_toolbar_observed(agent,if main{"main"}else{"manual"},compact,telemetry,cx));
        Some(div().w_full().min_w_0().flex_none().flex().justify_center().px_3().pb_3().child(frame))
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
        let replacement=if t.status==TaskStatus::Invalidated{s.runner.as_ref().and_then(|r|r.task_replacement_history(&t.id).ok()).and_then(|rows|rows.into_iter().find(|r|r.old_task_id==t.id&&r.sequence==t.revision))}else{None};
        let p=s.assert_project()?;let result=s.native_owner.refresh_manual_history(&p,&t,replacement.as_ref());s.invalidate_archive_tail();result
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
    fn render_coordinator_checklist(&self,cx:&mut Context<Self>)->Option<Div>{
        let s=&self.scheduler_ui;let selection=NativeSelectionStamp::current(s,true)?;
        let main=s.native_owner.progress.as_ref()?;
        if main.project_id!=selection.project||main.checklist.is_empty(){return None;}
        let id=main.conversation_id.clone();let measure=self.study_column.clone();let weak=cx.weak_entity();
        let mut items=main.checklist.values().collect::<Vec<_>>();
        items.sort_by_key(|t|(t.created_ms,t.id.as_str()));
        let visible=items.iter().filter(|t|t.status!=TodoStatus::Invalidated);
        let total=visible.clone().count();let done=visible.clone().filter(|t|t.status==TodoStatus::Done).count();
        let current=visible.clone().find(|t|t.status==TodoStatus::Running).or_else(||visible.clone().find(|t|t.status==TodoStatus::Pending));
        use super::super::study_project_ui::dashboard::{TodoHeaderSummary,todo_disclosure_trigger};
        let summary=if total>0&&done==total{Some(TodoHeaderSummary::Complete)}else{current.map(|t|TodoHeaderSummary::Current(t.title.clone()))};
        let trigger=todo_disclosure_trigger("coordinator-todo-toggle",done,total,summary,measure.width());
        // The overlay uses the actual measured conversation column, not
        // viewport width; expanding does not consume transcript/composer space.
        Some(div().w_full().min_w_0().child(gpui_component::popover::Popover::new("coordinator-checklist-overlay").trigger(trigger)
            .anchor(gpui::Corner::TopLeft).appearance(false).overlay_closable(true)
            .content(move|_,window,pcx|{
                let width=measure.width().min(CHAT_COLUMN_WIDTH);let height=(f32::from(window.viewport_size().height)-420.).clamp(48.,220.);
                weak.update(pcx,|owner,_|{
                    let progress=owner.scheduler_ui.native_owner.progress.as_ref().filter(|p|p.conversation_id==id&&p.project_id==selection.project&&selection.check(&owner.scheduler_ui).is_ok());
                    let mut rows=progress.map(|p|p.checklist.values().collect::<Vec<_>>()).unwrap_or_default();rows.sort_by_key(|r|(r.created_ms,r.id.as_str()));
                    div().id("coordinator-checklist-rows").w(px(width.max(0.))).max_h(px(height)).border_1().border_color(rgb(ds::LINE)).bg(rgb(ds::SURFACE)).rounded_lg().px_2().py_1().overflow_y_scroll().flex().flex_col()
                        .children(rows.into_iter().map(|row|{
                            let invalid=row.status==TodoStatus::Invalidated;
                            let (color,key)=match row.status{TodoStatus::Pending=>(0xC99524,"study.task.pending"),TodoStatus::Running=>(ds::MUTED,"study.task.running"),TodoStatus::Done=>(0x278757,"study.task.succeeded"),TodoStatus::Invalidated=>(ds::MUTED,"study.task.invalidated")};
                            let timing=[(row.started_ms,"study.task.started-at"),(row.ended_ms,"study.task.ended-at"),(row.invalidated_ms,"study.task.invalidated-at")].into_iter().filter_map(|(value,key)|value.and_then(|ms|chrono::DateTime::<chrono::Utc>::from_timestamp_millis(i64::try_from(ms).ok()?)).map(|d|format!("{} {}",i18n::text(key),d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S")))).collect::<Vec<_>>();
                            div().w_full().min_w_0().flex().flex_col().gap_1().py_1()
                                .child(div().flex().items_center().gap_2().child(ds::state_icon(if row.status==TodoStatus::Done{"check"}else{"clock"},color,14.))
                                    .child(div().flex_1().min_w_0().text_sm().when(invalid,|d|d.line_through().text_color(rgb(ds::MUTED))).child(approval_visible(&row.title)))
                                    .child(div().text_xs().text_color(rgb(color)).child(i18n::compact(key))))
                                // Exact start/end from journal; no estimated
                                // work time or fabricated invalidation reason.
                                .children((!timing.is_empty()).then(||muted(timing.join(" · "))))
                        }))
                }).unwrap_or_else(|_|div().id("coordinator-checklist-unavailable"))
            })))
    }
    fn coordinator_owner_rules_action(&self,cx:&mut Context<Self>)->impl IntoElement{
        let weak=cx.weak_entity();let has_main=self.scheduler_ui.native_owner.main_id().is_some();
        Button::new("coordinator-owner-rules").ghost().small().label(i18n::compact("agent.rules.title")).dropdown_menu(move|menu,_,_|{
            let mut menu=menu;for (scope,key,available) in [(super::super::owner_rules_ui::RuleScope::Research,"agent.rules.research",true),(super::super::owner_rules_ui::RuleScope::Task,"agent.rules.task",has_main)]{
                let owner=weak.clone();menu=menu.item(PopupMenuItem::new(i18n::text(key)).disabled(!available).on_click(move|_,w,cx|{let _=owner.update(cx,|this,cx|{let r=this.open_owner_rules(scope,w,cx);this.report(r,cx);});}));
            }menu
        })
    }
    pub(super) fn render_native_coordinator(&self,window:&Window,cx:&mut Context<Self>)->Div{
        let ui=&self.scheduler_ui.native_owner;
        let selection=NativeSelectionStamp::current(&self.scheduler_ui,true);
        let progress=ui.progress.as_ref().filter(|p|selection.as_ref().is_some_and(|stamp|p.project_id==stamp.project));
        let title=progress.and_then(|p|p.title.as_ref().map(|v|approval_visible(&v.value))).unwrap_or_else(||i18n::text("study.agent.coordinator").to_string());
        let exact=ui.main_scope.as_ref().is_some_and(|(project,generation,id)|self.scheduler_ui.project_id.as_ref()==Some(project)&&self.scheduler_ui.project_generation==*generation&&ui.main_id()==Some(id.as_str()));
        let slices=history_slices(ui.history.iter().filter(|_|exact).map(|c|((c.session_epoch.clone(),c.turn,c.origin),c.byte_offset,c.message_complete,c.origin==HistoryOrigin::Human,c.source_truncated,c.text.clone())));
        let rows=slices.into_iter().map(|row|render_history_slice(window,row,false));
        let follow=ui.main_cursor.is_none();
        let live_human=ui.main_live_human.as_ref().filter(|(epoch,turn,_)|follow&&ui.main.as_ref().is_some_and(|v|&v.epoch==epoch&&v.active_turn==Some(*turn))&&!ui.history.iter().any(|h|&h.session_epoch==epoch&&h.turn==*turn&&h.origin==HistoryOrigin::Human));
        let live=ui.main_live.as_ref().filter(|(epoch,turn,text)|follow&&!text.is_empty()&&ui.main.as_ref().is_some_and(|v|&v.epoch==epoch&&v.active_turn==Some(*turn))&&!ui.history.iter().any(|h|&h.session_epoch==epoch&&h.turn==*turn&&h.origin==HistoryOrigin::Assistant));
        let summary=progress.and_then(|p|p.summary.as_ref()).map(|v|v.value.as_str()).filter(|v|!v.trim().is_empty());
        let copy=selection.as_ref().zip(progress).and_then(|(stamp,main)|{
            let reference=task_header_chrome::coordinator_reference(&stamp.project,stamp.generation,&main.conversation_id,main.revision,&title,summary)?;
            Some((stamp.clone(),main.conversation_id.clone(),main.revision,reference))
        });
        let copy_enabled=copy.is_some();let collapsed=self.scheduler_ui.header_summary_collapsed;
        // Actual latest visible archived receipt only, never interpreted as
        // this Coordinator's aggregate/current provider usage.
        let stats=ui.history.iter().filter(|chunk|exact&&chunk.project_generation==self.scheduler_ui.project_generation&&chunk.ended_ms.is_some()&&chunk.telemetry.is_some())
            .max_by_key(|chunk|(chunk.turn_index,chunk.turn)).and_then(|chunk|chunk.telemetry.as_ref()).map(|row|&row.statistics);
        let header=div().id("canonical-study-coordinator-header").w_full().min_w_0().flex_shrink_0().flex().flex_col().gap_1()
            .child(div().w_full().min_w_0().h(px(28.)).flex().items_center().gap_1()
                .child(task_header_chrome::icon("coordinator-header-collapse",if collapsed{"chevron-right"}else{"chevron-down"},
                    if collapsed{"study.header.expand-summary"}else{"study.header.collapse-summary"},true,cx)
                    .on_click(cx.listener(|this,_,_,cx|{this.scheduler_ui.header_summary_collapsed=!this.scheduler_ui.header_summary_collapsed;cx.notify();})))
                .child(task_header_chrome::icon("coordinator-header-copy","copy","study.header.copy-reference",copy_enabled,cx)
                    .when(copy_enabled,|el|el.on_click(cx.listener(move|this,_,_,cx|{
                        let Some((stamp,id,revision,reference))=copy.as_ref()else{return};
                        if stamp.check(&this.scheduler_ui).is_ok()&&this.scheduler_ui.native_owner.progress.as_ref().is_some_and(|p|&p.conversation_id==id&&p.revision==*revision){
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(reference.clone()));
                        }
                    }))))
                .child(task_header_chrome::icon("coordinator-header-refresh-unavailable","refresh","study.header.reassembly-unavailable",false,cx))
                .child(task_header_chrome::icon("coordinator-header-delete-unavailable","trash","study.header.delete-unavailable",false,cx))
                .child(div().flex_1().min_w_0())
                .child(task_header_chrome::statistics("coordinator-observed-statistics",stats,true,None,cx)))
            .child(div().w_full().min_w_0().flex().items_center().gap_2().py_1()
                .child(ds::icon("agent-coordinator",ds::MUTED,18.)).child(div().flex_1().min_w_0().text_sm().truncate().child(title))
                .children(self.group_delegation_action(cx)).children(self.graph_control_action(cx)).children(self.resident_verification_action(cx)).child(self.coordinator_owner_rules_action(cx)))
            .children((!collapsed).then_some(summary).flatten().map(task_header_chrome::summary))
            .children(self.render_coordinator_checklist(cx));
        div().flex_1().min_h_0().min_w_0().w_full().flex().flex_col().items_center().child(header)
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
            .children(ui.manual_archived_source.then(||muted(i18n::text("study.replacement.archived-manual"))))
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
