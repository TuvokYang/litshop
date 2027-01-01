#![cfg(feature="test-agent")]
use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase,SessionStatus},acp_queue::{QueueScope,QueueEntryState},agent_profiles::AgentProfile};
use std::{path::PathBuf,time::{Instant,Duration},thread};

fn wait(m:&SessionManager,id:&str,p:impl Fn(&SessionStatus)->bool)->SessionStatus{
 let deadline=Instant::now()+Duration::from_secs(10);
 loop{let s=m.status(id).unwrap();if p(&s){return s;}assert!(s.phase!=SessionPhase::Failed,"session failed: {s:?}");assert!(Instant::now()<deadline,"timed out: {s:?}");thread::sleep(Duration::from_millis(5));}
}
fn complete(m:&SessionManager,id:&str,turn:u64){
 wait(m,id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn)&&s.active_turn.is_none());
}
fn profile()->AgentProfile{
 let mut p=AgentProfile::new("Owned queue fixture".into(),PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture"))).unwrap();
 p.args=vec!["--queue-proof".into()];p.timeout_seconds=10;p.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Native;p
}
fn xml_profile()->AgentProfile{let mut p=profile();p.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Xml;p}
fn start(m:&mut SessionManager,id:&str,root:&std::path::Path,scope:QueueScope){
 m.open_new(id.into(),profile().review().unwrap(),vec![],true,|_|None).unwrap();
 wait(m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.join("queues"),scope).unwrap();
}
fn close(m:&mut SessionManager,id:&str){
 m.close(id).unwrap();wait(m,id,|s|s.phase==SessionPhase::Closed);
 let deadline=Instant::now()+Duration::from_secs(3);
 while m.forget_closed(id).is_err(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
}
#[test]fn ordered_exact_completion_queue_replay_and_scope_drift(){
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="ordered";let scope=QueueScope{project_id:Some("project".into()),project_revision:Some(3),task_id:Some("task".into()),task_revision:Some(2)};
 start(&mut m,id,root.path(),scope.clone());
 let t=m.send(id,"first".into(),true).unwrap();
 let a=m.enqueue_after(id,t,"queued-wire-1".into(),"visible-1".into(),true).unwrap();
 let b=m.enqueue_after(id,t,"never-send".into(),"remove".into(),true).unwrap();
 let c=m.enqueue_after(id,t,"queued-wire-2".into(),"visible-2".into(),true).unwrap();
 m.remove_queued(id,&b.id).unwrap();
 assert!(m.enqueue_after(id,t+1,"stale".into(),"stale".into(),true).is_err());
 assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());
 complete(&m,id,t);assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:first");
 assert!(m.send(id,"jump ahead".into(),true).is_err());
 let mut drift=scope.clone();drift.project_revision=Some(4);
 assert!(m.dispatch_queued_after(id,t,&drift).unwrap().is_none());
 assert!(m.queue_status(id).unwrap().paused);
 m.resume_queue(id,true).unwrap();
 let d=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();assert_eq!(d.entry_id,a.id);assert_eq!(d.display,"visible-1");
 assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());
 complete(&m,id,d.turn);assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:queued-wire-1");
 let e=m.dispatch_queued_after(id,d.turn,&scope).unwrap().unwrap();assert_eq!(e.entry_id,c.id);
 complete(&m,id,e.turn);assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:queued-wire-2");
 assert!(m.queue_status(id).unwrap().entries.is_empty());
 assert!(m.dispatch_queued_after(id,e.turn,&scope).unwrap().is_none());
 let history=m.history(id).unwrap();assert_eq!(history.turns.iter().map(|t|t.user_text.as_str()).collect::<Vec<_>>(),vec!["first","queued-wire-1","queued-wire-2"]);
 close(&mut m,id);
}
#[test]fn pause_cancel_abnormal_and_exact_config_change_require_owner(){
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="pause";let scope=QueueScope::default();
 start(&mut m,id,root.path(),scope.clone());
 let t=m.send(id,"first".into(),true).unwrap();
 let a=m.enqueue_after(id,t,"paused-wire".into(),"paused".into(),true).unwrap();m.pause_queue(id).unwrap();complete(&m,id,t);
 assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());
 assert!(m.resume_queue(id,false).is_err());m.resume_queue(id,true).unwrap();
 let x=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();assert_eq!(x.entry_id,a.id);complete(&m,id,x.turn);
 let t=m.send(id,"cancel-fixture".into(),true).unwrap();
 let a=m.enqueue_after(id,t,"after-cancel".into(),"queued".into(),true).unwrap();
 // Ensure the provider entered its cancellable prompt before cancel.
 thread::sleep(Duration::from_millis(40));m.cancel(id,t).unwrap();complete(&m,id,t);
 assert_eq!(m.last_turn(id).unwrap().result.stop_reason,"cancelled");
 assert!(m.queue_status(id).unwrap().paused);assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());assert!(m.resume_queue(id,true).is_err());
 let t=m.send(id,"restart boundary".into(),true).unwrap();m.resume_queue(id,true).unwrap();complete(&m,id,t);
 let x=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();assert_eq!(x.entry_id,a.id);complete(&m,id,x.turn);
 let t=m.send(id,"abnormal-fixture".into(),true).unwrap();let a=m.enqueue_after(id,t,"not after max".into(),"pending".into(),true).unwrap();complete(&m,id,t);
 assert!(m.queue_status(id).unwrap().paused);assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());m.remove_queued(id,&a.id).unwrap();
 let t=m.send(id,"drift-fixture".into(),true).unwrap();m.resume_queue(id,true).unwrap();
 let a=m.enqueue_after(id,t,"old configuration".into(),"pending".into(),true).unwrap();complete(&m,id,t);
 assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());assert!(m.queue_status(id).unwrap().paused);assert!(m.resume_queue(id,true).is_err());m.remove_queued(id,&a.id).unwrap();
 close(&mut m,id);
}
#[test]fn prior_generation_pending_retained_not_automatically_replayed(){
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="restore";let scope=QueueScope::default();
 start(&mut m,id,root.path(),scope.clone());
 let t=m.send(id,"first".into(),true).unwrap();let a=m.enqueue_after(id,t,"old retained".into(),"visible".into(),true).unwrap();
 complete(&m,id,t);close(&mut m,id);
 start(&mut m,id,root.path(),scope.clone());
 let q=m.queue_status(id).unwrap();assert!(q.paused);assert_eq!(q.entries[0].id,a.id);assert_eq!(q.entries[0].state,QueueEntryState::Retained);
 let t=m.send(id,"fresh".into(),true).unwrap();m.resume_queue(id,true).unwrap();complete(&m,id,t);
 assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());assert_eq!(m.history(id).unwrap().turns.len(),1);
 m.remove_queued(id,&a.id).unwrap();close(&mut m,id);
}


