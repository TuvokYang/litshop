use anyhow::{Context,Result};
use litshop_rpc::{
    application_request::Method,application_response::Result as Reply,frame::Direction,
    research_progress_page::Rows,research_progress_selection::Kind,client::{Client,SpawnOptions},*,
};
use litshop_research::{study_project::StudyProject,study_scheduler::{StudyStore,TaskSpec,TaskStatus,TodoStatus}};
use prost::Message;
use std::{collections::BTreeMap,path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio}};
use uuid::Uuid;

fn daemon()->PathBuf{env!("CARGO_BIN_EXE_litshopd").into()}
struct Fixture{
    _tmp:tempfile::TempDir,lib:PathBuf,base:PathBuf,project:StudyProject,empty:StudyProject,archive:PathBuf,
    store:StudyStore,task:String,child:String,run:String,todo:String,invalidated:String,
}
fn rev(store:&StudyStore,id:&str)->Result<u64>{
    Ok(store.snapshot()?.tasks.into_iter().find(|t|t.id==id).context("fixture task")?.revision)
}
fn fixture()->Result<Fixture>{
    let temp=tempfile::tempdir()?;
    let lib=temp.path().join("private-library-path");
    let base=temp.path().join("private-study-path");
    let archive=temp.path().join("private-archive-path");
    drop(litshop_core::Library::open(&lib)?);std::fs::create_dir(&archive)?;
    let project=StudyProject::create(&base,&lib,"Research fixture","PRIVATE_DESCRIPTION")?;
    let empty=StudyProject::create(&base,&lib,"Empty study","")?;
    let control=project.root().join("schedule");std::fs::create_dir(&control)?;
    let mut store=StudyStore::create(&control,"Research plan","PRIVATE_GOAL")?;
    let task=store.add_task(TaskSpec{prompt_config:None, title:"Parent task".into(),prompt:"PRIVATE_PROMPT".into(),dependencies:vec![],parent_id:None})?;
    let child=store.add_task(TaskSpec{prompt_config:None, title:"Child task".into(),prompt:"PRIVATE_CHILD_PROMPT".into(),
        dependencies:vec![task.clone()],parent_id:Some(task.clone())})?;
    let todo=store.add_todo(store.snapshot()?.revision,&task,rev(&store,&task)?,None,"Collect evidence",&||true)?;
    let invalidated=store.add_todo(store.snapshot()?.revision,&task,rev(&store,&task)?,None,"Retained obsolete row",&||true)?;
    let dash=store.dashboard()?;let item_rev=dash.todos.iter().find(|t|t.id==invalidated).unwrap().revision;
    store.set_todo_status(dash.schedule.revision,&task,rev(&store,&task)?,None,&invalidated,item_rev,TodoStatus::Invalidated,
        "Owner changed plan",&||true)?;
    let first=store.claim_ready(1,&BTreeMap::from([(task.clone(),rev(&store,&task)?)]))?.pop().unwrap().run_id;
    store.mark_running(&task,&first)?;store.finish(&task,&first,TaskStatus::Failed,"PRIVATE_PRIOR_OUTPUT")?;
    store.retry(&task,rev(&store,&task)?,"Owner reviewed retry")?;
    let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),rev(&store,&task)?)]))?.pop().unwrap().run_id;
    store.mark_running(&task,&run)?;
    Ok(Fixture{_tmp:temp,lib,base,project,empty,archive,store,task,child,run,todo,invalidated})
}
fn opts(f:&Fixture,research:bool)->SpawnOptions{
    let mut opt=SpawnOptions::new(daemon(),f.lib.clone(),"progress-fixture");
    if research{opt.research_base=Some(f.base.clone());}
    opt
}
fn tasks()->ResearchProgressSelection{ResearchProgressSelection{kind:Some(Kind::Tasks(Empty{}))}}
fn todos(task_id:Option<String>)->ResearchProgressSelection{ResearchProgressSelection{kind:Some(Kind::Todos(ResearchTodosSelection{task_id}))}}
fn attempts(task_id:String)->ResearchProgressSelection{ResearchProgressSelection{kind:Some(Kind::Attempts(ResearchAttemptsSelection{task_id}))}}
fn typed_error<T:std::fmt::Debug>(result:Result<T>,code:i32){
    assert_eq!(result.unwrap_err().downcast_ref::<RpcError>().map(|err|err.code),Some(code));
}
fn assert_no_paths<T:Message>(value:&T,f:&Fixture){
    let bytes=value.encode_to_vec();let wire=String::from_utf8_lossy(&bytes);
    for private in [f._tmp.path().to_str().unwrap(),"private-library-path","private-study-path","private-archive-path",
        "PRIVATE_PROMPT","PRIVATE_CHILD_PROMPT","PRIVATE_PRIOR_OUTPUT","PRIVATE_GOAL","PRIVATE_DESCRIPTION"]{
        assert!(!wire.contains(private),"RPC leaked private path/body");
    }
}
#[test]
fn actual_daemon_owned_live_scheduler_progress_and_exact_pagination()->Result<()>{
    let mut f=fixture()?;let p=f.project.snapshot()?;let before=f.store.dashboard()?;
    let mut c=Client::connect_with_progress_archive(opts(&f,true),f.archive.clone())?;
    let cap=c.capabilities();
    assert!(cap.research_progress&&cap.research_read&&!cap.agent_runtime_bridge&&!cap.mutation&&!cap.event_subscription);
    assert_eq!(cap.research_progress_max_views,2);assert_eq!(cap.research_progress_max_page,32);
    let opened=c.open_research_progress(p.id.clone(),p.generation)?;
    assert_no_paths(&opened,&f);let scope=opened.scope.clone().unwrap();
    assert_eq!(scope.schedule_revision,Some(before.schedule.revision));assert!(scope.schedule_sha256.as_ref().is_some_and(|s|s.len()==64));
    assert_eq!(opened.total_tasks,2);assert_eq!(opened.total_todos,2);assert_eq!(opened.total_attempts,2);
    assert_eq!(opened.todo_progress.unwrap().total,1);assert!(opened.schedule_initialized&&!opened.transcript_text_available);
    assert_eq!(opened.telemetry_archive,ResearchArchiveAvailability::Missing as i32);
    // Archive readers must not create empty directories or scan the device default.
    assert_eq!(std::fs::read_dir(&f.archive)?.count(),0);
    let page=c.read_research_progress_page(scope.clone(),tasks(),None,1)?;
    assert_no_paths(&page,&f);assert_eq!(page.total,2);let next=page.next.clone().unwrap();
    let Some(Rows::Tasks(mut first))=page.rows else{panic!("task page")};
    let page=c.read_research_progress_page(scope.clone(),tasks(),Some(next),1)?;
    let Some(Rows::Tasks(mut second))=page.rows else{panic!("task continuation")};
    assert!(page.next.is_none());first.rows.append(&mut second.rows);
    let parent=first.rows.iter().find(|t|t.id==f.task).unwrap();let child=first.rows.iter().find(|t|t.id==f.child).unwrap();
    assert_eq!(parent.active_run.as_deref(),Some(f.run.as_str()));assert_eq!(parent.status,ResearchTaskStatus::Running as i32);
    assert!(parent.times.as_ref().unwrap().started_ms.is_some()&&parent.times.as_ref().unwrap().ended_ms.is_none());
    assert_eq!(child.parent_id.as_deref(),Some(f.task.as_str()));assert_eq!(child.blocked_by,vec![f.task.clone()]);
    assert!(parent.latest_recorded_turn.is_none()&&parent.effective_work.is_none(),"no fake stats");
    let page=c.read_research_progress_page(scope.clone(),todos(None),None,32)?;
    assert_no_paths(&page,&f);let Some(Rows::Todos(t))=page.rows else{panic!("shared TODO")};
    assert_eq!(t.rows.len(),2);let invalidated=t.rows.iter().find(|t|t.id==f.invalidated).unwrap();
    assert_eq!(invalidated.status,ResearchTodoStatus::Invalidated as i32);assert_eq!(invalidated.invalidated_reason.as_deref(),Some("Owner changed plan"));
    assert!(invalidated.invalidated_ms.is_some());
    assert!(t.rows.iter().any(|row|row.id==f.todo));
    let page=c.read_research_progress_page(scope.clone(),todos(Some(f.child.clone())),None,32)?;
    assert_eq!(page.total,0);
    let page=c.read_research_progress_page(scope.clone(),attempts(f.task.clone()),None,32)?;
    let Some(Rows::Attempts(a))=page.rows else{panic!("attempts")};
    assert_eq!(a.rows.len(),2);assert_eq!(a.rows[0].attempt_id,f.run);assert_eq!(a.rows[1].status,ResearchTaskStatus::Failed as i32);
    assert!(a.rows[1].ended_ms.is_some()&&a.rows[1].latest_recorded_turn.is_none());
    // Viewed live writer while it held the exclusive lease: no recovery or mutation.
    assert_eq!(f.store.dashboard()?,before);
    let empty=f.empty.snapshot()?;let h=c.open_research_progress(empty.id.clone(),empty.generation)?;
    assert!(!h.schedule_initialized&&h.scope.as_ref().unwrap().schedule_revision.is_none());
    assert!(!f.empty.root().join("schedule").exists());
    typed_error(c.open_research_progress(empty.id.clone(),empty.generation),-32032);
    c.release_research_progress(h.scope.unwrap())?;
    f.store.finish(&f.task,&f.run,TaskStatus::Failed,"PRIVATE_TERMINAL_OUTPUT")?;
    typed_error(c.read_research_progress_page(scope.clone(),tasks(),None,1),-32031);
    c.release_research_progress(scope.clone())?; // stale exact held handle may be explicitly released
    typed_error(c.release_research_progress(scope.clone()),-32031);
    let fresh=c.open_research_progress(p.id.clone(),p.generation)?;
    assert_ne!(fresh.scope.as_ref().unwrap().view_id,scope.view_id);
    assert_ne!(fresh.scope.as_ref().unwrap().schedule_revision,scope.schedule_revision);
    c.release_research_progress(fresh.scope.unwrap())?;
    c.stop();
    Ok(())
}
struct Wire{child:Child,input:Option<ChildStdin>,output:ChildStdout,id:u64,caps:Capabilities}
impl Wire{
    fn start(f:&Fixture,base:Option<&Path>)->Result<Self>{
        let mut cmd=Command::new(daemon());cmd.arg("--library").arg(&f.lib);
        if let Some(base)=base{cmd.arg("--research-base").arg(base);}
        cmd.env_clear();
        for key in ["SystemRoot","WINDIR","TEMP","TMP"]{if let Some(v)=std::env::var_os(key){cmd.env(key,v);}}
        let mut child=cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input=child.stdin.take().unwrap();let output=child.stdout.take().unwrap();
        let mut w=Self{child,input:Some(input),output,id:0,caps:Capabilities::default()};
        let Reply::Capabilities(caps)=w.call(Method::Initialize(Initialize{protocol_version:1,client_name:"raw-progress-fixture".into(),host:None}))? else{panic!("initialize")};
        w.caps=caps;Ok(w)
    }
    fn call(&mut self,method:Method)->Result<Reply>{
        self.id+=1;
        write_frame(self.input.as_mut().unwrap(),&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.id,method:Some(method)}))})?;
        let frame=read_frame(&mut self.output)?.context("daemon disconnected")?;
        let Some(Direction::ApplicationResponse(reply))=frame.direction else{panic!("unexpected direction")};
        assert_eq!(reply.request_id,self.id);Ok(reply.result.unwrap())
    }
    fn open(&mut self,id:String,generation:u64)->Result<Reply>{self.call(Method::OpenResearchProgress(OpenResearchProgress{
        progress_session:self.caps.research_progress_session.clone(),project_id:id,expected_project_generation:generation}))}
}
impl Drop for Wire{fn drop(&mut self){self.input.take();let _=self.child.kill();let _=self.child.wait();}}
fn error(reply:Reply,code:i32){let Reply::Error(e)=reply else{panic!("expected typed error")};assert_eq!(e.code,code);}
#[test]
fn raw_wire_cross_epoch_wrong_scope_cursor_and_unauthorized_root_fail_closed()->Result<()>{
    let f=fixture()?;let p=f.project.snapshot()?;
    let mut denied=Wire::start(&f,None)?;
    assert!(!denied.caps.research_progress&&denied.caps.research_progress_session.is_empty()&&denied.caps.research_progress_max_page==0);
    error(denied.open(p.id.clone(),p.generation)?,-32003);
    let mut a=Wire::start(&f,Some(&f.base))?;let mut b=Wire::start(&f,Some(&f.base))?;
    assert_ne!(a.caps.research_progress_session,b.caps.research_progress_session);
    error(a.open("../private-library-path".into(),p.generation)?,-32602);
    error(a.open(Uuid::new_v4().to_string(),p.generation)?,-32031);
    error(a.open(p.id.clone(),p.generation+1)?,-32031);
    let Reply::ResearchProgressOpened(h)=a.open(p.id.clone(),p.generation)? else{panic!("open")};
    let scope=h.scope.unwrap();
    let query=|session:String,scope:ResearchProgressScope|ReadResearchProgressPage{
        progress_session:session,scope:Some(scope),selection:Some(tasks()),cursor:None,limit:1};
    let a_session=a.caps.research_progress_session.clone();let b_session=b.caps.research_progress_session.clone();
    error(b.call(Method::ReadResearchProgressPage(query(a_session.clone(),scope.clone())))?,-32031);
    error(b.call(Method::ReadResearchProgressPage(query(b_session.clone(),scope.clone())))?,-32031);
    let mut changed=scope.clone();changed.schedule_revision=Some(scope.schedule_revision.unwrap()+1);
    error(a.call(Method::ReadResearchProgressPage(query(a_session.clone(),changed)))?,-32031);
    let mut invalid=query(a_session.clone(),scope.clone());invalid.limit=33;
    error(a.call(Method::ReadResearchProgressPage(invalid))?,-32602);
    let Reply::ResearchProgressPage(page)=a.call(Method::ReadResearchProgressPage(query(a_session.clone(),scope.clone())))? else{panic!("read page")};
    let mut wrong=query(a_session.clone(),scope.clone());wrong.cursor=page.next;wrong.selection=Some(todos(None));
    error(a.call(Method::ReadResearchProgressPage(wrong))?,-32602);
    error(b.call(Method::ReleaseResearchProgress(ReleaseResearchProgress{progress_session:b_session,scope:Some(scope.clone())}))?,-32031);
    assert!(matches!(a.call(Method::ReleaseResearchProgress(ReleaseResearchProgress{progress_session:a_session.clone(),scope:Some(scope.clone())}))?,Reply::Completed(_)));
    error(a.call(Method::ReadResearchProgressPage(query(a_session,scope)))?,-32031);
    Ok(())
}

