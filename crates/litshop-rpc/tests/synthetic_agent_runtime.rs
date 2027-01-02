//! Actual daemon and its compiled-in ACP peer, no commercial model or
//! external network. Tests use exclusively new isolated fixture directories.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_rpc::{application_request::Method,application_response::Result as Reply,frame::Direction,*};
use litshop_plugins::{turn_transcript::TurnTranscriptStore,turn_telemetry::TurnOutcome};
use litshop_research::study_scheduler::{StudyStore,CoordinatorPhase};
use std::{path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio},time::{Duration,Instant}};

struct Peer{child:Child,input:Option<ChildStdin>,output:ChildStdout,id:u64,session:String}
impl Drop for Peer{
    fn drop(&mut self){
        self.input.take();let until=Instant::now()+Duration::from_secs(10);
        loop{if self.child.try_wait().ok().flatten().is_some(){return}
            if Instant::now()>=until{let _=self.child.kill();let _=self.child.wait();return}
            std::thread::sleep(Duration::from_millis(20));}
    }
}
impl Peer{
    fn spawn(args:&[&std::ffi::OsStr],claim:bool,expected:bool)->Result<Self>{
        let mut child=Command::new(env!("CARGO_BIN_EXE_litshopd")).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input=child.stdin.take();let output=child.stdout.take().context("daemon output")?;
        let mut p=Self{child,input,output,id:0,session:String::new()};
        let init=Method::Initialize(Initialize{protocol_version:1,client_name:"synthetic ACP fixture host".into(),host:Some(HostCapabilities{synthetic_agent_owner:claim,..Default::default()})});
        let Reply::Capabilities(c)=p.call(init)? else{panic!("initialize failed")};
        assert_eq!(c.synthetic_agent_runtime,expected);assert_eq!(c.synthetic_agent_session.is_empty(),!expected);
        assert!(!c.agent_runtime_bridge&&!c.workspace_bridge&&!c.mutation&&!c.agent_settings_owner&&!c.inbound_mcp_owner);
        if args.first()==Some(&std::ffi::OsStr::new("--synthetic-agent-owner")){
            assert!(!c.research_read&&!c.research_progress&&!c.research_progress_events&&!c.research_coordinator_progress
                &&!c.research_progress_coordinator_events&&!c.research_coordinator_history&&!c.research_task_history
                &&!c.research_handoff_history&&!c.research_board_signals&&!c.research_evidence);
            assert!(c.research_progress_session.is_empty());
            assert_eq!((c.research_progress_max_views,c.research_progress_max_page,c.research_progress_idle_ms),(0,0,0));
        }
        p.session=c.synthetic_agent_session;Ok(p)
    }
    fn call(&mut self,method:Method)->Result<Reply>{
        self.id+=1;
        write_frame(self.input.as_mut().context("owner closed")?,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:self.id,method:Some(method)}))})?;
        let answer=read_frame(&mut self.output)?.context("daemon answer")?;
        let Some(Direction::ApplicationResponse(r))=answer.direction else{panic!("synthetic acceptance cannot originate a privileged Host request")};
        assert_eq!(r.request_id,self.id);Ok(r.result.context("result")?)
    }
    fn status_request(&self)->Method{Method::SyntheticAgentStatus(SyntheticAgentStatusRequest{owner_session:self.session.clone()})}
    fn status(&mut self)->Result<SyntheticAgentStatus>{
        let Reply::SyntheticAgentStatus(s)=self.call(self.status_request())? else{panic!("synthetic status unavailable")};
        assert_eq!(s.owner_session,self.session);Ok(s)
    }
    fn await_status(&mut self,f:impl Fn(&SyntheticAgentStatus)->bool)->Result<SyntheticAgentStatus>{
        let deadline=Instant::now()+Duration::from_secs(20);
        loop{let s=self.status()?;if f(&s){return Ok(s)}
            assert!(Instant::now()<deadline,"Synthetic ACP state not reached: phase {} archive_failed={}",s.phase,s.archive_failed);
            assert_ne!(s.phase,SyntheticAgentPhase::Failed as i32,"Actual peer failed");
            std::thread::sleep(Duration::from_millis(25));}
    }
    fn close(&mut self)->Result<()>{
        self.input.take();let deadline=Instant::now()+Duration::from_secs(10);
        loop{if let Some(s)=self.child.try_wait()?{assert!(s.success());return Ok(())}
            assert!(Instant::now()<deadline,"synthetic daemon failed to reap");std::thread::sleep(Duration::from_millis(20));}
    }
}
fn create_root(parent:&Path)->PathBuf{parent.join(format!("litshop-agent-session-fixture-{}",uuid::Uuid::new_v4()))}
fn fixture_args(root:&Path)->[&std::ffi::OsStr;4]{[std::ffi::OsStr::new("--synthetic-agent-owner"),std::ffi::OsStr::new("allow"),std::ffi::OsStr::new("--synthetic-agent-rpc-root"),root.as_os_str()]}
fn op(s:&SyntheticAgentStatus,operation:SyntheticAgentOperation,text:Option<&str>)->SyntheticAgentControlRequest{
    SyntheticAgentControlRequest{owner_session:s.owner_session.clone(),view_id:s.view_id.clone(),project_id:s.project_id.clone(),project_generation:s.project_generation,
        conversation_id:s.conversation_id.clone(),session_epoch:s.session_epoch.clone(),runtime_revision:s.runtime_revision,active_turn:s.active_turn,operation:operation as i32,text:text.map(str::to_owned)}
}
fn ctrl(p:&mut Peer,s:&SyntheticAgentStatus,operation:SyntheticAgentOperation,text:Option<&str>)->Result<SyntheticAgentControlResult>{
    let reply=p.call(Method::SyntheticAgentControl(op(s,operation,text)))?;
    let Reply::SyntheticAgentControlResult(r)=reply else{panic!("actual synthetic control rejected: {reply:?}")};assert!(r.accepted);Ok(r)
}
fn error(reply:Reply,code:i32){assert!(matches!(reply,Reply::Error(e) if e.code==code));}
fn phase(s:&SyntheticAgentStatus,p:SyntheticAgentPhase)->bool{s.phase==p as i32}