#[test]fn actual_native_complete_requires_one_reviewed_queue_renewal(){
 use litshop_plugins::acp::{AcpNativeTools,AcpSessionSetup};
 use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 use serde_json::json;
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="lifecycle";let scope=QueueScope::default();
 let mut profile=profile();profile.args=vec!["--queue-lifecycle".into()];
 let calls=Arc::new(AtomicUsize::new(0));let renewals=Arc::new(AtomicUsize::new(0));let c=calls.clone();let r=renewals.clone();
 let tools=AcpNativeTools::new_guarded(vec![litshop_plugins::lifecycle_wire::definition("complete").unwrap()],move|name,_,current|{
  assert!(current());assert_eq!(name,"complete");assert_eq!(c.fetch_add(1,Ordering::SeqCst),r.load(Ordering::SeqCst));
  Ok(json!({"report_recorded":true,"terminal":true,"success_verified":false}))
 }).unwrap();
 let r=renewals.clone();let setup=AcpSessionSetup::new(Some(tools),Some("Owned lifecycle fixture".into())).unwrap()
  .with_lifecycle_renewal(move||{r.fetch_add(1,Ordering::SeqCst);Ok(())});
 m.open_new_with_setup(id.into(),profile.review().unwrap(),vec![],setup,true,|_|None).unwrap();
 wait(&m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 let t=m.send(id,"first lifecycle".into(),true).unwrap();
 let a=m.enqueue_after(id,t,"queued lifecycle".into(),"reviewed display".into(),true).unwrap();
 complete(&m,id,t);assert_eq!(calls.load(Ordering::SeqCst),1);assert_eq!(renewals.load(Ordering::SeqCst),0);
 let d=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();assert_eq!(d.entry_id,a.id);
 complete(&m,id,d.turn);assert_eq!(calls.load(Ordering::SeqCst),2);assert_eq!(renewals.load(Ordering::SeqCst),1);
 assert!(m.queue_status(id).unwrap().entries.is_empty());close(&mut m,id);
}

#[test]fn actual_archive_exact_epoch_and_task_scope(){
 use litshop_plugins::turn_transcript::{TranscriptScope,TurnTranscriptStore};
 use litshop_plugins::turn_telemetry::TurnOutcome;
 let mut m=SessionManager::new();
 let id=uuid::Uuid::new_v4().to_string();
 let scope=TranscriptScope{project_id:Some("archive-project".into()),project_revision:Some(7),task_id:Some("archive-task".into()),task_attempt_id:Some(id.clone())};
 m.open_new(id.clone(),profile().review().unwrap(),vec![],true,|_|None).unwrap();
 m.bind_transcript_scope(&id,&scope).unwrap();
 wait(&m,&id,|s|s.phase==SessionPhase::Ready);
 let epoch=m.status(&id).unwrap().session_epoch;
 let t=m.send_visible(&id,"wire fixture".into(),"owner visible text".into(),true).unwrap();
 let store=TurnTranscriptStore::default_device().unwrap();
 let deadline=Instant::now()+Duration::from_secs(3);
 loop{if let Ok(r)=store.read(&epoch,t){assert_eq!(r.start.user_text,"owner visible text");break}assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
 assert!(m.bind_transcript_scope(&id,&TranscriptScope::default()).is_err());complete(&m,&id,t);
 let r=store.read(&epoch,t).unwrap();assert_eq!(r.start.scope,scope);let end=r.terminal.unwrap();
 assert_eq!(end.outcome,TurnOutcome::Completed);assert_eq!(end.assistant_text,"ACK:wire fixture");
 assert_eq!(end.telemetry_id.as_deref(),m.status(&id).unwrap().last_turn_telemetry.as_ref().map(|r|r.id.as_str()));
 close(&mut m,&id);drop(m);
 let store=TurnTranscriptStore::default_device().unwrap();let list=store.list_attempt("archive-project","archive-task",&id,10).unwrap();
 assert_eq!(list.len(),1);assert_eq!(list[0].session_epoch,epoch);assert_eq!(list[0].turn,t);
}