/// Actual daemon read of the verified scheduler journal. The fixture makes
/// real local owner/scheduler transitions, never manually inserts log rows
/// or fabricates an Agent communication receipt.
#[test]
fn actual_daemon_incremental_progress_events_exact_order_and_no_payload()->Result<()> {
    let mut f=fixture()?;
    let p=f.project.snapshot()?;
    let mut c=Client::connect_with_progress_archive(opts(&f,true),f.archive.clone())?;
    assert!(c.capabilities().research_progress_events);
    let base=c.open_research_progress(p.id.clone(),p.generation)?.scope.context("Actual baseline scope")?;
    let high=base.schedule_revision.context("Actual baseline journal head")?;
    let mut after=0;let mut baseline_rows=vec![];
    loop {
        let page=c.read_research_progress_events(base.clone(),after,2)?;
        assert_no_paths(&page,&f);
        assert_eq!(page.high_water_sequence,high);
        assert!(!page.history_gap);
        for row in &page.events {assert!(row.sequence>after&&row.sequence<=high);}
        baseline_rows.extend(page.events);
        match page.next_after_sequence{Some(next)=>{assert!(next>after);after=next},None=>break}
    }
    assert!(baseline_rows.windows(2).all(|rows|rows[0].sequence<rows[1].sequence));
    assert!(baseline_rows.iter().any(|row|row.kind==ResearchProgressEventKind::TaskRunning as i32&&row.attempt_id.as_deref()==Some(f.run.as_str())));
    assert!(c.read_research_progress_events(base.clone(),high,1)?.events.is_empty());

    // Real reviewed mutations using exact actual scheduler/TODO revisions on
    // the active synthetic run. Two distinct chronological increments.
    let dash=f.store.dashboard()?;
    let item_rev=dash.todos.iter().find(|t|t.id==f.todo).context("Actual TODO")?.revision;
    let task_rev=rev(&f.store,&f.task)?;
    f.store.set_todo_status(dash.schedule.revision,&f.task,task_rev,Some(f.run.clone()),&f.todo,item_rev,TodoStatus::Running,"PRIVATE_EVENT_REASON",&||true)?;
    let dash=f.store.dashboard()?;
    let item_rev=dash.todos.iter().find(|t|t.id==f.todo).unwrap().revision;
    let task_rev=rev(&f.store,&f.task)?;
    f.store.set_todo_status(dash.schedule.revision,&f.task,task_rev,Some(f.run.clone()),&f.todo,item_rev,TodoStatus::Done,"PRIVATE_EVENT_REASON",&||true)?;
    // Old snapshot cannot be silently rebound to the new journal.
    typed_error(c.read_research_progress_events(base.clone(),high,1),-32031);
    c.release_research_progress(base)?;

    let current=c.open_research_progress(p.id.clone(),p.generation)?.scope.context("Actual current scope")?;
    let first=c.read_research_progress_events(current.clone(),high,1)?;
    let second=c.read_research_progress_events(current.clone(),first.next_after_sequence.context("Actual continuation")?,1)?;
    assert_no_paths(&first,&f);assert_no_paths(&second,&f);
    assert!(!String::from_utf8_lossy(&first.encode_to_vec()).contains("PRIVATE_EVENT_REASON"));
    assert!(!String::from_utf8_lossy(&second.encode_to_vec()).contains("PRIVATE_EVENT_REASON"));
    assert_eq!(first.events.len(),1);assert_eq!(second.events.len(),1);
    let(a,b)=(&first.events[0],&second.events[0]);
    assert_eq!(a.sequence,high+1);assert_eq!(b.sequence,high+2);
    assert_eq!(a.todo_status,Some(ResearchTodoStatus::Running as i32));
    assert_eq!(b.todo_status,Some(ResearchTodoStatus::Done as i32));
    for row in [a,b]{
        assert_eq!(row.kind,ResearchProgressEventKind::TodoStatus as i32);
        assert_eq!(row.task_id,f.task);
        assert_eq!(row.todo_id.as_deref(),Some(f.todo.as_str()));
        assert_eq!(row.attempt_id.as_deref(),Some(f.run.as_str()));
        assert!(row.parent_task_id.is_none()&&row.parent_attempt_id.is_none());
    }
    assert!(second.next_after_sequence.is_none());
    assert_eq!(second.high_water_sequence,high+2);
    let duplicate=c.read_research_progress_events(current.clone(),high,2)?;
    assert_eq!(duplicate.events,vec![a.clone(),b.clone()]);
    let empty=c.read_research_progress_events(current.clone(),second.high_water_sequence,2)?;
    assert!(empty.events.is_empty()&&empty.next_after_sequence.is_none());
    c.release_research_progress(current)?;
    Ok(())
}