#[test]
fn ordinary_and_unclaimed_mode_cannot_open_synthetic_actor()->Result<()>{
    let td=tempfile::tempdir()?;let library=td.path().join("ordinary-library");drop(litshop_core::Library::open(&library)?);
    let mut ordinary=Peer::spawn(&[std::ffi::OsStr::new("--library"),library.as_os_str()],true,false)?;
    error(ordinary.call(ordinary.status_request())?,-32100);
    error(ordinary.call(Method::SyntheticAgentControl(SyntheticAgentControlRequest::default()))?,-32100);
    ordinary.close()?;
    let root=create_root(td.path());let mut unclaimed=Peer::spawn(&fixture_args(&root),false,false)?;
    error(unclaimed.call(unclaimed.status_request())?,-32100);
    error(unclaimed.call(Method::SyntheticAgentControl(SyntheticAgentControlRequest::default()))?,-32100);
    unclaimed.close()?;
    assert!(!root.join("config/litshop/turn-transcripts-v1").exists());
    assert_eq!(std::fs::read_dir(root.join("library/units"))?.count(),0);
    Ok(())
}

#[test]
fn existing_root_and_mixed_startup_never_adopt_or_modify_library()->Result<()>{
    let td=tempfile::tempdir()?;let existing=create_root(td.path());std::fs::create_dir(&existing)?;
    let witness=existing.join("owner-data");std::fs::write(&witness,b"UNCHANGED")?;
    let rejected=Command::new(env!("CARGO_BIN_EXE_litshopd")).args(fixture_args(&existing)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    assert!(!rejected.success());assert_eq!(std::fs::read(&witness)?,b"UNCHANGED");assert_eq!(std::fs::read_dir(&existing)?.count(),1);
    let fresh=create_root(td.path());
    let rejected=Command::new(env!("CARGO_BIN_EXE_litshopd")).args(fixture_args(&fresh)).arg("--library").arg(&existing).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()?;
    assert!(!rejected.success());assert!(!fresh.exists());assert_eq!(std::fs::read(&witness)?,b"UNCHANGED");
    Ok(())
}

#[test]
fn actual_compiled_acp_peer_send_stream_stop_history_and_eof_reap()->Result<()>{
    let td=tempfile::tempdir()?;let root=create_root(td.path());let mut p=Peer::spawn(&fixture_args(&root),true,true)?;
    let initial=p.status()?;assert!(phase(&initial,SyntheticAgentPhase::Disconnected));assert!(!initial.can_send&&!initial.can_stop);
    // Dedicated controlled runtime owns its actual project internally. The
    // initialized synthetic scope cannot call ordinary read-side methods,
    // irrespective of a fabricated progress session or valid project UUID.
    error(p.call(Method::ListResearch(ListResearch{after:None,limit:4}))?,-32003);
    error(p.call(Method::OpenResearchProgress(OpenResearchProgress{progress_session:initial.owner_session.clone(),project_id:initial.project_id.clone(),expected_project_generation:initial.project_generation}))?,-32003);
    error(p.call(Method::ReadResearchProgressPage(ReadResearchProgressPage::default()))?,-32003);
    error(p.call(Method::ReadResearchProgressEvents(ReadResearchProgressEvents::default()))?,-32003);
    error(p.call(Method::ReadCoordinatorProgress(ReadCoordinatorProgress::default()))?,-32003);
    error(p.call(Method::ReadCoordinatorHistory(ReadCoordinatorHistory::default()))?,-32003);
    error(p.call(Method::ReadTaskHistory(ReadTaskHistory::default()))?,-32003);
    error(p.call(Method::ReadHandoffHistory(ReadHandoffHistory::default()))?,-32003);
    error(p.call(Method::ReadBoardSignals(ReadBoardSignals::default()))?,-32003);
    error(p.call(Method::ReadResearchEvidence(ReadResearchEvidence::default()))?,-32003);
    error(p.call(Method::ReleaseResearchProgress(ReleaseResearchProgress::default()))?,-32003);
    let first_connect=op(&initial,SyntheticAgentOperation::Connect,None);
    assert_eq!(ctrl(&mut p,&initial,SyntheticAgentOperation::Connect,None)?.admitted_turn,None);
    error(p.call(Method::SyntheticAgentControl(first_connect))?,-32101);
    let ready=p.await_status(|s|phase(s,SyntheticAgentPhase::Ready)&&s.can_send)?;
    assert!(ready.conversation_id.is_some()&&ready.session_epoch.is_some()&&!ready.archive_failed);
    let epoch=ready.session_epoch.clone().unwrap();let conversation=ready.conversation_id.clone().unwrap();
    let mut wrong=op(&ready,SyntheticAgentOperation::Send,Some("not admitted"));
    wrong.session_epoch=Some(uuid::Uuid::new_v4().to_string());
    error(p.call(Method::SyntheticAgentControl(wrong))?,-32101);
    let fresh=p.status()?;let too_long="x".repeat(4097);
    error(p.call(Method::SyntheticAgentControl(op(&fresh,SyntheticAgentOperation::Send,Some(&too_long))))?,-32602);
    let fresh=p.status()?;let text="Literal synthetic input 中文\nline two";
    let first=ctrl(&mut p,&fresh,SyntheticAgentOperation::Send,Some(text))?.admitted_turn.unwrap();
    let streaming=p.await_status(|s|s.active_turn==Some(first)&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
    assert_eq!(streaming.active_user_text.as_deref(),Some(text));assert!(streaming.can_stop&&!streaming.can_send);
    let done=p.await_status(|s|phase(s,SyntheticAgentPhase::Ready)&&s.completed_turn==Some(first))?;
    assert_eq!(done.history.len(),1);assert_eq!(done.history[0].turn,first);
    assert_eq!(done.history[0].user_text,text);assert_eq!(done.history[0].agent_text,format!("[Synthetic ACP fixture] {text}"));
    assert_eq!(done.history[0].stop_reason,"end_turn");assert!(!done.archive_failed);
    let second=ctrl(&mut p,&done,SyntheticAgentOperation::Send,Some("cancel this exact physical turn"))?.admitted_turn.unwrap();
    let running=p.await_status(|s|s.active_turn==Some(second)&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
    let mut wrong=op(&running,SyntheticAgentOperation::Stop,None);wrong.active_turn=Some(first);
    error(p.call(Method::SyntheticAgentControl(wrong))?,-32101);
    let actual=p.status()?;assert_eq!(actual.active_turn,Some(second));assert!(actual.can_stop);
    ctrl(&mut p,&actual,SyntheticAgentOperation::Stop,None)?;
    let stopped=p.await_status(|s|phase(s,SyntheticAgentPhase::Ready)&&s.completed_turn==Some(second))?;
    assert_eq!(stopped.history.len(),2);assert_eq!(stopped.history[1].stop_reason,"cancelled");assert!(!stopped.archive_failed);
    let third=ctrl(&mut p,&stopped,SyntheticAgentOperation::Send,Some("EOF must cancel and reap"))?.admitted_turn.unwrap();
    let active=p.await_status(|s|s.active_turn==Some(third)&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
    assert_eq!(active.session_epoch.as_deref(),Some(epoch.as_str()));
    // EOF while an actual physical ACP turn is running must close the sole
    // actor and permit reopening the scheduler after its worker is reaped.
    p.close()?;
    let archive=TurnTranscriptStore::open_existing(&root.join("config/litshop"))?.context("actual archive")?;
    let a=archive.read(&epoch,first)?;assert_eq!(a.start.local_id,conversation);assert_eq!(a.start.user_text,text);
    assert_eq!(a.terminal.unwrap().outcome,TurnOutcome::Completed);
    let b=archive.read(&epoch,second)?;assert_eq!(b.terminal.unwrap().outcome,TurnOutcome::Cancelled);
    let c=archive.read(&epoch,third)?;assert_eq!(c.start.user_text,"EOF must cancel and reap");
    assert!(matches!(c.terminal.context("EOF terminal was not persisted")?.outcome,TurnOutcome::Cancelled|TurnOutcome::Interrupted));
    let store=StudyStore::open(&root.join("studies").join(&initial.project_id).join("schedule"))?;
    let coordinator=store.coordinator_progress()?.context("actual main coordinator")?;
    assert_eq!(coordinator.phase,CoordinatorPhase::Closed);assert_eq!(coordinator.conversation_id,conversation);
    assert!(store.snapshot()?.tasks.is_empty());assert_eq!(std::fs::read_dir(root.join("library/units"))?.count(),0);
    assert!(!root.join("config/litshop/network-routes.json").exists());
    // Actual fixture metadata remains inspectable through a separate
    // ordinary read-only daemon only after the actual synthetic worker is
    // reaped. This does not revive its synthetic owner authority.
    drop(store);
    let library=root.join("library");let studies=root.join("studies");
    let mut ordinary=Peer::spawn(&[std::ffi::OsStr::new("--library"),library.as_os_str(),std::ffi::OsStr::new("--research-base"),studies.as_os_str()],true,false)?;
    let Reply::ResearchPage(projects)=ordinary.call(Method::ListResearch(ListResearch{after:None,limit:4}))? else{panic!("Actual reaped synthetic research project unavailable")};
    assert_eq!(projects.projects.len(),1);assert_eq!(projects.projects[0].id,initial.project_id);
    assert_eq!(projects.projects[0].generation,initial.project_generation);
    error(ordinary.call(ordinary.status_request())?,-32100);ordinary.close()?;
    Ok(())
}

#[test]
fn explicit_close_observes_real_worker_reap_without_second_actor()->Result<()>{
    let td=tempfile::tempdir()?;let root=create_root(td.path());
    let mut p=Peer::spawn(&fixture_args(&root),true,true)?;
    let initial=p.status()?;ctrl(&mut p,&initial,SyntheticAgentOperation::Connect,None)?;
    let ready=p.await_status(|s|phase(s,SyntheticAgentPhase::Ready)&&s.can_send)?;
    assert!(ready.active_agent_text.is_none());
    let admitted=ctrl(&mut p,&ready,SyntheticAgentOperation::Send,Some("close after actual stream"))?.admitted_turn.unwrap();
    let active=p.await_status(|s|s.active_turn==Some(admitted)&&s.active_agent_text.as_deref()==Some("[Synthetic ACP fixture] "))?;
    ctrl(&mut p,&active,SyntheticAgentOperation::Close,None)?;
    let closed=p.await_status(|s|phase(s,SyntheticAgentPhase::Closed)&&s.worker_reaped)?;
    assert!(!closed.can_send&&!closed.can_stop&&closed.active_turn.is_none()&&closed.active_agent_text.is_none());
    assert_eq!(closed.conversation_id,ready.conversation_id);assert_eq!(closed.session_epoch,ready.session_epoch);
    error(p.call(Method::SyntheticAgentControl(op(&closed,SyntheticAgentOperation::Connect,None)))?,-32602);
    p.close()?;
    let store=StudyStore::open(&root.join("studies").join(&initial.project_id).join("schedule"))?;
    assert_eq!(store.coordinator_progress()?.context("actual Coordinator")?.phase,CoordinatorPhase::Closed);
    Ok(())
}