#[test]fn xml_claim_spans_provider_end_then_disclosure_and_rebases_remaining_queue(){
 use litshop_plugins::{acp::AcpSessionSetup,agent_loop::ToolResult};
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="xml-queue";let scope=QueueScope::default();
 let setup=AcpSessionSetup::new(None,None).unwrap().with_xml_loop(&["get_item".into()],false).unwrap();
 m.open_new_with_setup(id.into(),xml_profile().review().unwrap(),vec![],setup,true,|_|None).unwrap();
 wait(&m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 let t=m.send(id,"initial".into(),true).unwrap();
 let a=m.enqueue_after(id,t,"xml-queued".into(),"show".into(),true).unwrap();
 let b=m.enqueue_after(id,t,"trailing".into(),"show".into(),true).unwrap();complete(&m,id,t);
 let q=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();complete(&m,id,q.turn);
 let snapshot=m.queue_status(id).unwrap();assert_eq!(snapshot.entries[0].id,a.id);
 assert_eq!(snapshot.entries[0].state,QueueEntryState::Dispatching{turn:q.turn});
 assert!(m.dispatch_queued_after(id,q.turn,&scope).unwrap().is_none());assert!(m.logical_terminal(id).is_none());
 let call=m.xml_pending_call(id,q.turn).unwrap();let mut tamper=call.clone();tamper.id="other".into();
 assert!(m.xml_authorize_tool(id,&tamper).is_err());let effect=m.xml_authorize_tool(id,&call).unwrap();
 assert!(m.xml_authorize_tool(id,&call).is_err());assert!(effect.guard().guard_current());
 let wire=effect.finish(ToolResult::Returned(serde_json::json!({"title":"example"}))).unwrap().unwrap();
 assert!(m.send_xml_continuation(id,q.turn,"changed","result".into(),true).is_err());
 assert!(m.send_xml_continuation(id,q.turn,&wire,"result".into(),false).is_err());
 let t=m.send_xml_continuation(id,q.turn,&wire,"result".into(),true).unwrap();complete(&m,id,t);
 assert_eq!(m.last_turn(id).unwrap().result.text,"XML final");let receipt=m.logical_terminal(id).unwrap();assert_eq!(receipt.initial_turn,Some(q.turn));assert_eq!(receipt.final_turn,Some(t));assert_eq!(receipt.provider_rounds,2);let snapshot=m.queue_status(id).unwrap();
 assert_eq!(snapshot.entries.len(),1);assert_eq!(snapshot.entries[0].id,b.id);assert_eq!(snapshot.entries[0].after_turn,t);
 let tail=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();assert_eq!(tail.entry_id,b.id);complete(&m,id,tail.turn);close(&mut m,id);
}
#[test]fn actual_xml_scoped_read_release_rechecks_after_worker_admission(){
 use litshop_plugins::{acp::{AcpSessionSetup,OwnedTurnGuard},agent_loop::ToolResult,turn_telemetry::TurnOutcome,
  turn_transcript::TurnTranscriptStore};
 use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 for admitted in [false,true]{
  let mut m=SessionManager::new();let id=uuid::Uuid::new_v4().to_string();
  let setup=AcpSessionSetup::default().with_xml_loop(&["get_item".into()],false).unwrap();
  m.open_new_with_setup(id.clone(),xml_profile().review().unwrap(),vec![],setup,true,|_|None).unwrap();
  wait(&m,&id,|s|s.phase==SessionPhase::Ready);
  let epoch=m.status(&id).unwrap().session_epoch;
  let first=m.send(&id,"xml-queued".into(),true).unwrap();complete(&m,&id,first);
  let call=m.xml_pending_call(&id,first).unwrap();
  let wire=m.xml_authorize_tool(&id,&call).unwrap().finish(ToolResult::Returned(serde_json::json!({"title":"reviewed selected source"}))).unwrap().unwrap();
  let calls=Arc::new(AtomicUsize::new(0));let c=calls.clone();
  // Queue admission and the worker's pre-journal check pass. The exact
  // post-encoding writer admission then observes authority loss.
  let guard:OwnedTurnGuard=Arc::new(move||c.fetch_add(1,Ordering::SeqCst)<2||admitted);
  assert!(m.send_xml_continuation_guarded(&id,first,"add_note",&wire,"read result".into(),true,guard.clone()).is_err());
  assert_eq!(calls.load(Ordering::SeqCst),0);
  let next=m.send_xml_continuation_guarded(&id,first,"get_item",&wire,"read result".into(),true,guard).unwrap();
  if admitted{
   complete(&m,&id,next);assert_eq!(m.last_turn(&id).unwrap().result.text,"XML final");
   let receipt=m.logical_terminal(&id).unwrap();assert!(receipt.provider_end_turn_verified);
   close(&mut m,&id);
  }else{
   wait(&m,&id,|s|s.phase==SessionPhase::Failed&&s.active_turn.is_none());
   let receipt=m.logical_terminal(&id).unwrap();assert!(!receipt.provider_end_turn_verified);
   assert_eq!(m.last_turn(&id).unwrap().turn,first);
   let record=TurnTranscriptStore::default_device().unwrap().read(&epoch,next).unwrap();
   let terminal=record.terminal.unwrap();assert_eq!(terminal.outcome,TurnOutcome::Failed);
   assert!(terminal.assistant_text.is_empty(),"a provider result arrived despite refused admission");
   let deadline=Instant::now()+Duration::from_secs(10);
   while m.forget_closed(&id).is_err(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
  }
  assert_eq!(calls.load(Ordering::SeqCst),3);
 }
}
#[test]fn actual_guarded_task_evidence_uses_separate_source_proof_once_at_writer(){
 use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::ReviewedTaskEvidenceGuard,
  agent_loop::TaskAttemptBinding,turn_telemetry::TurnOutcome,turn_transcript::{TranscriptScope,TurnTranscriptStore}};
 use std::sync::{Arc,atomic::{AtomicUsize,AtomicBool,Ordering}};
 for (cheap_worker,full_ok,revoke_after_full) in [(true,true,false),(true,false,false),(false,true,false),(true,true,true)]{
  let mut m=SessionManager::new();
  let id=uuid::Uuid::new_v4().to_string();let project=uuid::Uuid::new_v4().to_string();let task=uuid::Uuid::new_v4().to_string();
  let scope=TranscriptScope{project_id:Some(project.clone()),project_revision:Some(1),task_id:Some(task.clone()),task_attempt_id:Some(id.clone())};
  let authority=Arc::new(AtomicBool::new(true));let live=authority.clone();
  let setup=AcpSessionSetup::default().for_task(TaskAttemptBinding{project_id:project,project_revision:1,task_id:task,task_revision:1,run_id:id.clone()}).unwrap()
   .with_session_authority_guard(move||live.load(Ordering::Acquire));
  m.open_new_with_setup(id.clone(),profile().review().unwrap(),vec![],setup,true,|_|None).unwrap();
  wait(&m,&id,|s|s.phase==SessionPhase::Ready);let epoch=m.status(&id).unwrap().session_epoch;
  let cheap=Arc::new(AtomicUsize::new(0));let full=Arc::new(AtomicUsize::new(0));
  let make=||{
   let c=cheap.clone();let f=full.clone();let live=authority.clone();
   ReviewedTaskEvidenceGuard::new(Arc::new(move||c.fetch_add(1,Ordering::SeqCst)==0||cheap_worker),
    Arc::new(move||{f.fetch_add(1,Ordering::SeqCst);if revoke_after_full{live.store(false,Ordering::Release);}full_ok}))
  };
  let prompt="selected original excerpt: test proof";
  assert!(m.send_exact_task_visible_guarded(&id,"stale-epoch",&scope,prompt.into(),"reviewed excerpt".into(),make()).is_err());
  let mut stale=scope.clone();stale.project_revision=Some(2);
  assert!(m.send_exact_task_visible_guarded(&id,&epoch,&stale,prompt.into(),"reviewed excerpt".into(),make()).is_err());
  assert_eq!(cheap.load(Ordering::SeqCst),0);assert_eq!(full.load(Ordering::SeqCst),0);
  let turn=m.send_exact_task_visible_guarded(&id,&epoch,&scope,prompt.into(),"reviewed excerpt".into(),make()).unwrap();
  if cheap_worker&&full_ok&&!revoke_after_full{
   complete(&m,&id,turn);assert_eq!(m.last_turn(&id).unwrap().result.text,format!("ACK:{prompt}"));close(&mut m,&id);
  }else{
   wait(&m,&id,|s|s.phase==SessionPhase::Failed&&s.active_turn.is_none());
   assert!(m.last_turn(&id).is_none(),"no provider response on refused disclosure");
   let record=TurnTranscriptStore::default_device().unwrap().read(&epoch,turn);
   if cheap_worker{
    let terminal=record.unwrap().terminal.unwrap();assert_eq!(terminal.outcome,TurnOutcome::Failed);assert!(terminal.assistant_text.is_empty());
   }else{assert!(record.is_err(),"cheap failure must precede journaling");}
   assert!(m.send_exact_task_visible_guarded(&id,&epoch,&scope,prompt.into(),"reviewed excerpt".into(),make()).is_err(),"failed actor must not replay");
   let deadline=Instant::now()+Duration::from_secs(10);
   while m.forget_closed(&id).is_err(){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
  }
  assert_eq!(cheap.load(Ordering::SeqCst),2);
  assert_eq!(full.load(Ordering::SeqCst),usize::from(cheap_worker));
 }
 // Retrospective transcript scope association is not a reviewed launch.
 let mut m=SessionManager::new();let id=uuid::Uuid::new_v4().to_string();
 let scope=TranscriptScope{project_id:Some(uuid::Uuid::new_v4().to_string()),project_revision:Some(1),
  task_id:Some(uuid::Uuid::new_v4().to_string()),task_attempt_id:Some(id.clone())};
 m.open_new(id.clone(),profile().review().unwrap(),vec![],true,|_|None).unwrap();m.bind_transcript_scope(&id,&scope).unwrap();
 wait(&m,&id,|s|s.phase==SessionPhase::Ready);let epoch=m.status(&id).unwrap().session_epoch;
 let no_call=ReviewedTaskEvidenceGuard::new(Arc::new(||panic!("ordinary actor cannot run reviewed evidence guard")),Arc::new(||panic!("ordinary actor cannot run source proof")));
 assert!(m.send_exact_task_visible_guarded(&id,&epoch,&scope,"source".into(),"reviewed".into(),no_call).is_err());
 assert_eq!(m.status(&id).unwrap().started_turn_count,Some(0));close(&mut m,&id);
}