#[test]
fn actual_daemon_coordinator_read_does_not_invent_main_from_legacy_tasks()->Result<()>{
    use litshop_rpc::CoordinatorPageKind;
    let mut f=fixture()?;let snapshot=f.project.snapshot()?;
    let mut c=Client::connect_with_progress_archive(opts(&f,true),f.archive.clone())?;
    assert!(c.capabilities().research_coordinator_progress);
    let opened=c.open_research_progress(snapshot.id,snapshot.generation)?;
    assert_eq!(opened.total_tasks,2);
    let scope=opened.scope.unwrap();
    for kind in [CoordinatorPageKind::Checklist,CoordinatorPageKind::Delegations]{
        let page=c.read_coordinator_progress(scope.clone(),kind,0,1)?;
        assert_no_paths(&page,&f);assert!(page.main.is_none());assert_eq!(page.total,0);
        assert!(page.checklist.is_empty()&&page.delegations.is_empty()&&page.next_offset.is_none());
    }
    let dash=f.store.dashboard()?;
    f.store.set_todo_status(dash.schedule.revision,&f.task,rev(&f.store,&f.task)?,Some(f.run.clone()),&f.todo,
        dash.todos.iter().find(|i|i.id==f.todo).unwrap().revision,TodoStatus::Running,"Actual owner choice",&||true)?;
    typed_error(c.read_coordinator_progress(scope,CoordinatorPageKind::Checklist,0,1),-32031);
    Ok(())
}

