//! Native owner controls, borrowed from the existing scheduler (one writer).
//! Selecting a coordinator or historical task never launches it automatically.
use super::*;
use litshop_research::{
    native_research_owner::{NativeMainAction,NativeMainLaunchReview,NativeMainView,NativeResearchNotice},
    study_scheduler::{CoordinatorProgress,MainWorkflowSelection,read_main_coordinator},
    task_manual_session::{ManualAction,ManualSessionView,TaskManualHistory,TaskManualLaunchReview},
    agent_chat_catalog::{ChatMessageCursor,ChatMessageChunk},
    research_progress_service::{ResearchProgressView,HistoryOrigin,HistoryChunk,HistoryCursor,MAX_HISTORY_PAGE},
};
use litshop_plugins::acp::AcpEvent;

#[derive(Default)]
pub(super) struct NativeOwnerUi{
    pub main_selected:bool,
    main_input:Option<Entity<InputState>>,
    manual_input:Option<(String,Entity<InputState>)>,
    main:Option<NativeMainView>,
    manual:Option<ManualSessionView>,
    progress:Option<CoordinatorProgress>,
    history:Vec<HistoryChunk>,
    manual_history:Vec<ChatMessageChunk>,
    main_live:Option<(u64,String)>,
    main_epoch:Option<String>,
    main_live_human:Option<(String,u64,String)>,
    main_cursor:Option<HistoryCursor>,
    main_next:Option<HistoryCursor>,
    main_page_start:usize,
    main_key:Option<(String,u64,Option<u64>,Option<u64>)>,
    main_checked:bool,
    manual_source:Option<(String,u64)>,
    manual_key:Option<(String,u64)>,
    _main_sub:Option<gpui::Subscription>,
    _manual_sub:Option<gpui::Subscription>,
}
impl NativeOwnerUi{
    pub fn main_id(&self)->Option<&str>{self.progress.as_ref().map(|p|p.conversation_id.as_str())}
    pub fn main_title(&self)->Option<String>{self.progress.as_ref()?.title.as_ref().map(|v|approval_visible(&v.value))}
    fn ensure_main_input(&mut self,window:&mut Window,cx:&mut Context<AgentWindow>){
        if self.main_input.is_some(){return}
        let input=cx.new(|cx|InputState::new(window,cx).auto_grow(COMPOSER_MIN_ROWS,COMPOSER_MAX_ROWS).placeholder(i18n::text("agent.message")));
        self._main_sub=Some(cx.observe(&input,|_,_,cx|cx.notify()));self.main_input=Some(input);
    }
    fn ensure_manual_input(&mut self,task:&str,window:&mut Window,cx:&mut Context<AgentWindow>){
        if self.manual_input.as_ref().is_some_and(|(id,_)|id==task){return}
        let input=cx.new(|cx|InputState::new(window,cx).auto_grow(COMPOSER_MIN_ROWS,COMPOSER_MAX_ROWS).placeholder(i18n::text("agent.message")));
        self._manual_sub=Some(cx.observe(&input,|_,_,cx|cx.notify()));self.manual_input=Some((task.into(),input));
        self.manual_key=None;self.manual_source=None;self.manual_history.clear();
    }
    fn main_stamp(&self)->Option<(String,u64,Option<u64>,Option<u64>)>{
        self.main.as_ref().map(|v|(v.epoch.clone(),v.progress.revision,v.active_turn,v.completed_turn))
    }
    fn refresh_main_history(&mut self,p:&StudyProject)->Result<()>{
        self.history.clear();self.main_next=None;self.main_page_start=0;let snap=p.snapshot()?;let current=||true;self.main_checked=true;
        let inspected=read_main_coordinator(p,&snap)?;self.progress=inspected.main;
        let Some(main)=self.progress.as_ref()else{self.history.clear();return Ok(())};
        // One bounded read page, with the same journal stamp as the stored
        // transcript. Live deltas are not fabricated into the archive.
        let mut view=ResearchProgressView::open(p,&snap.id,snap.generation,&current)?;
        let scope=view.header(&current)?.scope;
        let first=view.coordinator_history(&scope,&main.conversation_id,main.revision,None,MAX_HISTORY_PAGE,&current)?;
        let cursor=self.main_cursor.clone().filter(|c|c.turn_index<first.total_turns).or_else(||(first.total_turns>4).then(||HistoryCursor{turn_index:first.total_turns-4,origin:HistoryOrigin::Human,byte_offset:0}));
        let rows=if let Some(c)=cursor{view.coordinator_history(&scope,&main.conversation_id,main.revision,Some(c),MAX_HISTORY_PAGE,&current)?}else{first};
        self.main_page_start=rows.chunks.first().map_or(0,|c|c.turn_index);self.main_next=rows.next;self.history=rows.chunks;Ok(())
    }
    fn refresh_manual_history(&mut self,p:&StudyProject,task:&StudyTask)->Result<()>{
        let h=TaskManualHistory::open(p)?;if self.manual_source.as_ref()!=Some(&(task.id.clone(),task.revision)){self.manual_history.clear();self.manual_key=None;}self.manual_source=Some((task.id.clone(),task.revision));
        let current=h.list(&task.id,0,16)?.into_iter().find(|v|v.source.task_revision==task.revision);
        let Some(header)=current else{self.manual_history.clear();self.manual_key=None;return Ok(())};
        let key=(header.chat.id.clone(),header.chat.revision);
        if self.manual_key.as_ref()==Some(&key){return Ok(())}
        let cursor=ChatMessageCursor{message_index:header.chat.message_count.saturating_sub(16),byte_offset:0};
        self.manual_history=h.page(&header.chat.id,header.chat.revision,cursor,32)?.map_or_else(Vec::new,|q|q.chunks);
        self.manual_key=Some(key);Ok(())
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
                            LaunchChoice::Main(r)=>s.current_runner()?.start_native_coordinator(r,true)?,
                            LaunchChoice::Manual(r)=>{s.current_runner()?.start_native_manual(r,true,|_|None)?;}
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
        let manual_before=self.native_owner.manual.as_ref().map(|v|(v.epoch.clone(),v.header.chat.revision,v.active_turn,v.phase));
        if let Some(r)=self.runner.as_mut(){
            // Every call issues a fresh one-use view. Control handlers consume
            // only the current selected view, never a cached model argument.
            self.native_owner.main=r.native_coordinator_status().ok().flatten();
            self.native_owner.manual=r.native_manual_status().ok();
            if let Ok(updates)=r.native_coordinator_updates(){for u in updates{
                if let (Some(turn),AcpEvent::AgentText{text})=(u.turn,u.event){
                    let entry=self.native_owner.main_live.get_or_insert((turn,String::new()));
                    if entry.0!=turn{*entry=(turn,String::new());}
                    let remaining=128*1024usize-entry.1.len().min(128*1024);
                    let mut bytes=text.len().min(remaining);while !text.is_char_boundary(bytes){bytes-=1;}
                    entry.1.push_str(&text[..bytes]);
                }
            }}
            for notice in r.native_owner_notices(){match notice{
                NativeResearchNotice::Reclaim(_)=>{}, // durable decision appears in task list
                NativeResearchNotice::ReclaimUnavailable|NativeResearchNotice::CoordinatorUnavailable|NativeResearchNotice::ManualUnavailable=>{
                    self.error=Some(i18n::text("study.native.unavailable").into());
                }
            }}
        }else{self.native_owner.main=None;self.native_owner.manual=None;}
        let now=self.native_owner.main_stamp();
        if let Some((epoch,_,_,_))=&now{if self.native_owner.main_epoch.as_ref()!=Some(epoch){self.native_owner.main_epoch=Some(epoch.clone());self.native_owner.main_live_human=None;self.native_owner.main_cursor=None;}}
        if let Some(v)=self.native_owner.main.as_ref(){self.native_owner.progress=Some(v.progress.clone());}
        let manual_now=self.native_owner.manual.as_ref().map(|v|(v.epoch.clone(),v.header.chat.revision,v.active_turn,v.phase));
        if manual_before!=manual_now||self.native_owner.manual.as_ref().is_some_and(|v|v.active_turn.is_some()){self.invalidate_archive_tail();}
        // Only read bounded durable history on a meaningful selected change.
        if main_selected&&(self.native_owner.main_key!=now||!self.native_owner.main_checked){
            if let Ok(p)=self.assert_project(){if self.native_owner.refresh_main_history(&p).is_ok(){self.native_owner.main_key=now.clone();}}
        }
        if main_selected{let _=self.refresh_handoff_history(None);}
        if let Some(t)=self.selected_task().filter(|t|!t.status.is_active()&&t.status!=TaskStatus::Pending).cloned(){
            if self.native_owner.manual_source.as_ref()!=Some(&(t.id.clone(),t.revision))||manual_before!=manual_now{if let Ok(p)=self.assert_project(){let _=self.native_owner.refresh_manual_history(&p,&t);}}
        }
        before!=now||manual_before!=manual_now||self.native_owner.main.as_ref().is_some_and(|v|v.active_turn.is_some())||self.native_owner.manual.as_ref().is_some_and(|v|v.active_turn.is_some())
    }
}
impl AgentWindow{
    pub(crate) fn select_native_coordinator(&mut self,root:PathBuf,name:String,generation:u64,window:&mut Window,cx:&mut Context<Self>){
        self.open_scheduler_board(root.clone(),name,generation,window,cx);
        if !self.scheduler_ui.owns_project(&root){return}
        self.scheduler_ui.selected=None;self.scheduler_ui.history=None;self.scheduler_ui.archive=None;self.scheduler_ui.native_owner.main_selected=true;self.scheduler_ui.group_overview=false;
        let result=(||{if self.scheduler_ui.runner.is_none(){self.scheduler_ui.initialize("")?;}
            let p=self.scheduler_ui.assert_project()?;self.scheduler_ui.native_owner.refresh_main_history(&p).or_else(|_|Ok::<_,anyhow::Error>(()))?;Ok(())})();
        self.scheduler_ui.report(result);self.scheduler_ui.native_owner.ensure_main_input(window,cx);cx.notify();
    }
    pub(super) fn ensure_native_owner_composer(&mut self,window:&mut Window,cx:&mut Context<Self>){
        if self.scheduler_ui.native_owner.main_selected{self.scheduler_ui.native_owner.ensure_main_input(window,cx);}
        else if let Some(task)=self.scheduler_ui.selected_task().filter(|t|!t.status.is_active()&&t.status!=TaskStatus::Pending).cloned(){
            self.scheduler_ui.native_owner.ensure_manual_input(&task.id,window,cx);
        }
    }
    fn open_native_launch(&mut self,main:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let state=&mut self.scheduler_ui;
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
    fn native_owner_submit(&mut self,main:bool,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        let s=&mut self.scheduler_ui;
        let input=if main{s.native_owner.main_input.clone()}else{s.native_owner.manual_input.as_ref().map(|(_,input)|input.clone())}.context("Research composer unavailable")?;
        let text=input.read(cx).value().to_string();
        if main{
            anyhow::ensure!(s.native_owner.main_selected,"Coordinator changed");
            let view=s.native_owner.main.take().context("Coordinator unavailable")?;
            let epoch=view.epoch.clone();let displayed=if view.can_send(){Some(s.result_guard.project_prompt(&text)?)}else{None};
            let action=if view.can_cancel(){NativeMainAction::Cancel}else{anyhow::ensure!(view.can_send()&&!text.trim().is_empty(),"Coordinator send unavailable");NativeMainAction::Send(text)};
            let admitted=s.current_runner()?.native_coordinator_control(view,action,true)?;
            if let Some(turn)=admitted{
                if let Some(displayed)=displayed{s.native_owner.main_live_human=Some((epoch,turn,displayed));}
                input.update(cx,|v,cx|v.set_value("",window,cx));s.native_owner.main_live=None;s.native_owner.main_cursor=None;s.native_owner.main_checked=false;
            }
        }else{
            let view=s.native_owner.manual.take().context("Manual session unavailable")?;
            anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");
            let action=if view.can_cancel(){ManualAction::Cancel}else{anyhow::ensure!(view.can_send()&&!text.trim().is_empty(),"Manual send unavailable");ManualAction::Send(text)};
            let sent=s.current_runner()?.native_manual_control(view,action,true)?.admitted_turn.is_some();
            if sent{input.update(cx,|v,cx|v.set_value("",window,cx));}
        }
        cx.notify();Ok(())
    }
    fn native_owner_close(&mut self,main:bool)->Result<()>{
        let s=&mut self.scheduler_ui;
        if main{let view=s.native_owner.main.take().context("Coordinator unavailable")?;s.current_runner()?.native_coordinator_control(view,NativeMainAction::Close,true)?;}
        else{let view=s.native_owner.manual.take().context("Manual session unavailable")?;anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");s.current_runner()?.native_manual_control(view,ManualAction::Close,true)?;}
        Ok(())
    }
    fn native_manual_reclaim(&mut self)->Result<()>{
        let s=&mut self.scheduler_ui;
        let view=s.native_owner.manual.take().context("Manual session unavailable")?;
        anyhow::ensure!(s.selected.as_deref()==Some(view.header.source.task_id.as_str()),"Historical task changed");
        s.current_runner()?.native_manual_request_reclaim(view,i18n::text("study.native.reclaim-reason").into(),true)?;Ok(())
    }
    fn native_owner_composer(&self,main:bool,cx:&mut Context<Self>)->Option<Div>{
        let state=&self.scheduler_ui;let ui=&state.native_owner;
        let input=if main{ui.main_input.clone()?}else{let(t,input)=ui.manual_input.as_ref()?;if state.selected.as_ref()!=Some(t){return None}input.clone()};
        let (present,send,cancel,close)=if main{ui.main.as_ref().map(|v|(true,v.can_send(),v.can_cancel(),v.can_close())).unwrap_or_default()}
        else{ui.manual.as_ref().filter(|v|state.selected.as_deref()==Some(v.header.source.task_id.as_str())&&!v.worker_reaped).map(|v|(true,v.can_send(),v.can_cancel(),v.can_close())).unwrap_or_default()};
        let typed=!input.read(cx).value().trim().is_empty();
        Some(div().w_full().flex_none().flex().justify_center().pb_3().child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).rounded_lg().border_1().border_color(rgb(ds::LINE)).flex().flex_col().p_3()
            .child(Input::new(&input).appearance(false).disabled(!send).w_full())
            .child(div().h(px(34.)).flex().items_center().gap_1()
                .children((!present).then(||button(if main{"native-main-connect"}else{"native-manual-connect"},i18n::action("study.native.connect")).on_click(cx.listener(move|this,_,w,cx|{let r=this.open_native_launch(main,w,cx);this.scheduler_ui.report(r);cx.notify();}))))
                .children((!main&&send&&ui.main.as_ref().is_some_and(NativeMainView::can_send)).then(||button("native-manual-reclaim",i18n::action("study.native.reclaim")).on_click(cx.listener(|this,_,_,cx|{let r=this.native_manual_reclaim();this.scheduler_ui.report(r);cx.notify();}))))
                .child(div().flex_1())
                .children(close.then(||ds::chat_action(if main{"native-main-close"}else{"native-manual-close"},"close",i18n::action("study.agent.close"),true).on_click(cx.listener(move|this,_,_,cx|{let r=this.native_owner_close(main);this.scheduler_ui.report(r);cx.notify();}))))
                .children(present.then(||session_controls::composer_action(if main{"native-main-send"}else{"native-manual-send"},if cancel{"stop"}else{"send"},i18n::action(if cancel{"study.task.stop"}else{"agent.send"}),cancel||send&&typed,true)
                    .on_click(cx.listener(move|this,_,w,cx|{if cancel||send&&typed{let r=this.native_owner_submit(main,w,cx);this.scheduler_ui.report(r);cx.notify();}})))))))
    }
    fn native_main_history_page(&mut self,cursor:Option<HistoryCursor>)->Result<()>{
        let s=&mut self.scheduler_ui;anyhow::ensure!(s.native_owner.main_selected,"Coordinator changed");
        let p=s.assert_project()?;s.native_owner.main_cursor=cursor;s.native_owner.refresh_main_history(&p)
    }
    pub(super) fn render_native_coordinator(&self,window:&Window,cx:&mut Context<Self>)->Div{
        let ui=&self.scheduler_ui.native_owner;
        let title=ui.main_title().unwrap_or_else(||i18n::text("study.agent.coordinator").to_string());
        let rows=ui.history.iter().map(|chunk|message_row::text(window,if chunk.origin==HistoryOrigin::Human{message_row::Origin::ConversationUser}else{message_row::Origin::ApiResponse},&chunk.text));
        let older=ui.main_page_start.saturating_sub(4);let next=ui.main_next.clone();
        let live_human=ui.main_live_human.as_ref().filter(|(epoch,turn,_)|ui.main.as_ref().is_some_and(|v|&v.epoch==epoch&&v.active_turn==Some(*turn))&&!ui.history.iter().any(|h|&h.session_epoch==epoch&&h.turn==*turn&&h.origin==HistoryOrigin::Human));
        div().flex_1().min_h_0().min_w_0().w_full().flex().flex_col().items_center()
            .child(div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).flex().items_center().gap_2().py_2()
                .child(ds::icon("agent-coordinator",ds::MUTED,24.)).child(div().text_sm().child(title)))
            .children(ui.progress.as_ref().and_then(|p|p.summary.as_ref()).map(|v|div().w_full().max_w(px(CHAT_COLUMN_WIDTH)).text_sm().text_color(rgb(ds::MUTED)).child(approval_visible(&v.value))))
            .child(div().id("native-coordinator-transcript").w_full().max_w(px(CHAT_COLUMN_WIDTH)).flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3()
                .children((ui.main_page_start>0).then(||button("native-main-older",i18n::action("agent.archive.older")).on_click(cx.listener(move|this,_,_,cx|{
                    let r=this.native_main_history_page(Some(HistoryCursor{turn_index:older,origin:HistoryOrigin::Human,byte_offset:0}));this.scheduler_ui.report(r);cx.notify();
                }))))
                .children(rows)
                .children(ui.main_id().and_then(|id|self.render_task_handoffs(id,cx)))
                .children(next.map(|cursor|button("native-main-next",i18n::action("agent.more")).on_click(cx.listener(move|this,_,_,cx|{let r=this.native_main_history_page(Some(cursor.clone()));this.scheduler_ui.report(r);cx.notify();}))))
                .children(live_human.map(|(_,_,text)|message_row::text(window,message_row::Origin::ConversationUser,text)))
                .children(ui.main.as_ref().and_then(|v|v.active_turn).and_then(|turn|ui.main_live.as_ref().filter(|(t,text)|*t==turn&&!text.is_empty())).map(|(_,text)|message_row::text(window,message_row::Origin::ApiResponse,text))))
            .children(self.native_owner_composer(true,cx))
    }
    pub(super) fn render_native_manual_history(&self,task:&StudyTask,window:&Window)->Option<Div>{
        let ui=&self.scheduler_ui.native_owner;
        if ui.manual_input.as_ref().is_none_or(|(id,_)|id!=&task.id){return None;}
        let live=ui.manual.as_ref().filter(|v|v.header.source.task_id==task.id&&v.active_turn.is_some()&&!v.preview.is_empty());
        if ui.manual_history.is_empty()&&live.is_none(){return None;}
        Some(div().w_full().flex().flex_col().gap_3()
            .children(ui.manual_history.iter().map(|r|message_row::text(window,if r.human{message_row::Origin::ConversationUser}else{message_row::Origin::ApiResponse},&r.text)))
            .children(live.map(|v|message_row::text(window,message_row::Origin::ApiResponse,&v.preview))))
    }
    pub(super) fn render_native_manual_composer(&self,task:&StudyTask,cx:&mut Context<Self>)->Option<Div>{
        if task.status.is_active()||task.status==TaskStatus::Pending{return None}
        self.native_owner_composer(false,cx)
    }
}