#[test]fn actual_project_main_observer_is_exact_nonowning_and_cannot_reanimate(){
 use litshop_plugins::acp::AcpSessionSetup;
 use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
 let mut m=SessionManager::new();let id=uuid::Uuid::new_v4().to_string();let project=uuid::Uuid::new_v4().to_string();
 let current=Arc::new(AtomicBool::new(true));
 let setup=||{let live=current.clone();AcpSessionSetup::default().for_project(&project,1).unwrap().with_session_authority_guard(move||live.load(Ordering::Acquire))};
 m.open_new_with_setup(id.clone(),profile().review().unwrap(),vec![],setup(),true,|_|None).unwrap();
 wait(&m,&id,|s|s.phase==SessionPhase::Ready);let old_epoch=m.status(&id).unwrap().session_epoch;
 assert!(m.live_project_main_actor_guard(&id,&project,2,&old_epoch).is_err());
 assert!(m.project_main_ready_status(&id,&project,2,&old_epoch).is_none());
 assert!(m.project_main_ready_status(&id,&project,1,"wrong-epoch").is_none());
 assert!(m.live_project_main_actor_guard(&id,&project,1,"wrong-epoch").is_err());
 let until=Instant::now()+Duration::from_secs(5);
 let original=loop{if let Ok(g)=m.live_project_main_actor_guard(&id,&project,1,&old_epoch){break g}
  assert!(Instant::now()<until);thread::sleep(Duration::from_millis(5));};
 // Busy snapshots fail closed, so require an actual observable live instant.
 let until=Instant::now()+Duration::from_secs(5);
 while !original()||m.project_main_ready_status(&id,&project,1,&old_epoch).is_none(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(5));}
 current.store(false,Ordering::Release);assert!(!original(),"existing reviewed actor authority revoked");
 m.close(&id).unwrap();assert!(!original());assert!(m.project_main_ready_status(&id,&project,1,&old_epoch).is_none());close(&mut m,&id);assert!(!original());
 current.store(true,Ordering::Release);
 m.open_new_with_setup(id.clone(),profile().review().unwrap(),vec![],setup(),true,|_|None).unwrap();
 wait(&m,&id,|s|s.phase==SessionPhase::Ready);let new_epoch=m.status(&id).unwrap().session_epoch;
 assert_ne!(old_epoch,new_epoch);assert!(!original());assert!(m.project_main_ready_status(&id,&project,1,&old_epoch).is_none());
 assert!(m.live_project_main_actor_guard(&id,&project,1,&old_epoch).is_err());
 let until=Instant::now()+Duration::from_secs(5);
 let new=loop{if let Ok(g)=m.live_project_main_actor_guard(&id,&project,1,&new_epoch){break g}
  assert!(Instant::now()<until);thread::sleep(Duration::from_millis(5));};
 close(&mut m,&id);assert!(!new());assert!(!original());
}
#[test]fn actual_project_main_logical_idle_fence_rejects_xml_intermediate_ready_and_accepts_native_terminal(){
 use litshop_plugins::{acp::{AcpNativeTools,AcpSessionSetup},agent_loop::ToolResult,agent_profiles::ResearchTransport};
 use serde_json::json;
 let project=uuid::Uuid::new_v4().to_string();
 let wait_idle=|manager:&SessionManager,id:&str,epoch:&str|{
  let until=Instant::now()+Duration::from_secs(5);
  while manager.project_main_ready_status(id,&project,1,epoch).is_none(){assert!(Instant::now()<until,"No exact logical idle actor");thread::sleep(Duration::from_millis(5));}
 };
 // Actual project main XML workflow, not an independent generic session.
 let mut m=SessionManager::new();let id=uuid::Uuid::new_v4().to_string();let mut p=profile();p.research_transport=ResearchTransport::Xml;
 let setup=AcpSessionSetup::default().for_project(&project,1).unwrap().with_xml_loop(&["read_coordinator_progress".into()],false).unwrap().with_xml_main_coordinator(&id).unwrap().with_session_authority_guard(||true);
 m.open_new_with_setup(id.clone(),p.review().unwrap(),vec![],setup,true,|_|None).unwrap();
 let epoch=wait(&m,&id,|s|s.phase==SessionPhase::Ready).session_epoch;wait_idle(&m,&id,&epoch);
 let t=m.send(&id,"xml-main-idle-proof".into(),true).unwrap();complete(&m,&id,t);
 let call=m.xml_pending_call(&id,t).expect("Actual pending Coordinator tool frame");assert_eq!(call.name,"read_coordinator_progress");
 assert!(m.logical_terminal(&id).is_none());assert!(m.project_main_ready_status(&id,&project,1,&epoch).is_none(),"Physical Ready is not logical idle");
 // Exact same live actor authority is still available; it cannot stand in
 // for the stricter owner-mutation idle observation.
 let until=Instant::now()+Duration::from_secs(5);
 loop{if m.live_project_main_actor_guard(&id,&project,1,&epoch).is_ok(){break}assert!(Instant::now()<until);thread::sleep(Duration::from_millis(5));}
 let effect=m.xml_authorize_tool(&id,&call).unwrap();assert!(m.project_main_ready_status(&id,&project,1,&epoch).is_none());
 let wire=effect.finish(ToolResult::Returned(json!({"tasks":[]}))).unwrap().unwrap();
 assert!(m.project_main_ready_status(&id,&project,1,&epoch).is_none(),"Awaiting exact disclosure is not idle");
 let terminal=m.send_xml_continuation(&id,t,&wire,"Reviewed Coordinator result".into(),true).unwrap();complete(&m,&id,terminal);
 assert!(m.logical_terminal(&id).unwrap().provider_end_turn_verified);wait_idle(&m,&id,&epoch);close(&mut m,&id);
 // Real native tool-capable project actor; actual native completion remains
 // admissible once its logical machine is terminal, not just handshake-ready.
 let id=uuid::Uuid::new_v4().to_string();let mut p=profile();p.args=vec!["--queue-lifecycle".into()];p.research_transport=ResearchTransport::Native;
 let tools=AcpNativeTools::new_guarded(vec![litshop_plugins::lifecycle_wire::definition("complete").unwrap()],|name,_,current|{
  assert!(current());assert_eq!(name,"complete");Ok(json!({"report_recorded":true,"terminal":true,"success_verified":false}))
 }).unwrap();
 let setup=AcpSessionSetup::new(Some(tools),Some("Owned native idle fixture".into())).unwrap().for_project(&project,1).unwrap().with_session_authority_guard(||true);
 m.open_new_with_setup(id.clone(),p.review().unwrap(),vec![],setup,true,|_|None).unwrap();
 let epoch=wait(&m,&id,|s|s.phase==SessionPhase::Ready).session_epoch;wait_idle(&m,&id,&epoch);
 let t=m.send(&id,"first lifecycle".into(),true).unwrap();assert!(m.project_main_ready_status(&id,&project,1,&epoch).is_none());complete(&m,&id,t);
 assert!(m.logical_terminal(&id).unwrap().provider_end_turn_verified);wait_idle(&m,&id,&epoch);close(&mut m,&id);
}