/// Positive cross-process read of the real isolated fixture written by the
/// native Coordinator test only after its peer completes and worker reaps.
#[test]
#[ignore="requires explicit successfully completed LITSHOP_COORDINATOR_FIXTURE_ROOT"]
fn actual_native_coordinator_fixture_rpc76_positive_with_five_role_dependencies()->Result<()>{
    let root=PathBuf::from(std::env::var_os("LITSHOP_COORDINATOR_FIXTURE_ROOT").context("Missing explicit successful fixture root")?);
    assert!(root.is_absolute()&&root.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("litshop-coordinator-fixture-")));
    let marker:serde_json::Value=serde_json::from_slice(&std::fs::read(root.join(".litshop-preview.json"))?)?;
    assert_eq!(marker,serde_json::json!({"version":1,"purpose":"litshop-dev-preview"}));
    let receipt:serde_json::Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
    assert_eq!(receipt["syntheticTestOnly"],true);assert_eq!(receipt["actualLocalAcp"],true);assert_eq!(receipt["childrenDispatched"],false);
    let project_id=receipt["projectId"].as_str().context("Fixture project identity")?.to_owned();
    let generation=receipt["projectGeneration"].as_u64().context("Fixture project generation")?;
    let main_id=receipt["mainConversationId"].as_str().context("Fixture main identity")?;
    let mut opt=SpawnOptions::new(daemon(),root.join("library"),"actual-coordinator-fixture");
    opt.research_base=Some(root.join("studies"));let mut c=Client::connect(opt)?;
    assert!(c.capabilities().research_coordinator_progress);
    let h=c.open_research_progress(project_id.clone(),generation)?;assert_eq!(h.total_tasks,5);
    let scope=h.scope.context("Fixture held view")?;
    let own=c.read_coordinator_progress(scope.clone(),CoordinatorPageKind::Checklist,0,1)?;
    let main=own.main.as_ref().context("Actual main unavailable")?;
    assert_eq!(main.conversation_id,main_id);assert_eq!(main.recorded_phase,CoordinatorRecordedPhase::Closed as i32);
    assert_eq!(main.title.as_ref().unwrap().value,"实证协调");assert_eq!(main.summary.as_ref().unwrap().value,"实际规划与委派");
    assert_eq!(own.total,1);assert_eq!(own.checklist.len(),1);assert_eq!(own.checklist[0].status,ResearchTodoStatus::Done as i32);
    assert_eq!(main.own_checklist_progress.as_ref().unwrap().done,1);
    let mut cursor=0;let mut edges=BTreeMap::new();loop{
        let page=c.read_coordinator_progress(scope.clone(),CoordinatorPageKind::Delegations,cursor,2)?;
        assert_eq!(page.main.as_ref().unwrap().conversation_id,main_id);assert_eq!(page.total,5);
        for e in page.delegations{
            assert_eq!(e.source_conversation_id,main_id);assert_ne!(e.child_task_id,main_id);
            assert_eq!(e.source_role.as_ref().unwrap().role,ResearchRole::Coordinator as i32);
            assert!(edges.insert(e.child_task_id.clone(),e.target_role.unwrap()).is_none());
        }
        match page.next_offset{Some(next)=>cursor=next,None=>break}
    }
    let page=c.read_research_progress_page(scope.clone(),tasks(),None,8)?;
    let Some(Rows::Tasks(rows))=page.rows else{panic!("Missing fixture task rows")};
    assert_eq!(rows.rows.len(),5);assert_eq!(edges.len(),5);
    for t in &rows.rows{
        assert_eq!(t.status,ResearchTaskStatus::Pending as i32);assert!(t.actual_attempt_agent.is_none()&&t.active_run.is_none());
        let role=t.assigned_role.as_ref().context("Bound role missing")?;
        let exact=&edges[&t.id];assert_eq!(role.role,exact.role);assert_eq!(role.binding_id,exact.binding_id);
        assert_eq!(role.binding_revision,exact.binding_revision);
    }
    let task=|title:&str|rows.rows.iter().find(|t|t.title==title).unwrap();
    let ex=task("Extract evidence");let serial=task("Analyze evidence");let verify=task("Verify analysis");let review=task("Review analysis");let writer=task("Synthesize report");
    assert_eq!(ex.assigned_role.as_ref().unwrap().role,ResearchRole::Executor as i32);
    assert_eq!(serial.dependencies,vec![ex.id.clone()]);
    assert_eq!(verify.dependencies,vec![serial.id.clone()]);assert_eq!(review.dependencies,vec![serial.id.clone()]);
    assert_eq!(writer.dependencies,vec![verify.id.clone(),review.id.clone()]);
    assert_eq!(verify.assigned_role.as_ref().unwrap().role,ResearchRole::Verifier as i32);
    assert_eq!(review.assigned_role.as_ref().unwrap().role,ResearchRole::Reviewer as i32);
    assert_eq!(writer.assigned_role.as_ref().unwrap().role,ResearchRole::Writer as i32);
    c.release_research_progress(scope)?;
    Ok(())
}

#[test]
#[ignore="requires actual successfully completed LITSHOP_COORDINATOR_FIXTURE_ROOT, read-only"]
fn actual_coordinator_journal_rpc75_opt_in_structural_events_exact_and_legacy_safe()->Result<()>{
    let root=PathBuf::from(std::env::var_os("LITSHOP_COORDINATOR_FIXTURE_ROOT").context("Missing exact successful fixture root")?);
    assert!(root.is_absolute()&&root.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("litshop-coordinator-fixture-")));
    let receipt:serde_json::Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
    assert_eq!(receipt["actualLocalAcp"],true);assert_eq!(receipt["syntheticTestOnly"],true);
    let main=receipt["mainConversationId"].as_str().unwrap();
    let project=receipt["projectId"].as_str().unwrap();
    let generation=receipt["projectGeneration"].as_u64().unwrap();
    let mut options=SpawnOptions::new(daemon(),root.join("library"),"actual-coordinator-events");
    options.research_base=Some(root.join("studies"));
    let mut c=Client::connect(options)?;
    assert!(c.capabilities().research_progress_coordinator_events);
    let h=c.open_research_progress(project.into(),generation)?;let scope=h.scope.unwrap();
    let mut after=0;let mut events=Vec::new();
    loop{
        let page=c.read_research_progress_events_selected(scope.clone(),after,2,true)?;
        assert!(page.include_coordinator_events&&!page.history_gap);
        let raw=String::from_utf8_lossy(&page.encode_to_vec()).into_owned();
        for forbidden in ["实证协调","实际规划与委派","确认方案","Validate method",root.to_str().unwrap(),"call_sha256","session_epoch"]{assert!(!raw.contains(forbidden));}
        events.extend(page.events);
        match page.next_after_sequence{Some(next)=>{assert!(next>after);after=next},None=>break}
    }
    use ResearchProgressEventKind as K;
    let kinds=events.iter().map(|e|K::try_from(e.kind).unwrap()).collect::<Vec<_>>();
    assert_eq!(kinds,[K::CoordinatorReserved,K::CoordinatorActivated,K::CoordinatorTitle,K::CoordinatorSummary,
        K::CoordinatorTodoAdded,K::CoordinatorTodoStatus,K::CoordinatorDelegated,K::CoordinatorDelegated,K::CoordinatorDelegated,
        K::CoordinatorDelegated,K::CoordinatorDelegated,K::CoordinatorClosed]);
    assert!(events.windows(2).all(|w|w[0].sequence<w[1].sequence));
    assert!(events.iter().all(|e|e.task_id.is_empty()&&e.coordinator_conversation_id.as_deref()==Some(main)&&e.attempt_id.is_none()&&e.parent_task_id.is_none()));
    let delegated=events.iter().filter_map(|e|e.child_task_id.clone()).collect::<std::collections::BTreeSet<_>>();
    let expected=receipt["children"].as_array().unwrap().iter().map(|e|e["id"].as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(delegated,expected);assert_eq!(delegated.len(),5);
    assert_eq!(events[5].coordinator_owner,Some(false));assert_eq!(events[5].todo_status,Some(ResearchTodoStatus::Done as i32));
    // Older client without opt-in receives no unknown kinds; actual global
    // journal head unchanged, even though this fixture only has main events.
    let legacy=c.read_research_progress_events_selected(scope.clone(),0,32,false)?;
    assert!(!legacy.include_coordinator_events&&legacy.events.is_empty());
    assert_eq!(legacy.high_water_sequence,scope.schedule_revision.unwrap());
    let repeated=c.read_research_progress_events_selected(scope.clone(),0,32,true)?;assert_eq!(repeated.events,events);
    c.release_research_progress(scope)?;Ok(())
}

#[test]
fn actual_rpc79_completion_requires_exact_lifecycle_not_finish_output()->Result<()>{
    use litshop_research::lifecycle_tools::{LifecycleBinding,LifecycleLease};
    use std::collections::BTreeSet;
    let mut f=fixture()?;let p=f.project.snapshot()?;
    let binding=LifecycleBinding{project:Some(p.id.clone()),task:Some(f.task.clone()),conversation:f.run.clone(),attempt:f.run.clone()};
    let lease=LifecycleLease::new(binding,&BTreeSet::from(["complete".to_owned()]),|_,_|Ok(None))?;
    let report="Actual retained blocked report **with Markdown**";
    let result=lease.call("complete",&serde_json::json!({"outcome":"blocked","report":report,"checklist":[{"item":f.todo,"done":false}],"dependencies":[]}),&||true)?;
    assert_eq!(result["report_recorded"],true);
    f.store.record_lifecycle(&f.task,&f.run,&lease.snapshot()?)?;
    f.store.finish(&f.task,&f.run,TaskStatus::Failed,"PRIVATE_TERMINAL_OUTPUT_NOT_COMPLETE")?;
    let expected=f.store.history(0,128)?.into_iter().find(|event|event.kind=="lifecycle"&&event.payload["run"]==f.run).context("actual completion journal event")?;
    let mut c=Client::connect_with_progress_archive(opts(&f,true),f.archive.clone())?;
    let scope=c.open_research_progress(p.id,p.generation)?.scope.unwrap();
    let page=c.read_research_progress_page(scope.clone(),attempts(f.task.clone()),None,8)?;
    let Some(Rows::Attempts(rows))=page.rows else{panic!("actual attempts missing")};
    assert_eq!(rows.rows.len(),2);
    let old=rows.rows.iter().find(|a|a.attempt_id!=f.run).unwrap();
    let prior=c.read_task_history(scope.clone(),f.task.clone(),old.attempt_id.clone(),old.claim_revision,None,8)?;
    // Ordinary Finish with output, even an actual durable terminal event,
    // never turns into a complete tool receipt.
    assert!(prior.completion.is_none());
    let current=rows.rows.iter().find(|a|a.attempt_id==f.run).unwrap();
    let history=c.read_task_history(scope.clone(),f.task.clone(),f.run.clone(),current.claim_revision,None,8)?;
    assert_eq!(history.availability,ResearchArchiveAvailability::Missing as i32);assert!(history.chunks.is_empty());
    let receipt=history.completion.context("exact committed lifecycle receipt missing")?;
    assert_eq!(receipt.tool_name,"complete");assert_eq!(receipt.task_id,f.task);assert_eq!(receipt.attempt_id,f.run);
    assert_eq!(receipt.claim_revision,current.claim_revision);assert_eq!(receipt.journal_sequence,expected.seq);assert_eq!(receipt.committed_ms,expected.time);
    assert_eq!(receipt.outcome,TaskCompletionOutcome::Blocked as i32);assert_eq!(receipt.report,report);
    assert_eq!(receipt.checklist.len(),1);assert_eq!(receipt.checklist[0].item,f.todo);assert!(!receipt.checklist[0].done);
    assert!(receipt.duplicate_assistant_epoch.is_none()&&receipt.duplicate_assistant_turn.is_none()&&receipt.actual_timing.is_none());
    assert!(!format!("{receipt:?}").contains("PRIVATE_TERMINAL_OUTPUT_NOT_COMPLETE"));
    typed_error(c.read_task_history(scope.clone(),f.child.clone(),f.run.clone(),current.claim_revision,None,8),-32031);
    c.release_research_progress(scope)?;Ok(())
}

#[test]
fn actual_rpc79_ambiguous_retained_completions_do_not_pick_one()->Result<()>{
    use litshop_research::lifecycle_tools::{LifecycleBinding,LifecycleLease};
    use std::collections::BTreeSet;
    let mut f=fixture()?;let p=f.project.snapshot()?;
    let binding=LifecycleBinding{project:Some(p.id.clone()),task:Some(f.task.clone()),conversation:f.run.clone(),attempt:f.run.clone()};
    let lease=LifecycleLease::new(binding,&BTreeSet::from(["complete".to_owned()]),|_,_|Ok(None))?;
    lease.call("complete",&serde_json::json!({"outcome":"blocked","report":"First actual receipt","checklist":[],"dependencies":[]}),&||true)?;
    let mut snapshot=lease.snapshot()?;
    // Adversarial synthetic journal input. The real lifecycle handler will
    // not issue a second completion. The reader must fail closed even when
    // a structurally valid historical prefix contains duplicates.
    snapshot.events.push(snapshot.events[0].clone());
    f.store.record_lifecycle(&f.task,&f.run,&snapshot)?;
    f.store.finish(&f.task,&f.run,TaskStatus::Failed,"PRIVATE_TERMINAL_OUTPUT")?;
    let mut c=Client::connect_with_progress_archive(opts(&f,true),f.archive.clone())?;
    let scope=c.open_research_progress(p.id,p.generation)?.scope.unwrap();
    let page=c.read_research_progress_page(scope.clone(),attempts(f.task.clone()),None,8)?;
    let Some(Rows::Attempts(rows))=page.rows else{panic!("actual attempts missing")};
    let current=rows.rows.iter().find(|a|a.attempt_id==f.run).unwrap();
    let history=c.read_task_history(scope.clone(),f.task.clone(),f.run.clone(),current.claim_revision,None,8)?;
    assert!(history.completion.is_none());
    c.release_research_progress(scope)?;Ok(())
}