#[test]fn withholding_xml_call_stops_original_queued_claim_not_next(){
 use litshop_plugins::acp::AcpSessionSetup;
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="xml-denied";let scope=QueueScope::default();
 let setup=AcpSessionSetup::default().with_xml_loop(&["get_item".into()],false).unwrap();
 m.open_new_with_setup(id.into(),xml_profile().review().unwrap(),vec![],setup,true,|_|None).unwrap();
 wait(&m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 let t=m.send(id,"first".into(),true).unwrap();m.enqueue_after(id,t,"xml-queued".into(),"xml".into(),true).unwrap();
 let b=m.enqueue_after(id,t,"must not run".into(),"next".into(),true).unwrap();complete(&m,id,t);
 let q=m.dispatch_queued_after(id,t,&scope).unwrap().unwrap();complete(&m,id,q.turn);
 m.xml_withhold(id,q.turn).unwrap();assert!(m.xml_pending_call(id,q.turn).is_none());
 assert!(m.dispatch_queued_after(id,q.turn,&scope).unwrap().is_none());assert!(m.resume_queue(id,true).is_err());
 let snapshot=m.queue_status(id).unwrap();assert!(snapshot.paused);assert_eq!(snapshot.entries.len(),1);assert_eq!(snapshot.entries[0].id,b.id);
 let disk:serde_json::Value=serde_json::from_reader(std::fs::File::open(root.path().join("queues").join(id).join("queue.json")).unwrap()).unwrap();
 assert_eq!(disk["entries"][0]["state"]["stopped"]["turn"],q.turn);
 close(&mut m,id);
}

#[test]fn queue_cannot_be_rebound_to_another_project_or_revision(){
 use litshop_plugins::turn_transcript::TranscriptScope;
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="project-queue";
 m.open_new(id.into(),profile().review().unwrap(),vec![],true,|_|None).unwrap();
 let transcript=TranscriptScope{project_id:Some("research-a".into()),project_revision:Some(1),task_id:None,task_attempt_id:None};
 m.bind_transcript_scope(id,&transcript).unwrap();wait(&m,id,|s|s.phase==SessionPhase::Ready);
 let scope=QueueScope{project_id:transcript.project_id.clone(),project_revision:Some(1),..Default::default()};
 m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 assert!(m.configure_queue(id,&root.path().join("other"),QueueScope{project_id:Some("research-b".into()),..scope.clone()}).is_err());
 assert!(m.configure_queue(id,&root.path().join("other"),QueueScope{project_revision:Some(2),..scope}).is_err());
 close(&mut m,id);
}

#[test]fn project_launch_uses_distinct_private_provider_directories_no_library_cwd(){
 use litshop_plugins::acp::AcpSessionSetup;
 let root=tempfile::tempdir().unwrap();let library=root.path().join("library");std::fs::create_dir(&library).unwrap();
 let mut m=SessionManager::new();let mut p=profile();
 p.cwd=Some(library.clone());
 assert!(m.open_new_with_setup("a".into(),p.review().unwrap(),vec![],AcpSessionSetup::default().for_project("p1",1).unwrap(),true,|_|None).is_err());
 assert!(m.status("a").is_none());
 p.cwd=None;let mut scratches=vec![];
 for (id,project) in [("a","p1"),("b","p2")]{
  m.open_new_with_setup(id.into(),p.review().unwrap(),vec![],AcpSessionSetup::default().for_project(project,1).unwrap(),true,|_|None).unwrap();
  wait(&m,id,|s|s.phase==SessionPhase::Ready);let t=m.send(id,"scratch-identity".into(),true).unwrap();complete(&m,id,t);
  let path=PathBuf::from(m.last_turn(id).unwrap().result.text);assert!(path.is_absolute()&&path.is_dir()&&!path.starts_with(&library));
  assert!(m.configure_queue(id,&root.path().join("queues"),QueueScope{project_id:Some("different".into()),project_revision:Some(1),..Default::default()}).is_err());
  scratches.push(path);
 }
 assert_ne!(scratches[0],scratches[1]);close(&mut m,"a");assert!(!scratches[0].exists()&&scratches[1].exists());
 close(&mut m,"b");assert!(!scratches[1].exists());
}

#[test]fn native_normal_stop_without_successful_required_report_cannot_advance_queue(){
 use litshop_plugins::acp::{AcpNativeTools,AcpSessionSetup};
 for (id,request) in [("absent","no report"),("blocked","blocked lifecycle")]{
     let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let scope=QueueScope::default();
     let mut profile=profile();profile.args=vec!["--queue-lifecycle".into()];
     let native=AcpNativeTools::new_guarded(vec![litshop_plugins::lifecycle_wire::definition("complete").unwrap()],
       |_,_,current|{assert!(current());Ok(serde_json::json!({"report_recorded":true,"terminal":true,"success_verified":false}))}).unwrap();
     m.open_new_with_setup(id.into(),profile.review().unwrap(),vec![],AcpSessionSetup::new(Some(native),None).unwrap(),true,|_|None).unwrap();
     wait(&m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
     let t=m.send(id,request.into(),true).unwrap();m.enqueue_after(id,t,"never sent".into(),"next".into(),true).unwrap();complete(&m,id,t);
     assert_eq!(m.last_turn(id).unwrap().result.stop_reason,"end_turn");
     assert_eq!(m.logical_terminal(id).unwrap().reason,if id=="blocked"{litshop_plugins::agent_loop::TerminalReason::Blocked}else{litshop_plugins::agent_loop::TerminalReason::Failed});
     assert!(!m.can_dispatch_after(id,t));assert!(m.queue_status(id).unwrap().paused);
     assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());close(&mut m,id);
 }
}