#[test]
#[ignore="actual successful isolated child fixture, read-only"]
fn actual_child_task_history_rpc79_exact_attempt_visible_turn_and_cursor()->Result<()>{
    let root=PathBuf::from(std::env::var_os("LITSHOP_TASK_RUNTIME_FIXTURE_ROOT").context("Missing exact controlled child fixture")?);
    assert!(root.is_absolute()&&root.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("litshop-task-runtime-fixture-")));
    let receipt:serde_json::Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
    assert_eq!(receipt["actualChildProcessesReaped"],true);assert_eq!(receipt["syntheticTestOnly"],true);
    let mut opt=SpawnOptions::new(daemon(),root.join("library"),"actual-task-history");
    opt.research_base=Some(root.join("studies"));
    let mut c=Client::connect_with_progress_archive(opt,root.join("config/litshop"))?;
    assert!(c.capabilities().research_task_history);
    let h=c.open_research_progress(receipt["projectId"].as_str().unwrap().into(),receipt["projectGeneration"].as_u64().unwrap())?;
    let scope=h.scope.unwrap();let children=receipt["children"].as_array().unwrap();assert_eq!(children.len(),5);
    let mut epochs=std::collections::BTreeSet::new();
    for child in children{
        let task=child["id"].as_str().unwrap().to_owned();let run=child["run"].as_str().unwrap().to_owned();
        let page=c.read_research_progress_page(scope.clone(),attempts(task.clone()),None,8)?;
        let Some(Rows::Attempts(rows))=page.rows else{panic!("Missing actual attempt row")};
        assert_eq!(rows.rows.len(),1);let a=&rows.rows[0];assert_eq!(a.attempt_id,run);
        let first=c.read_task_history(scope.clone(),task.clone(),run.clone(),a.claim_revision,None,1)?;
        assert_eq!(first.availability,ResearchArchiveAvailability::Available as i32,"child history not available: {task}");
        assert_eq!(first.total_turns,1);let epoch=first.session_epoch.as_ref().unwrap();assert!(epochs.insert(epoch.clone()));
        assert_eq!(first.chunks.len(),1);let input=&first.chunks[0];assert_eq!(input.origin,CoordinatorHistoryOrigin::Human as i32);
        assert_eq!(input.text,"Validate method");assert!(!input.text.contains("Reviewed task lifecycle"));assert!(input.telemetry.is_none());
        let actual_completion=first.completion.as_ref().context("Actual native lifecycle completion missing")?;
        assert_eq!(actual_completion.tool_name,"complete");assert_eq!(actual_completion.task_id,task);assert_eq!(actual_completion.attempt_id,run);
        assert_eq!(actual_completion.claim_revision,a.claim_revision);assert!(actual_completion.journal_sequence>a.claim_revision&&actual_completion.committed_ms>0);
        assert_eq!(actual_completion.outcome,TaskCompletionOutcome::Completed as i32);
        assert_eq!(actual_completion.duplicate_assistant_epoch.as_ref(),Some(epoch));
        assert_eq!(actual_completion.duplicate_assistant_turn,Some(input.turn));
        // Fresh rich fixture proves actual native timing on every child.
        // The original legacy fixture must remain readable without timing.
        if let Some(rich)=receipt.get("richWriter"){
            let actual=actual_completion.actual_timing.as_ref().context("Actual unique native completion timing missing")?;
            assert_eq!(&actual.session_epoch,epoch);assert_eq!(actual.turn,input.turn);
            assert_eq!(actual.outcome,"returned");assert!(actual.started_ms>0&&actual.ended_ms.is_some_and(|end|end>=actual.started_ms)&&actual.elapsed_ms.is_some());
            assert!(actual.started_ms>=input.started_ms&&actual.ended_ms<=input.ended_ms);
            if rich["taskId"]==task{
                use sha2::{Digest,Sha256};
                assert_eq!(rich["run"],run);assert_eq!(rich["actualCompletionAndTranscriptVerified"],true);
                assert_eq!(actual_completion.report.len(),rich["utf8Bytes"].as_u64().unwrap() as usize);
                assert_eq!(format!("{:x}",Sha256::digest(actual_completion.report.as_bytes())),rich["reportSha256"].as_str().unwrap());
                let timing=&rich["completionTiming"];
                assert_eq!(actual.call_sha256,timing["observationSha256"].as_str().unwrap());
                assert_eq!(actual.started_ms,timing["startedMs"].as_u64().unwrap());
                assert_eq!(actual.ended_ms,timing["endedMs"].as_u64());assert_eq!(actual.elapsed_ms,timing["elapsedMs"].as_u64());
            }else{assert!(actual_completion.report.starts_with("SYNTHETIC-RESULT-"));}
        }else{
            assert!(actual_completion.report.starts_with("SYNTHETIC-RESULT-"));
        }
        let cursor=first.next.clone().context("Actual assistant continuation missing")?;
        let alien=children.iter().find(|v|v["id"]!=child["id"]).unwrap()["id"].as_str().unwrap().to_owned();
        typed_error(c.read_task_history(scope.clone(),alien,run.clone(),a.claim_revision,Some(cursor.clone()),1),-32602);
        let second=c.read_task_history(scope.clone(),task.clone(),run.clone(),a.claim_revision,Some(cursor.clone()),1)?;
        assert_eq!(second.session_epoch.as_ref(),Some(epoch));assert!(second.next.is_none());
        let output=&second.chunks[0];assert_eq!(output.origin,CoordinatorHistoryOrigin::Assistant as i32);
        assert_eq!(actual_completion.report,output.text);
        assert!(second.completion.is_none(),"Completion must not repeat on a continuation page");
        assert_eq!(output.outcome,Some(ResearchTurnOutcome::Completed as i32));
        assert_eq!(output.telemetry.as_ref().unwrap().receipt_id,child["telemetryId"].as_str().unwrap());
        typed_error(c.read_task_history(scope.clone(),task.clone(),run.clone(),a.claim_revision,Some(cursor),1),-32602);
        let wrong=Uuid::new_v4().to_string();
        typed_error(c.read_task_history(scope.clone(),task,wrong,a.claim_revision,None,2),-32031);
    }
    assert_eq!(epochs.len(),5);c.release_research_progress(scope)?;Ok(())
}