#[test]fn missing_complete_preserves_queue_until_new_reviewed_attempt_then_resume(){
 use litshop_plugins::{acp::{AcpNativeTools,AcpSessionSetup},acp_sessions::QueueResumeReadiness as R,agent_loop::TerminalReason};
 use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};
 for (id,request) in [("absent-recovery","no report"),("blocked-recovery","blocked lifecycle")]{
    let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let scope=QueueScope::default();
    let mut profile=profile();profile.args=vec!["--queue-lifecycle".into()];
    let calls=Arc::new(AtomicUsize::new(0));let c=calls.clone();
    let native=AcpNativeTools::new_guarded(vec![litshop_plugins::lifecycle_wire::definition("complete").unwrap()],
      move|_,_,current|{assert!(current());c.fetch_add(1,Ordering::SeqCst);Ok(serde_json::json!({"report_recorded":true,"terminal":true,"success_verified":false}))}).unwrap();
    let setup=AcpSessionSetup::new(Some(native),None).unwrap().with_lifecycle_renewal(||Ok(()));
    m.open_new_with_setup(id.into(),profile.review().unwrap(),vec![],setup,true,|_|None).unwrap();
    wait(&m,id,|s|s.phase==SessionPhase::Ready);m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
    let t=m.send(id,request.into(),true).unwrap();let a=m.enqueue_after(id,t,"queued lifecycle".into(),"original reviewed queue".into(),true).unwrap();
    assert_eq!(m.queue_resume_readiness(id),R::Running);complete(&m,id,t);
    let failed=m.logical_terminal(id).unwrap();assert!(matches!(failed.reason,TerminalReason::Failed|TerminalReason::Blocked));
    assert_eq!(m.queue_resume_readiness(id),R::NeedsNewCompletedTurn);assert!(m.resume_queue(id,true).is_err());
    assert!(!m.can_dispatch_after(id,t));assert!(m.dispatch_queued_after(id,t,&scope).unwrap().is_none());
    assert_eq!(m.queue_status(id).unwrap().entries[0].id,a.id);
    let recovery=m.send(id,"reviewed recovery".into(),true).unwrap();complete(&m,id,recovery);
    assert!(m.queue_status(id).unwrap().paused);assert_eq!(m.queue_resume_readiness(id),R::Completed);
    assert!(m.dispatch_queued_after(id,recovery,&scope).unwrap().is_none());
    assert!(m.resume_queue(id,false).is_err());m.resume_queue(id,true).unwrap();
    let d=m.dispatch_queued_after(id,recovery,&scope).unwrap().unwrap();assert_eq!(d.entry_id,a.id);complete(&m,id,d.turn);
    assert!(m.queue_status(id).unwrap().entries.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst),if request=="no report"{2}else{3});
    assert_eq!(m.history(id).unwrap().turns.iter().map(|x|x.user_text.as_str()).collect::<Vec<_>>(),vec![request,"reviewed recovery","queued lifecycle"]);
    close(&mut m,id);
 }
}

#[test]fn actual_typed_prompt_capability_and_exact_durable_queue_snapshot(){
 use litshop_plugins::prompt_content::PromptAttachment;
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let id="content-proof";let scope=QueueScope::default();
 let mut profile=profile();profile.args=vec!["--prompt-attachments".into()];
 let contents=||vec![
  PromptAttachment::Text{name:"Paste.txt".into(),text:"Exact 中文 text\nsecond line".into()},
  PromptAttachment::Image{name:"Figure.png".into(),mime:"image/png".into(),data_base64:"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a5n0AAAAASUVORK5CYII=".into()},
  PromptAttachment::Pdf{name:"Paper.pdf".into(),data_base64:"JVBERi0xLjcK".into()},
 ];
 m.open_new(id.into(),profile.review().unwrap(),vec![],true,|_|None).unwrap();
 wait(&m,id,|s|s.phase==SessionPhase::Ready);
 let caps=m.attachment_capabilities(id).unwrap();assert!(caps.image&&caps.embedded_resource&&caps.text);
 assert!(m.send_with_attachments(id,"typed-proof".into(),"reviewed".into(),contents(),false).is_err());
 let t=m.send_with_attachments(id,"typed-proof".into(),"Reviewed attachments".into(),contents(),true).unwrap();complete(&m,id,t);
 assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:typed-proof");
 assert_eq!(m.last_turn(id).unwrap().user_text,"Reviewed attachments");
 m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 let initial=m.send(id,"initial".into(),true).unwrap();
 let q=m.enqueue_with_attachments(id,initial,"typed-proof".into(),"Queued attachments".into(),contents(),true).unwrap();
 assert_eq!(q.attachments.len(),3);complete(&m,id,initial);
 let d=m.dispatch_queued_after(id,initial,&scope).unwrap().unwrap();assert_eq!(q.id,d.entry_id);assert_eq!(q.attachments,d.attachments);
 complete(&m,id,d.turn);assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:typed-proof");close(&mut m,id);
 // Baseline provider did not advertise image or embedded resources. Never
 // change the prompt silently or consume a physical turn on refusal.
 profile.args=vec!["--queue-proof".into()];m.open_new("unsupported".into(),profile.review().unwrap(),vec![],true,|_|None).unwrap();
 wait(&m,"unsupported",|s|s.phase==SessionPhase::Ready);
 assert!(m.send_with_attachments("unsupported","typed-proof".into(),"reviewed".into(),contents(),true).is_err());
 assert_eq!(m.status("unsupported").unwrap().completed_turn,None);
 close(&mut m,"unsupported");
}

#[test]fn pre_cancelled_typed_prompt_never_crosses_real_child_wire(){
 use litshop_plugins::{acp::{AcpClient,AcpConfig},prompt_content::PromptAttachment};
 let mut cfg=AcpConfig::new(PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture")),vec!["--prompt-attachments".into()]);
 cfg.trusted_external_process=true;
 let mut c=AcpClient::spawn(cfg).unwrap();c.initialize().unwrap();let id=c.new_session().unwrap();
 c.cancel_handle().cancel();
 // If this prompt reached the fixture, it would fail its exact six-block
 // assertion. Only the deliberately accepted second prompt may be emitted.
 let out=c.prompt_with_attachments(&id,"typed-proof",&[PromptAttachment::Text{name:"Draft.txt".into(),text:"Must not cross pipe".into()}],|_|{}).unwrap();
 assert_eq!(out.stop_reason,"cancelled");assert!(out.text.is_empty());
 assert_eq!(c.prompt(&id,"accepted").unwrap().text,"ACK:accepted");
}

#[test]fn actual_connect_failures_are_typed_bounded_no_credentials_no_retry_loop(){
 use litshop_plugins::acp::{AcpConnectFailure as F,AcpClient,AcpAttach};
 for (mode,expected) in [("handshake",F::Handshake),("unsupported",F::AuthenticationUnavailable),
     ("denied",F::AuthenticationDeclined),("failed",F::AuthenticationFailed),("retry",F::AuthenticationRequired)]{
    let mut m=SessionManager::new();let mut p=profile();p.args=vec![format!("--connect-failure-{mode}")];
    let mode=mode.to_owned();let id=mode.clone();
    m.open_new(id.clone(),p.review().unwrap(),vec![],true,move|methods|{
        assert!(!matches!(mode.as_str(),"handshake"|"unsupported"));assert_eq!(methods.len(),1);
        (mode!="denied").then(||methods[0].id.clone())
    }).unwrap();
    let status=wait(&m,&id,|s|s.phase==SessionPhase::Failed);
    assert_eq!(status.connection_failure,Some(expected));assert_eq!(status.error.as_deref(),Some(expected.message()));
    assert!(!status.error.unwrap().contains("DO_NOT_DISPLAY"));
 }
 let mut p=profile();p.args=vec!["--connect-failure-unsupported".into()];let mut client=AcpClient::spawn_reviewed(&p.review().unwrap(),true).unwrap();
 client.initialize().unwrap();
 for (op,expected) in [(AcpAttach::Load{session_id:"prior".into()},F::LoadUnsupported),(AcpAttach::Resume{session_id:"prior".into()},F::ResumeUnsupported)]{
    let e=client.attach_with_native_consent(op,|_|panic!("Unsupported capability must not ask for login")).unwrap_err();
    assert_eq!(F::from_error(&e),expected);
 }
}