#[test]
#[ignore="actual successful isolated child fixture; only disposable private archive copies mutated"]
fn actual_child_task_history_rpc79_missing_pair_never_complete()->Result<()>{
    use litshop_plugins::{turn_telemetry::TurnTelemetryStore,turn_transcript::TurnTranscriptStore};
    let root=PathBuf::from(std::env::var_os("LITSHOP_TASK_RUNTIME_FIXTURE_ROOT").context("Missing exact controlled child fixture")?);
    assert!(root.is_absolute()&&root.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("litshop-task-runtime-fixture-")));
    let receipt:serde_json::Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
    assert_eq!(receipt["actualChildProcessesReaped"],true);assert_eq!(receipt["syntheticTestOnly"],true);
    let child=&receipt["children"].as_array().context("Missing actual child rows")?[0];
    let task=child["id"].as_str().unwrap().to_owned();let run=child["run"].as_str().unwrap().to_owned();
    let id=child["telemetryId"].as_str().context("Missing actual telemetry ID")?;
    let archive=root.join("config/litshop");
    let telemetry_path=archive.join("turn-telemetry-v1").join(format!("{id}.json"));
    let envelope:serde_json::Value=serde_json::from_slice(&std::fs::read(&telemetry_path)?)?;
    let epoch=envelope["record"]["session_epoch"].as_str().context("Missing actual telemetry epoch")?;
    let turn=envelope["record"]["turn"].as_u64().context("Missing actual telemetry turn")?;
    let original=TurnTelemetryStore::open_existing(&archive)?.context("Missing actual telemetry archive")?.read_exact(id,epoch,turn)?;
    assert_eq!(original.local_session_id,run);
    let original_start=archive.join("turn-transcripts-v1").join(epoch).join(format!("{turn}.start.json"));
    let original_end=archive.join("turn-transcripts-v1").join(epoch).join(format!("{turn}.end.json"));
    let original_bytes=[std::fs::read(&telemetry_path)?,std::fs::read(&original_start)?,std::fs::read(&original_end)?];
    // The original project and archives are read only. Copy only one exact
    // previously verified attempt into a new private temporary archive.
    let copy=tempfile::tempdir()?;let copy_base=copy.path();
    let t=TurnTelemetryStore::open(copy_base)?;let _=TurnTranscriptStore::open(copy_base)?;
    let dir=copy_base.join("turn-transcripts-v1").join(epoch);
    let mut builder=std::fs::DirBuilder::new();
    #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
    builder.create(&dir)?;
    let start=dir.join(format!("{turn}.start.json"));let end=dir.join(format!("{turn}.end.json"));
    std::fs::copy(&telemetry_path,copy_base.join("turn-telemetry-v1").join(format!("{id}.json")))?;
    std::fs::copy(&original_start,&start)?;std::fs::copy(&original_end,&end)?;
    let read=||->Result<_>{
        let mut opt=SpawnOptions::new(daemon(),root.join("library"),"actual-task-history-copy");
        opt.research_base=Some(root.join("studies"));
        let mut c=Client::connect_with_progress_archive(opt,copy_base.to_owned())?;
        let h=c.open_research_progress(receipt["projectId"].as_str().unwrap().into(),receipt["projectGeneration"].as_u64().unwrap())?;
        let scope=h.scope.unwrap();
        let page=c.read_research_progress_page(scope.clone(),attempts(task.clone()),None,8)?;
        let Some(Rows::Attempts(rows))=page.rows else{panic!("Missing actual attempt row")};
        assert_eq!(rows.rows.len(),1);let a=&rows.rows[0];assert_eq!(a.attempt_id,run);
        let result=c.read_task_history(scope.clone(),task.clone(),run.clone(),a.claim_revision,None,8)?;
        c.release_research_progress(scope)?;Ok(result)
    };
    let intact=read()?;assert_eq!(intact.availability,ResearchArchiveAvailability::Available as i32);
    assert_eq!(intact.total_turns,1);assert_eq!(intact.chunks.len(),2);assert!(intact.next.is_none());
    let assert_unavailable=|page:TaskHistoryPage|{
        assert_eq!(page.availability,ResearchArchiveAvailability::Unavailable as i32);
        assert_eq!(page.total_turns,0);assert!(page.chunks.is_empty()&&page.next.is_none()&&page.session_epoch.is_none());
        if let Some(c)=page.completion{assert!(c.duplicate_assistant_epoch.is_none()&&c.duplicate_assistant_turn.is_none()&&c.actual_timing.is_none());}
    };
    // Adversarial-only extra immutable record models loss of one whole pair
    // in a multi-turn archive. This is NOT a provider call or user fixture.
    // The surviving original turn alone must not be reported as Available.
    let mut extra=original.clone();extra.id=Uuid::new_v4().to_string();extra.turn=turn.checked_add(1).context("test turn overflow")?;
    t.append(&extra)?;
    assert_unavailable(read()?);
    std::fs::remove_file(copy_base.join("turn-telemetry-v1").join(format!("{}.json",extra.id)))?;
    // Remove the actual copied terminal alone, then the actual entire pair,
    // retaining real telemetry. Neither an orphan nor a cleanly missing pair
    // may be misrepresented as a missing/no-history or successful archive.
    std::fs::remove_file(&end)?;assert_unavailable(read()?);
    std::fs::remove_file(&start)?;assert_unavailable(read()?);
    assert_eq!([std::fs::read(&telemetry_path)?,std::fs::read(&original_start)?,std::fs::read(&original_end)?],original_bytes);
    Ok(())
}

#[test]
fn actual_daemon_handoff_dual_history_lazy_detail_and_scoped_receipt()->Result<()>{
    use litshop_research::study_scheduler::{HandoffArtifact,HandoffEndpoint,HandoffKind,HandoffSubmission,HandoffResolution};
    let mut f=fixture()?;let p=f.project.snapshot()?;
    let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
    let submit=|f:&Fixture,summary:&str|->Result<HandoffSubmission>{Ok(HandoffSubmission{idempotency_key:Uuid::new_v4().to_string(),
        source:HandoffEndpoint::Task{task_id:f.task.clone(),revision:rev(&f.store,&f.task)?,attempt_id:Some(f.run.clone())},
        target:HandoffEndpoint::Task{task_id:f.child.clone(),revision:rev(&f.store,&f.child)?,attempt_id:None},
        kind:HandoffKind::Evidence,summary:summary.into(),references:vec![],
        artifacts:vec![HandoffArtifact{relative_path:"results/verified.md".into(),sha256:"a".repeat(64)}],remaining_todo_ids:vec![f.todo.clone()],verification:None})};
    let a=submit(&f,"Retained research evidence")?;
    let first=f.store.enqueue_handoff(&f.project,&p,a,&guard,&||true)?;
    let b=submit(&f,"Second result")?;
    let second=f.store.enqueue_handoff(&f.project,&p,b,&guard,&||true)?;
    let offer=f.store.offer_handoff(&f.project,&p,&first.id,first.sequence,&guard,&||true)?;
    f.store.resolve_handoff(&f.project,&p,&offer,HandoffResolution::AcknowledgedByHost,&||true)?;
    let head=f.store.snapshot()?.revision;
    let mut c=Client::connect(opts(&f,true))?;assert!(c.capabilities().research_handoff_history);
    let scope=c.open_research_progress(p.id.clone(),p.generation)?.scope.unwrap();
    let outgoing=c.read_handoff_history(scope.clone(),f.task.clone(),0,1,None)?;
    assert_no_paths(&outgoing,&f);assert_eq!(outgoing.rows.len(),1);assert_eq!(outgoing.rows[0].event_id,first.id);
    assert_eq!(outgoing.rows[0].direction,ResearchHandoffDirection::Outgoing as i32);assert!(outgoing.rows[0].detail.is_none());
    assert_eq!(outgoing.rows[0].state,ResearchHandoffState::HostAcknowledged as i32);assert!(outgoing.rows[0].admitted_turn.is_none());
    let next=outgoing.next_after_sequence.unwrap();
    let page=c.read_handoff_history(scope.clone(),f.task.clone(),next,1,None)?;
    assert_eq!(page.rows[0].event_id,second.id);assert!(page.next_after_sequence.is_none());
    let incoming=c.read_handoff_history(scope.clone(),f.child.clone(),0,1,None)?;
    let mut equivalent=incoming.rows[0].clone();equivalent.direction=ResearchHandoffDirection::Outgoing as i32;
    assert_eq!(equivalent,outgoing.rows[0]);
    let detail=c.read_handoff_history(scope.clone(),f.child.clone(),0,1,Some(first.id.clone()))?;
    let payload=detail.rows[0].detail.as_ref().unwrap();
    assert_eq!(payload.artifacts[0].relative_path,"results/verified.md");assert_eq!(payload.remaining_todo_ids,vec![f.todo.clone()]);
    assert_eq!(detail.rows[0].event_id,outgoing.rows[0].event_id);assert_no_paths(&detail,&f);
    typed_error(c.read_handoff_history(scope.clone(),f.child.clone(),0,1,Some(Uuid::new_v4().to_string())),-32031);
    typed_error(c.read_handoff_history(scope.clone(),Uuid::new_v4().to_string(),0,1,None),-32031);
    assert_eq!(f.store.snapshot()?.revision,head);
    f.store.finish(&f.task,&f.run,TaskStatus::Failed,"PRIVATE_TERMINAL_OUTPUT")?;
    typed_error(c.read_handoff_history(scope.clone(),f.child.clone(),0,1,None),-32031);
    c.release_research_progress(scope)?;
    c.stop();
    let mut denied=Wire::start(&f,None)?;assert!(!denied.caps.research_handoff_history);
    error(denied.call(Method::ReadHandoffHistory(ReadHandoffHistory{
        progress_session:String::new(),scope:None,participant_id:f.child.clone(),after_sequence:0,limit:1,event_id:None}))?,-32003);
    Ok(())
}

#[test]
fn actual_library_verification_and_held_research_evidence_pages()->Result<()>{
    use litshop_core::{Library,Metadata,literature_validation::ValidationState};
    use litshop_research::study_project::LiteratureSnapshot;
    use std::time::{Duration,Instant};
    let temp=tempfile::tempdir()?;let library=temp.path().join("library");let studies=temp.path().join("studies");let mut lib=Library::open(&library)?;
    let path=temp.path().join("actual-original.html");std::fs::write(&path,br#"<html><head><meta name="citation_title" content="Fixture Paper"><meta name="citation_author" content="A Author"><meta name="citation_doi" content="10.1234/fixture"><meta name="citation_publication_date" content="2024"></head><body>PRIVATE_ORIGINAL_QUOTATION</body></html>"#)?;
    let mut stage=lib.begin_import_unit("Fixture Paper")?;stage.add_attachment(&path)?;
    let meta=Metadata{doi:Some("10.1234/fixture".into()),creators:vec!["A Author".into()],date:Some("2024".into()),publication:Some("Fixture Journal".into()),..Default::default()};
    let first=lib.publish_import_unit(stage,meta.clone())?;let original=lib.load(&first)?;
    let deadline=Instant::now()+Duration::from_secs(15);loop{
        if lib.validation_status(&first)?.is_some_and(|s|s.state==ValidationState::Unverifiable&&s.report.is_some()){break}
        anyhow::ensure!(Instant::now()<deadline,"Actual local validation worker did not finish");std::thread::sleep(Duration::from_millis(20));
    }
    let project=StudyProject::create(&studies,&library,"Actual evidence read fixture","")?;
    let mut p=project.snapshot()?;p=project.link(p.generation,LiteratureSnapshot::from_manifest(&original)?)?;
    for i in 1..17{let id=lib.create(&format!("Reference {i}"))?;p=project.link(p.generation,LiteratureSnapshot::from_manifest(&lib.load(&id)?)?)?;}
    let mut options=SpawnOptions::new(daemon(),library.clone(),"evidence fixture");options.research_base=Some(studies);
    let mut client=Client::connect(options)?;assert!(client.capabilities().research_evidence);
    let item=client.get(GetItem{id:first.clone()})?;let v=item.verification.context("Persisted HTML verification unavailable")?;
    assert_eq!(v.unit_revision,original.revision);assert_eq!(v.bibliography,BibliographicEvidenceState::InsufficientEvidence as i32);assert_eq!(v.original,OriginalEvidenceState::LimitedHtmlIntegrity as i32);assert_eq!(v.official_receipts,0);assert_eq!(v.html_originals,1);assert!(v.updated_ms.is_some());
    let scope=client.open_research_progress(p.id.clone(),p.generation)?.scope.unwrap();
    let page=client.read_research_evidence(scope.clone(),ResearchEvidenceSelection::References,0,16)?;
    assert_eq!(page.total,17);assert_eq!(page.next_offset,Some(16));let second=client.read_research_evidence(scope.clone(),ResearchEvidenceSelection::References,16,16)?;assert_eq!(second.total,17);assert!(second.next_offset.is_none());
    let a=match page.rows{Some(research_evidence_page::Rows::References(v))=>v.rows,_=>panic!("reference page")};let b=match second.rows{Some(research_evidence_page::Rows::References(v))=>v.rows,_=>panic!("second reference page")};
    let ids=a.iter().chain(&b).map(|r|&r.reference_id).collect::<std::collections::BTreeSet<_>>();assert_eq!(ids.len(),17);
    assert!(a.iter().chain(&b).all(|r|r.association==ReferenceEvidenceAssociation::AttachedExact as i32&&r.claim_count==0));
    let claims=client.read_research_evidence(scope.clone(),ResearchEvidenceSelection::Claims,0,16)?;assert_eq!(claims.total,0);
    let mut foreign=scope.clone();foreign.project_generation+=1;assert!(client.read_research_evidence(foreign,ResearchEvidenceSelection::Claims,0,16).is_err());
    assert!(client.read_research_evidence(scope.clone(),ResearchEvidenceSelection::References,18,16).is_err());
    // Actual association generation changes invalidate the old view.
    let id=lib.create("New associated evidence")?;let _p=project.link(p.generation,LiteratureSnapshot::from_manifest(&lib.load(&id)?)?)?;
    assert!(client.read_research_evidence(scope,ResearchEvidenceSelection::References,0,16).is_err());
    // A newer unverified library revision cannot inherit the old HTML status.
    lib.request_validation_pause(true)?.recv_timeout(Duration::from_secs(10))??;
    lib.set_metadata(&first,Metadata{doi:Some("10.1234/changed".into()),..meta})?;
    let next=client.get(GetItem{id:first})?;
    assert!(next.summary.as_ref().unwrap().revision>original.revision);
    assert!(next.verification.as_ref().is_none_or(|v|v.unit_revision==next.summary.as_ref().unwrap().revision&&v.original==OriginalEvidenceState::NotEstablished as i32));
    assert!(!String::from_utf8_lossy(&next.encode_to_vec()).contains("PRIVATE_ORIGINAL_QUOTATION"));
    Ok(())
}