const PCM_FIXTURE:&str="UklGRiwAAABXQVZFZm10IBAAAAABAAEAgD4AAAB9AAACABAAZGF0YQgAAAAAAHgAiP8AAA==";
fn voice()->litshop_plugins::prompt_content::PromptAttachment{
    litshop_plugins::prompt_content::PromptAttachment::Audio{name:"Voice.wav".into(),mime:"audio/wav".into(),data_base64:PCM_FIXTURE.into()}
}
#[test]fn actual_acp_audio_capability_exact_immutable_queue_and_cancellation(){
 use litshop_plugins::acp::{AcpClient,AcpConfig};
 let root=tempfile::tempdir().unwrap();let mut m=SessionManager::new();let mut p=profile();p.args=vec!["--prompt-audio".into()];
 let id="audio-proof";let scope=QueueScope::default();
 let summary=voice().summary().unwrap();
 assert_eq!(summary.sha256,"972f043e4067393d18a4e9329f6537be911f838241728ad0f6c3c5ca794b6d03");assert_eq!(summary.bytes,52);
 m.open_new(id.into(),p.review().unwrap(),vec![],true,|_|None).unwrap();
 wait(&m,id,|s|s.phase==SessionPhase::Ready);assert!(m.attachment_capabilities(id).unwrap().audio);
 assert!(m.send_with_attachments(id,"audio-proof".into(),"Bad approval".into(),vec![voice()],false).is_err());
 let t=m.send_with_attachments(id,"audio-proof".into(),"Voice prompt".into(),vec![voice()],true).unwrap();complete(&m,id,t);
 assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:audio-proof");assert_eq!(m.last_turn(id).unwrap().user_text,"Voice prompt");
 m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
 let initial=m.send(id,"initial".into(),true).unwrap();
 let mut source=vec![voice()];
 let q=m.enqueue_with_attachments(id,initial,"audio-proof".into(),"Queued voice".into(),source.clone(),true).unwrap();
 source.clear();assert_eq!(q.attachments,vec![summary]);complete(&m,id,initial);
 let dispatch=m.dispatch_queued_after(id,initial,&scope).unwrap().unwrap();
 assert_eq!(dispatch.entry_id,q.id);assert_eq!(dispatch.attachments,q.attachments);complete(&m,id,dispatch.turn);
 assert_eq!(m.last_turn(id).unwrap().result.text,"ACK:audio-proof");
 close(&mut m,id);
 for (id,arg) in [("audio-missing","--queue-proof"),("audio-wrong","--prompt-audio-wrong-cap")]{
    p.args=vec![arg.into()];m.open_new(id.into(),p.review().unwrap(),vec![],true,|_|None).unwrap();
    wait(&m,id,|s|s.phase==SessionPhase::Ready);assert!(!m.attachment_capabilities(id).unwrap().audio);
    assert!(m.send_with_attachments(id,"audio-proof".into(),"Voice prompt".into(),vec![voice()],true).is_err());
    assert!(m.status(id).unwrap().completed_turn.is_none());
    m.configure_queue(id,&root.path().join("queues"),scope.clone()).unwrap();
    let t=m.send(id,"ordinary".into(),true).unwrap();
    assert!(m.enqueue_with_attachments(id,t,"audio-proof".into(),"Queued voice".into(),vec![voice()],true).is_err());
    complete(&m,id,t);assert!(m.queue_status(id).unwrap().entries.is_empty());close(&mut m,id);
 }
 let mut cfg=AcpConfig::new(PathBuf::from(env!("CARGO_BIN_EXE_lit-acp-runtime-fixture")),vec!["--prompt-audio-pre-cancel".into()]);
 cfg.trusted_external_process=true;let mut c=AcpClient::spawn(cfg).unwrap();c.initialize().unwrap();let id=c.new_session().unwrap();
 c.cancel_handle().cancel();
 let cancelled=c.prompt_with_attachments(&id,"audio-proof",&[voice()],|_|{}).unwrap();
 assert_eq!(cancelled.stop_reason,"cancelled");assert!(cancelled.text.is_empty());
 assert_eq!(c.prompt(&id,"accepted").unwrap().text,"ACK:accepted");
}
#[test]fn strict_wav_rejects_metadata_size_mime_and_aggregate_overflow(){
 use litshop_plugins::prompt_content::{PromptAttachment,validate_pcm_wave,MAX_ATTACHMENT_BYTES};
 fn pcm(n:usize)->Vec<u8>{
    let mut b=Vec::new();b.extend_from_slice(b"RIFF");b.extend_from_slice(&(36+n as u32).to_le_bytes());b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());b.extend_from_slice(&1u16.to_le_bytes());b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes());b.extend_from_slice(&32000u32.to_le_bytes());b.extend_from_slice(&2u16.to_le_bytes());b.extend_from_slice(&16u16.to_le_bytes());b.extend_from_slice(b"data");b.extend_from_slice(&(n as u32).to_le_bytes());b.resize(44+n,0);b
 }
 use base64::{Engine as _,engine::general_purpose::STANDARD};
 let valid=pcm(8);assert!(validate_pcm_wave(&valid).is_ok());
 let mut corrupt=valid.clone();corrupt[40]^=2;assert!(validate_pcm_wave(&corrupt).is_err());
 let mut trailing=valid.clone();trailing.push(0);assert!(validate_pcm_wave(&trailing).is_err());
 let mut rate=valid.clone();rate[24]=0;assert!(validate_pcm_wave(&rate).is_err());
 assert!(validate_pcm_wave(&pcm(MAX_ATTACHMENT_BYTES)).is_err());
 let attachment=|name:&str,mime:&str,b:&[u8]| PromptAttachment::Audio{name:name.into(),mime:mime.into(),data_base64:STANDARD.encode(b)};
 assert!(attachment("../Voice.wav","audio/wav",&valid).validate().is_err());
 assert!(attachment("Voice.wav","audio/mp3",&valid).validate().is_err());
 assert!(attachment("Voice.wav","audio/wav",b"not a wave").validate().is_err());
 let mut p=profile();p.args=vec!["--prompt-audio".into()];let mut m=SessionManager::new();let id="wav-budget";
 m.open_new(id.into(),p.review().unwrap(),vec![],true,|_|None).unwrap();wait(&m,id,|s|s.phase==SessionPhase::Ready);
 let long=pcm(1_500_000);let a=attachment("Audio.wav","audio/wav",&long);assert!(a.validate().is_ok());
 assert!(m.send_with_attachments(id,"audio-proof".into(),"Over limit".into(),vec![a.clone(),a],true).is_err());
 assert!(m.status(id).unwrap().completed_turn.is_none());close(&mut m,id);
}

#[test]
fn actual_predispatch_and_provider_cancellation_preserve_history_queue_and_epoch(){
 use litshop_plugins::{acp::{AcpSessionSetup,AcpEvent},turn_transcript::TurnTranscriptStore,turn_telemetry::TurnOutcome};
 use std::sync::{Arc,Mutex,Condvar,mpsc,atomic::{AtomicBool,Ordering}};
 // An explicit fixture guard pauses the worker at the real prompt
 // authority check. No OS, provider or config is mocked; the compiled
 // ACP peer rejects any prohibited marker that crosses the wire.
 let armed=Arc::new(AtomicBool::new(false));
 let release=Arc::new((Mutex::new(false),Condvar::new()));
 let (entered_tx,entered_rx)=mpsc::sync_channel::<()>(1);
 let a=armed.clone();let r=release.clone();
 let setup=AcpSessionSetup::default().with_session_authority_guard(move||{
  if thread::current().name()==Some("lit-acp-conversation")&&a.swap(false,Ordering::AcqRel){
   entered_tx.send(()).unwrap();
   let (lock,ready)=&*r;let state=lock.lock().unwrap();
   let (state,timeout)=ready.wait_timeout_while(state,Duration::from_secs(8),|released|!*released).unwrap();
   return *state&&!timeout.timed_out();
  }
  true
 });
 let root=tempfile::tempdir().unwrap();let mut profile=profile();profile.args=vec!["--cancel-dispatch-proof".into()];
 let mut m=SessionManager::new();let id=uuid::Uuid::new_v4().to_string();let scope=QueueScope::default();
 m.open_new_with_setup(id.clone(),profile.review().unwrap(),vec![],setup,true,|_|None).unwrap();
 wait(&m,&id,|s|s.phase==SessionPhase::Ready);m.configure_queue(&id,&root.path().join("queues"),scope.clone()).unwrap();
 let epoch=m.status(&id).unwrap().session_epoch;
 let arm=||{*release.0.lock().unwrap()=false;armed.store(true,Ordering::Release);};
 let unblock=||{*release.0.lock().unwrap()=true;release.1.notify_all();};
 let assert_unsent=|m:&SessionManager,turn:u64,prompt:&str,visible:&str|{
  let saved=m.last_turn(&id).unwrap();assert_eq!(saved.turn,turn);assert_eq!(saved.user_text,prompt);
  assert!(saved.result.text.is_empty());assert_eq!(saved.result.stop_reason,"cancelled_before_dispatch");
  let store=TurnTranscriptStore::device_existing().unwrap().unwrap();let actual=store.read(&epoch,turn).unwrap();
  let terminal=actual.terminal.unwrap();assert_eq!(terminal.outcome,TurnOutcome::CancelledBeforeDispatch);assert!(terminal.assistant_text.is_empty());
  assert_eq!(actual.start.user_text,visible);assert!(!m.status(&id).unwrap().transcript_persist_failed);
 };
 // Deterministic local cancellation while the real worker is preparing
 // the outbound prompt, before writer admission.
 arm();let first=m.send(&id,"never-dispatch-owner".into(),true).unwrap();
 entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();m.cancel(&id,first).unwrap();unblock();
 complete(&m,&id,first);assert_unsent(&m,first,"never-dispatch-owner","never-dispatch-owner");
 assert!(m.queue_status(&id).unwrap().paused);
 // A later real prompt is the peer's first prompt. Queue a second
 // owner-approved input against its actual completion boundary.
 let normal=m.send(&id,"ordinary-proof".into(),true).unwrap();m.resume_queue(&id,true).unwrap();
 let queued=m.enqueue_after(&id,normal,"never-dispatch-queued".into(),"Queued reviewed text".into(),true).unwrap();
 complete(&m,&id,normal);assert_eq!(m.last_turn(&id).unwrap().result.text,"COUNT:1:ordinary-proof");
 arm();let q=m.dispatch_queued_after(&id,normal,&scope).unwrap().unwrap();assert_eq!(q.entry_id,queued.id);
 entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();m.cancel(&id,q.turn).unwrap();unblock();
 complete(&m,&id,q.turn);assert_unsent(&m,q.turn,"never-dispatch-queued","Queued reviewed text");
 let status=m.queue_status(&id).unwrap();assert!(status.paused);assert!(status.entries.is_empty(),"Terminal claims must leave the active queue display");
 // The active queue projection deliberately hides stopped/completed rows.
 // Read the real durable receipt for the exact claim and epoch, not a
 // fabricated terminal or mere absence of a pending row.
 let disk:serde_json::Value=serde_json::from_reader(std::fs::File::open(root.path().join("queues").join(&id).join("queue.json")).unwrap()).unwrap();
 assert_eq!(disk["paused"],true);assert_eq!(disk["owner"]["session_epoch"],epoch);
 let entries=disk["entries"].as_array().unwrap();let matching:Vec<_>=entries.iter().filter(|e|e["id"].as_str()==Some(queued.id.as_str())).collect();
 assert_eq!(matching.len(),1);assert_eq!(matching[0]["owner"]["session_epoch"],epoch);
 assert_eq!(serde_json::from_value::<QueueEntryState>(matching[0]["state"].clone()).unwrap(),QueueEntryState::Stopped{turn:q.turn});
 assert!(m.dispatch_queued_after(&id,q.turn,&scope).unwrap().is_none());
 // Actual active protocol cancellation after the peer proves receipt
 // with its initial output; no inference from elapsed time.
 let actual=m.send(&id,"active-cancel-proof".into(),true).unwrap();
 let deadline=Instant::now()+Duration::from_secs(10);
 loop{let ready=m.drain_updates(&id).unwrap().into_iter().any(|u|u.turn==Some(actual)&&matches!(u.event,AcpEvent::AgentText{text} if text=="COUNT:2:active-cancel-proof "));
  if ready{break;}assert!(Instant::now()<deadline,"Actual ACP peer did not acknowledge prompt");thread::sleep(Duration::from_millis(5));}
 assert!(m.cancel(&id,q.turn).is_err(),"Stale cancelled turn cannot cancel the next epoch/turn");
 m.cancel(&id,actual).unwrap();complete(&m,&id,actual);
 let result=m.last_turn(&id).unwrap();assert_eq!(result.result.stop_reason,"cancelled");assert_eq!(result.result.text,"COUNT:2:active-cancel-proof ");
 assert_eq!(TurnTranscriptStore::device_existing().unwrap().unwrap().read(&epoch,actual).unwrap().terminal.unwrap().outcome,TurnOutcome::Cancelled);
 let later=m.send(&id,"after-proof".into(),true).unwrap();complete(&m,&id,later);assert_eq!(m.last_turn(&id).unwrap().result.text,"COUNT:3:after-proof");
 // Closing while another admitted prompt is unsent preserves its exact
 // local terminal and does not reopen or dispatch the cancelled command.
 arm();let closing=m.send(&id,"never-dispatch-close".into(),true).unwrap();
 entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();m.close(&id).unwrap();unblock();
 wait(&m,&id,|s|s.phase==SessionPhase::Closed);assert_unsent(&m,closing,"never-dispatch-close","never-dispatch-close");
 let until=Instant::now()+Duration::from_secs(5);while !m.worker_reaped(&id,&epoch){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(5));}
 m.forget_closed(&id).unwrap();
}
