//! Actual native stdio daemon -> sole StudyRunner -> offline synthetic ACP.
//! No commercial login, external tools, browser or network.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_core::Library;
use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};
use litshop_research::{study_project::{StudyProject,StudyAgentRole},study_scheduler::{StudyStore,TaskSpec,TaskStatus}};
use litshop_rpc::{client::{Client,SpawnOptions},application_request::Method,application_response::Result as Reply,frame::Direction,*};
use std::{collections::BTreeMap,path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::{Duration,Instant},process::{Command,Stdio}};
fn daemon()->PathBuf{env!("CARGO_BIN_EXE_litshopd").into()}
struct Fixture{_temp:tempfile::TempDir,library:PathBuf,root:PathBuf,config:PathBuf,project_id:String,generation:u64,task_id:String,task_revision:u64}
fn fixture()->Result<Fixture>{let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;let library=root.join("library");drop(Library::open(&library)?);let config=root.join("config/litshop");std::fs::create_dir_all(&config)?;
    let mut registry=AgentRegistry::load(&config.join("agent-profiles.json"))?;let mut profile=AgentProfile::new("Native synthetic ACP".into(),daemon().canonicalize()?)?;profile.args=vec!["--synthetic-acp-peer-v1".into()];profile.timeout_seconds=10;registry.insert(profile.clone())?;registry.save(&config.join("agent-profiles.json"))?;
    let project=StudyProject::create(&root.join("studies"),&library,"Native owner fixture","")?;let p=project.snapshot()?;let p=project.declare_agent(p.generation,StudyAgentRole::Coordinator,"Coordinator",&profile.id,&profile.name)?;
    let control=project.root().join("schedule");std::fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Native owner fixture","")?;let task_id=store.add_task(TaskSpec{title:"Terminal fixture".into(),prompt:"Synthetic historical authored input".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
    let before=store.snapshot()?.tasks[0].revision;let claim=store.claim_ready(1,&BTreeMap::from([(task_id.clone(),before)]))?.remove(0);store.mark_running(&task_id,&claim.run_id)?;store.finish(&task_id,&claim.run_id,TaskStatus::Succeeded,"Synthetic retained result")?;let task_revision=store.snapshot()?.tasks[0].revision;drop(store);
    Ok(Fixture{_temp:temp,library,root:project.root().to_owned(),config,project_id:p.id,generation:p.generation,task_id,task_revision})}
#[test]
fn native_scoped_rules_read_uses_exact_current_sole_runner_and_no_provider()->Result<()>{
    use litshop_research::owner_rule_policy::OwnerRuleEditReview;
    use litshop_plugins::execution_result_guard::ResultGuard;
    struct RulesHost;
    impl HostBridge for RulesHost{
        fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_owner_rules_read:true,..Default::default()}}
        fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    }
    let f=fixture()?;let guard=ResultGuard::default();let registry=f.config.join("agent-profiles.json");
    let project=StudyProject::open(&f.root,&f.library)?;let snapshot=project.snapshot()?;
    let store=StudyStore::open(&f.root.join("schedule"))?;
    OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,None,vec!["Research scoped rule".into()],&guard)?.approve_project(&store,true,&guard)?;
    OwnerRuleEditReview::prepare_project(&registry,&project,&snapshot,&store,Some(&f.task_id),vec!["Task scoped rule".into()],&guard)?.approve_project(&store,true,&guard)?;
    drop(store);let path=f.config.join("study-owner-rules.sqlite3");let before=std::fs::read(&path)?;
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"test-native-read-rules"),Box::new(RulesHost),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    assert!(c.capabilities().native_owner_rules_read);
    let research=NativeOwnerRuleScope{owner_session:c.capabilities().native_research_session.clone(),level:NativeOwnerRuleLevel::Research as i32,
        project_id:Some(f.project_id.clone()),project_generation:Some(f.generation),task_id:None,task_revision:None};
    let project_rows=c.native_owner_rules_read(research.clone())?;assert_eq!(project_rows.rules,vec!["Research scoped rule"]);assert_eq!(project_rows.saved_revision,1);
    let task=NativeOwnerRuleScope{level:NativeOwnerRuleLevel::Task as i32,task_id:Some(f.task_id.clone()),task_revision:Some(f.task_revision),..research.clone()};
    let task_rows=c.native_owner_rules_read(task.clone())?;assert_eq!(task_rows.rules,vec!["Task scoped rule"]);assert_eq!(task_rows.saved_revision,1);
    assert!(c.native_owner_rules_read(NativeOwnerRuleScope{task_revision:Some(f.task_revision+1),..task.clone()}).is_err());
    assert!(c.native_owner_rules_read(NativeOwnerRuleScope{project_generation:Some(f.generation+1),..research}).is_err());
    assert_eq!(std::fs::read(&path)?,before);c.stop();
    let store=StudyStore::open(&f.root.join("schedule"))?;assert!(store.coordinator_progress()?.is_none());assert_eq!(store.snapshot()?.tasks[0].revision,f.task_revision);
    Ok(())
}

struct Host{approve:Arc<AtomicBool>,reviews:Arc<AtomicUsize>}
impl HostBridge for Host{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_owner_rules_read:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_research_action(&mut self,review:&ReviewNativeResearchAction)->bool{self.reviews.fetch_add(1,Ordering::AcqRel);assert_eq!(review.request_sha256.len(),64);assert_eq!(review.review_sha256.len(),64);if review.operation==NativeResearchOperation::Start as i32{assert!(review.launch.as_ref().is_some_and(|l|!l.os_contained&&l.working_directory.is_none()));}self.approve.load(Ordering::Acquire)}
}
fn scope(f:&Fixture,c:&Client,manual:bool)->NativeResearchScope{NativeResearchScope{owner_session:c.capabilities().native_research_session.clone(),project_id:f.project_id.clone(),project_generation:f.generation,target:if manual{NativeResearchTarget::Manual as i32}else{NativeResearchTarget::Main as i32},task_id:manual.then(||f.task_id.clone()),task_revision:manual.then_some(f.task_revision)}}
fn ctl(v:&NativeResearchStatus,op:NativeResearchOperation,text:Option<String>,profile:Option<NativeIndependentProfileRef>,workflow:Option<NativeResearchWorkflow>)->NativeResearchControlRequest{NativeResearchControlRequest{scope:v.scope.clone(),view_id:v.view_id.clone(),expected_revision:v.revision,session_epoch:v.session_epoch.clone(),active_turn:v.active_turn,operation:op as i32,text,profile,workflow}}
fn selected(p:&NativeResearchProfiles)->NativeIndependentProfileRef{let v=&p.profiles[0];NativeIndependentProfileRef{list_id:p.list_id.clone(),selection_id:v.selection_id.clone(),expected_profile_revision:v.profile_revision}}
fn wait(c:&mut Client,scope:&NativeResearchScope,ready:impl Fn(&NativeResearchStatus)->bool)->Result<NativeResearchStatus>{let until=Instant::now()+Duration::from_secs(20);loop{let v=c.native_research_status(scope.clone())?;if ready(&v){return Ok(v)}if Instant::now()>=until{anyhow::bail!("Actual native research fixture unavailable")};std::thread::sleep(Duration::from_millis(25));}}
#[test]
fn native_research_owner_one_writer_review_main_and_manual_actual_actors()->Result<()>{
    let f=fixture()?;let approve=Arc::new(AtomicBool::new(false));let reviews=Arc::new(AtomicUsize::new(0));
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native-research-fixture"),Box::new(Host{approve:approve.clone(),reviews:reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    assert!(c.capabilities().native_research_owner&&!c.capabilities().agent_runtime_bridge);let main=scope(&f,&c,false);let manual=scope(&f,&c,true);
    assert!(StudyStore::open(&f.root.join("schedule")).is_err(),"No duplicate scheduler writer");
    let list=c.native_research_profiles(main.clone())?;let v=c.native_research_status(main.clone())?;assert!(v.can_start);
    let start=ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow::default()));assert!(c.native_research_control(start.clone()).is_err());assert!(c.native_research_control(start).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
    approve.store(true,Ordering::Release);let list=c.native_research_profiles(main.clone())?;let v=c.native_research_status(main.clone())?;let start=c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow::default())))?;let epoch=start.session_epoch.context("Main epoch missing")?;
    let v=wait(&mut c,&main,|x|x.can_send)?;assert_eq!(v.session_epoch.as_deref(),Some(epoch.as_str()));assert!(!v.can_start);
    // Same actual Coordinator progress revision, not the unrelated scheduler
    // or manual chat revision. Reading saved Rules neither writes a catalog
    // nor consumes the exact issued Send view or rebuilds its active prompt.
    let rule_scope=NativeOwnerRuleScope{owner_session:c.capabilities().native_research_session.clone(),level:NativeOwnerRuleLevel::Task as i32,
        project_id:Some(f.project_id.clone()),project_generation:Some(f.generation),task_id:v.conversation_id.clone(),task_revision:Some(v.revision)};
    let rules=c.native_owner_rules_read(rule_scope)?;assert_eq!(rules.saved_revision,0);assert!(rules.rules.is_empty());
    assert!(!f.config.join("study-owner-rules.sqlite3").exists());

    let sent=c.native_research_control(ctl(&v,NativeResearchOperation::Send,Some("Synthetic main message".into()),None,None))?;assert!(sent.admitted_turn.is_some()&&sent.history_pending&&!sent.history_persisted);
    let v=wait(&mut c,&main,|x|x.can_stop)?;c.native_research_control(ctl(&v,NativeResearchOperation::Stop,None,None,None))?;let _v=wait(&mut c,&main,|x|x.can_send)?;
    let list=c.native_research_profiles(manual.clone())?;let v=c.native_research_status(manual.clone())?;assert!(v.can_start);let started=c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),None))?;
    let v=wait(&mut c,&manual,|x|x.can_send)?;assert!(!v.can_reclaim,"Coordinator without reviewed reclaim workflow must not accept reclaim");assert_eq!(v.session_epoch,started.session_epoch);let sent=c.native_research_control(ctl(&v,NativeResearchOperation::Send,Some("Synthetic manual persisted".into()),None,None))?;assert!(sent.admitted_turn.is_some()&&sent.history_persisted);
    let done=wait(&mut c,&manual,|x|x.can_send&&x.history_message_count>=2)?;let history=c.native_research_history(NativeResearchHistoryRequest{scope:Some(manual.clone()),conversation_id:done.conversation_id.clone().unwrap(),expected_revision:done.history_revision.unwrap(),cursor:None,limit:8})?.history.unwrap();assert!(history.chunks.iter().any(|v|v.text.contains("Synthetic manual persisted")));assert!(done.preview_text.is_none());
    let mut wrong=manual.clone();wrong.task_revision=Some(f.task_revision+1);assert!(c.native_research_history(NativeResearchHistoryRequest{scope:Some(wrong),conversation_id:done.conversation_id.unwrap(),expected_revision:done.history_revision.unwrap(),cursor:None,limit:8}).is_err());
    let v=c.native_research_status(manual.clone())?;let previous_epoch=v.session_epoch.clone();let previous_conversation=v.conversation_id.clone().unwrap();let previous_history_revision=v.history_revision.unwrap();c.native_research_control(ctl(&v,NativeResearchOperation::Close,None,None,None))?;let ended=wait(&mut c,&manual,|x|x.worker_reaped)?;assert!(ended.can_start);
    // Reopen the exact historical source, but never replay an old actor's
    // authority: a fresh view forged with the former epoch must not reach review.
    let list=c.native_research_profiles(manual.clone())?;let v=c.native_research_status(manual.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),None))?;
    let reopened=wait(&mut c,&manual,|x|x.can_send)?;assert_ne!(reopened.session_epoch,previous_epoch);
    let observed=reviews.load(Ordering::Acquire);let mut stale=ctl(&reopened,NativeResearchOperation::Send,Some("must not enter history".into()),None,None);stale.session_epoch=previous_epoch;assert!(c.native_research_control(stale).is_err());assert_eq!(reviews.load(Ordering::Acquire),observed);
    let v=c.native_research_status(manual.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Send,Some("New epoch-only message".into()),None,None))?;
    let latest=wait(&mut c,&manual,|x|x.can_send&&x.history_message_count>=4)?;
    assert!(c.native_research_history(NativeResearchHistoryRequest{scope:Some(manual.clone()),conversation_id:previous_conversation,expected_revision:previous_history_revision,cursor:None,limit:8}).is_err());
    let page=c.native_research_history(NativeResearchHistoryRequest{scope:Some(manual.clone()),conversation_id:latest.conversation_id.clone().unwrap(),expected_revision:latest.history_revision.unwrap(),cursor:None,limit:8})?.history.unwrap();assert!(page.chunks.iter().any(|x|x.text.contains("New epoch-only message")));assert!(!page.chunks.iter().any(|x|x.text.contains("must not enter history")));
    let v=c.native_research_status(manual.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Close,None,None,None))?;wait(&mut c,&manual,|x|x.worker_reaped)?;
    let v=c.native_research_status(main.clone())?;assert_eq!(v.session_epoch.as_deref(),Some(epoch.as_str()));c.native_research_control(ctl(&v,NativeResearchOperation::Close,None,None,None))?;wait(&mut c,&main,|x|x.worker_reaped)?;c.stop();
    let store=StudyStore::open(&f.root.join("schedule"))?;assert_eq!(store.snapshot()?.tasks[0].revision,f.task_revision);assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Succeeded);Ok(())
}
#[test]
fn research_owner_startup_or_claim_alone_does_not_open_writer()->Result<()>{
    let f=fixture()?;for (startup,claim) in [(false,true),(true,false)]{let mut command=Command::new(daemon());command.arg("--library").arg(&f.library);if startup{command.arg("--native-research-root").arg(&f.root).arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(&f.project_id).arg("--native-research-project-generation").arg(f.generation.to_string());}let mut child=command.env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();let mut exchange=|id,method|->Result<Reply>{write_frame(&mut input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))})?;let frame=read_frame(&mut output)?.context("missing response")?;let Some(Direction::ApplicationResponse(r))=frame.direction else{panic!("Unexpected reverse review")};assert_eq!(r.request_id,id);r.result.context("Missing RPC result")};
        let Reply::Capabilities(v)=exchange(1,Method::Initialize(Initialize{protocol_version:1,client_name:"forged native research claim".into(),host:Some(HostCapabilities{native_research_review:claim,native_graph_review:true,native_resident_review:true,native_resident_original_editor:true,native_task_replacement_review:true,..Default::default()})}))? else{panic!("Capabilities missing")};assert!(!v.native_research_owner&&!v.native_graph_control&&!v.native_resident_verification&&!v.native_resident_original_selection&&!v.native_task_replacement&&v.native_research_session.is_empty());assert!(StudyStore::open(&f.root.join("schedule")).is_ok());for (id,method) in [(2,Method::NativeResearchProfiles(NativeResearchProfilesRequest{scope:None})),(3,Method::NativeResearchStatus(NativeResearchStatusRequest{scope:None})),(4,Method::NativeResearchHistory(NativeResearchHistoryRequest::default())),(5,Method::NativeResearchControl(NativeResearchControlRequest::default()))]{assert!(matches!(exchange(id,method)?,Reply::Error(e) if e.code==-32150),"Native capability gate must deny before parsing or reverse review");}for (id,method) in [(6,Method::NativeGraphView(NativeGraphViewRequest::default())),(7,Method::NativeGraphControl(NativeGraphControlRequest::default()))]{assert!(matches!(exchange(id,method)?,Reply::Error(e) if e.code==-32160));}for (id,method) in [(8,Method::NativeResidentView(NativeResidentViewRequest::default())),(9,Method::NativeResidentControl(NativeResidentControlRequest::default())),(10,Method::NativeResidentOriginalList(NativeResidentOriginalListRequest::default())),(11,Method::NativeResidentOriginalOpen(NativeResidentOriginalOpenRequest::default()))]{assert!(matches!(exchange(id,method)?,Reply::Error(e) if e.code==-32164));}assert!(matches!(exchange(12,Method::NativeTaskReplacement(NativeTaskReplacementRequest::default()))?,Reply::Error(e) if e.code==-32168));drop(exchange);drop(input);assert!(child.wait()?.success());}
    Ok(())
}

#[test]
fn forged_native_research_reverse_decision_never_launches_coordinator()->Result<()>{
    let f=fixture()?;let mut child=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-research-root").arg(&f.root).arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(&f.project_id).arg("--native-research-project-generation").arg(f.generation.to_string()).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
    fn send(w:&mut impl std::io::Write,id:u64,m:Method)->Result<()>{write_frame(w,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(m)}))})}
    fn response(r:&mut impl std::io::Read,id:u64)->Result<Reply>{let frame=read_frame(r)?.context("Missing reply")?;let Some(Direction::ApplicationResponse(v))=frame.direction else{panic!("Unexpected reverse review")};assert_eq!(v.request_id,id);v.result.context("Missing result")}
    send(&mut input,1,Method::Initialize(Initialize{protocol_version:1,client_name:"native exact review proof".into(),host:Some(HostCapabilities{native_research_review:true,..Default::default()})}))?;
    let Reply::Capabilities(c)=response(&mut output,1)? else{panic!("Missing capabilities")};assert!(c.native_research_owner);
    let scope=NativeResearchScope{owner_session:c.native_research_session,project_id:f.project_id.clone(),project_generation:f.generation,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
    send(&mut input,2,Method::NativeResearchProfiles(NativeResearchProfilesRequest{scope:Some(scope.clone())}))?;let Reply::NativeResearchProfiles(list)=response(&mut output,2)? else{panic!("Missing profile choices")};
    send(&mut input,3,Method::NativeResearchStatus(NativeResearchStatusRequest{scope:Some(scope)}))?;let Reply::NativeResearchStatus(v)=response(&mut output,3)? else{panic!("Missing status")};
    let req=ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow::default()));send(&mut input,4,Method::NativeResearchControl(req.clone()))?;
    let frame=read_frame(&mut output)?.context("Missing review")?;let Some(Direction::HostRequest(h))=frame.direction else{panic!("Missing Host direction")};let Some(host_request::Method::ReviewNativeResearchAction(v))=h.method else{panic!("Missing exact Research review")};
    write_frame(&mut input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:h.request_id,result:Some(host_response::Result::NativeResearchActionDecision(NativeResearchActionDecision{review_id:v.review_id,request_sha256:"0".repeat(64),review_sha256:v.review_sha256,approved:true}))}))})?;
    assert!(matches!(response(&mut output,4)?,Reply::Error(e) if e.code==-32152));send(&mut input,5,Method::NativeResearchControl(req))?;assert!(matches!(response(&mut output,5)?,Reply::Error(_)));drop(input);assert!(child.wait()?.success());
    let store=StudyStore::open(&f.root.join("schedule"))?;assert!(store.coordinator_progress()?.is_none());Ok(())
}

fn reclaim_fixture()->Result<Fixture>{
    use litshop_plugins::agent_profiles::{ResearchAccess,ResearchTransport};
    let mut f=fixture()?;let peer=f._temp.path().join("reclaim.py");std::fs::write(&peer,r#"import json,sys
ext='litshop.researchTools'
def emit(v):print(json.dumps({'jsonrpc':'2.0',**v}),flush=True)
def reply(r,v):emit({'id':r['id'],'result':v})
def call(turn,n,name,args):
 emit({'id':1000+n,'method':'_litshop/research/call','params':{'sessionId':'reclaim-peer','turnId':turn,'callId':'reclaim-'+str(n),'name':name,'arguments':args}});r=json.loads(sys.stdin.readline());assert r['id']==1000+n and 'result' in r,r;return r['result']['value']
for line in sys.stdin:
 r=json.loads(line);m=r['method'];p=r.get('params',{})
 if m=='initialize':reply(r,{'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'systemPrompt':{}},'_meta':{ext:{'version':1}}}})
 elif m=='session/new':assert ext in p['_meta'];reply(r,{'sessionId':'reclaim-peer'})
 elif m=='session/prompt':
  t=p['_meta'][ext]['turnId'];call(t,1,'load',{'name':'list_task_reclaims'});call(t,2,'load',{'name':'decide_task_reclaim'});page=call(t,3,'list_task_reclaims',{'after':0,'limit':8});assert len(page['requests'])==1,page;i=page['requests'][0];out=call(t,4,'decide_task_reclaim',{'request_id':i['request_id'],'expected_request_revision':i['request_revision'],'expected_main_revision':page['main_revision'],'approved':True,'reason':'Synthetic exact decision'});assert out['status']=='approved' and not out['dispatched'],out;reply(r,{'stopReason':'end_turn'})
 elif m=='session/cancel':pass
 elif m=='session/close':break
 else:raise AssertionError(m)
"#)?;
    let mut reg=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;let mut profile=AgentProfile::new("Reclaim fixture Coordinator".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;profile.args=vec![peer.to_str().unwrap().into()];profile.research_access=ResearchAccess::ReadWrite;profile.research_transport=ResearchTransport::Native;profile.research_tools=Some(std::collections::BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));profile.timeout_seconds=10;reg.insert(profile.clone())?;reg.save(&f.config.join("agent-profiles.json"))?;
    let project=StudyProject::open(&f.root,&f.library)?;let p=project.snapshot()?;let p=project.declare_agent(p.generation,StudyAgentRole::Coordinator,"Reclaim fixture Coordinator",&profile.id,&profile.name)?;f.generation=p.generation;Ok(f)
}
#[test]
fn native_research_manual_reclaim_only_actual_coordinator_decision_creates_pending_task()->Result<()>{
    let f=reclaim_fixture()?;
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native-reclaim-fixture"),Box::new(Host{approve:Arc::new(AtomicBool::new(true)),reviews:Arc::new(AtomicUsize::new(0))}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    let main=scope(&f,&c,false);let manual=scope(&f,&c,true);
    let mut list=c.native_research_profiles(main.clone())?;list.profiles.retain(|v|v.name=="Reclaim fixture Coordinator");assert_eq!(list.profiles.len(),1);
    let v=c.native_research_status(main.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;wait(&mut c,&main,|x|x.can_send)?;
    let mut list=c.native_research_profiles(manual.clone())?;list.profiles.retain(|v|v.name=="Native synthetic ACP");assert_eq!(list.profiles.len(),1);let v=c.native_research_status(manual.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),None))?;
    let v=wait(&mut c,&manual,|x|x.can_reclaim)?;let receipt=c.native_research_control(ctl(&v,NativeResearchOperation::Reclaim,Some("Review terminal evidence".into()),None,None))?;assert!(receipt.reclaim_id.is_some()&&receipt.admitted_turn.is_none());
    let done=wait(&mut c,&manual,|x|x.reclaim_state==NativeResearchReclaimState::Consumed as i32&&x.worker_reaped)?;assert_eq!(done.reclaim_id,receipt.reclaim_id);assert!(!done.can_start&&!done.can_send);
    let v=wait(&mut c,&main,|x|x.can_send)?;c.native_research_control(ctl(&v,NativeResearchOperation::Close,None,None,None))?;wait(&mut c,&main,|x|x.worker_reaped)?;c.stop();
    let store=StudyStore::open(&f.root.join("schedule"))?;let t=&store.snapshot()?.tasks[0];assert_eq!(t.status,TaskStatus::Pending);assert!(t.active_run.is_none());assert_eq!(store.dashboard()?.timelines[&f.task_id].attempt_count,1);Ok(())
}

/// A real provider process on both owner lanes. The marker records only the
/// synthetic child PID and observed login attempts, never model credentials.
fn process_fixture(f:&mut Fixture,needs_auth:bool)->Result<PathBuf>{
    let marker=f._temp.path().join("provider-events.txt");let peer=f._temp.path().join("process-peer.py");
    std::fs::write(&peer,r#"import json,os,sys,time
marker=sys.argv[1];needs_auth=sys.argv[2]=='auth'
def log(v):
 with open(marker,'a') as f: f.write(v+'\n');f.flush()
def reply(r,v): print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':v}),flush=True)
log(str(os.getpid()))
for line in sys.stdin:
 r=json.loads(line);m=r['method']
 if m=='initialize': reply(r,{'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'systemPrompt':{}}},'authMethods':[{'id':'fixture','name':'Fixture login','type':'agent'}] if needs_auth else []})
 elif m=='session/new':
  if needs_auth: print(json.dumps({'jsonrpc':'2.0','id':r['id'],'error':{'code':-32000,'message':'Synthetic authentication required'}}),flush=True)
  else: reply(r,{'sessionId':'peer-'+str(os.getpid())})
 elif m=='authenticate': log('unexpected auth');raise AssertionError('login must not be automatically attempted')
 elif m=='session/prompt':
  log('turn '+str(os.getpid())); time.sleep(30)
 elif m=='session/cancel': pass
 elif m=='session/close': break
 else: raise AssertionError(m)
"#)?;
    let mut registry=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;let mut profile=AgentProfile::new("Process fixture ACP".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;profile.args=vec![peer.to_str().unwrap().into(),marker.to_str().unwrap().into(),if needs_auth{"auth".into()}else{"ready".into()}];profile.timeout_seconds=10;registry.insert(profile.clone())?;registry.save(&f.config.join("agent-profiles.json"))?;
    let project=StudyProject::open(&f.root,&f.library)?;let p=project.snapshot()?;let p=project.declare_agent(p.generation,StudyAgentRole::Coordinator,"Process fixture ACP",&profile.id,&profile.name)?;f.generation=p.generation;Ok(marker)
}
fn start_process_actor(c:&mut Client,s:&NativeResearchScope)->Result<String>{
    let mut list=c.native_research_profiles(s.clone())?;list.profiles.retain(|v|v.name=="Process fixture ACP");assert_eq!(list.profiles.len(),1);let v=c.native_research_status(s.clone())?;
    c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&list)),(s.target==NativeResearchTarget::Main as i32).then(NativeResearchWorkflow::default)))?.session_epoch.context("Actual actor epoch absent")
}
#[test]
#[cfg(target_os="linux")]
fn native_research_eof_reaps_both_live_actors_before_scheduler_unlock()->Result<()>{
    let mut f=fixture()?;let marker=process_fixture(&mut f,false)?;
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native owner EOF fixture"),Box::new(Host{approve:Arc::new(AtomicBool::new(true)),reviews:Arc::new(AtomicUsize::new(0))}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    let main=scope(&f,&c,false);let manual=scope(&f,&c,true);start_process_actor(&mut c,&main)?;wait(&mut c,&main,|v|v.can_send)?;start_process_actor(&mut c,&manual)?;wait(&mut c,&manual,|v|v.can_send)?;
    for scope in [&main,&manual]{let v=c.native_research_status(scope.clone())?;c.native_research_control(ctl(&v,NativeResearchOperation::Send,Some("Synthetic in-flight shutdown".into()),None,None))?;wait(&mut c,scope,|v|v.can_stop)?;}
    let deadline=Instant::now()+Duration::from_secs(5);
    let pids=loop{let log=std::fs::read_to_string(&marker)?;if log.lines().filter(|v|v.starts_with("turn ")).count()==2{break log.lines().filter_map(|v|v.parse::<u32>().ok()).collect::<Vec<_>>()};assert!(Instant::now()<deadline,"Both actual turns must enter the peer");std::thread::sleep(Duration::from_millis(25));};assert_eq!(pids.len(),2);assert_ne!(pids[0],pids[1]);
    let alive=||pids.iter().any(|p|PathBuf::from(format!("/proc/{p}")).exists());assert!(alive());assert!(StudyStore::open(&f.root.join("schedule")).is_err());
    // Drop the native stream while both provider turns are active. If the
    // scheduler lease becomes available at ANY sampled point, both exact
    // direct children must already be gone (not merely Closing in the UI).
    let shutdown=std::thread::spawn(move||c.stop());let deadline=Instant::now()+Duration::from_secs(20);
    while !shutdown.is_finished(){if let Ok(store)=StudyStore::open(&f.root.join("schedule")){assert!(!alive(),"Sole scheduler writer released while provider actor still alive");drop(store);}assert!(Instant::now()<deadline,"Native owner shutdown exceeded its fixture bound");std::thread::sleep(Duration::from_millis(20));}
    shutdown.join().expect("Native owner stop panicked");assert!(!alive(),"Native EOF left an actual provider process alive");let _store=StudyStore::open(&f.root.join("schedule"))?;Ok(())
}
#[test]
fn native_research_auth_required_never_performs_unreviewed_login()->Result<()>{
    let mut f=fixture()?;let marker=process_fixture(&mut f,true)?;
    let reviews=Arc::new(AtomicUsize::new(0));let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native owner auth fixture"),Box::new(Host{approve:Arc::new(AtomicBool::new(true)),reviews:reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    let main=scope(&f,&c,false);let manual=scope(&f,&c,true);
    for scope in [&main,&manual]{start_process_actor(&mut c,scope)?;let v=wait(&mut c,scope,|v|v.worker_reaped)?;assert!(!v.can_send&&!v.can_stop);assert!(v.can_start);assert_eq!(v.phase,IndependentAgentPhase::Failed as i32);assert_eq!(v.connection_failure,NativeResearchConnectionFailure::AuthenticationDeclined as i32);}
    assert_eq!(reviews.load(Ordering::Acquire),2);let marker=std::fs::read_to_string(marker)?;assert_eq!(marker.lines().filter(|v|v.parse::<u32>().is_ok()).count(),2);assert!(!marker.contains("unexpected auth"));c.stop();Ok(())
}

#[test]
fn native_research_mismatched_startup_identity_cannot_recover_other_project()->Result<()>{
    let f=fixture()?;let control=f.root.join("schedule");let mut store=StudyStore::open(&control)?;
    let abandoned=store.add_task(TaskSpec{title:"Abandoned source evidence".into(),prompt:"Synthetic recovery guard".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
    let revision=store.snapshot()?.tasks.iter().find(|t|t.id==abandoned).unwrap().revision;let claim=store.claim_ready(1,&BTreeMap::from([(abandoned.clone(),revision)]))?.remove(0);store.mark_running(&abandoned,&claim.run_id)?;assert!(store.snapshot()?.tasks.iter().any(|t|t.id==abandoned&&t.status==TaskStatus::Running));drop(store);
    let journal=control.join("study-scheduler.sqlite3");let before=std::fs::read(&journal)?;
    for (wrong_id,wrong_generation) in [(uuid::Uuid::new_v4().to_string(),f.generation),(f.project_id.clone(),f.generation+1)]{
        let result=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-research-root").arg(&f.root).arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(wrong_id).arg("--native-research-project-generation").arg(wrong_generation.to_string()).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).output()?;
        assert!(!result.status.success()&&result.stdout.is_empty(),"Mismatched startup identity must fail before handshake/writer recovery");assert_eq!(std::fs::read(&journal)?,before,"Mismatched startup must preserve exact scheduler bytes before legitimate recovery");
    }
    // Only opening the real selected project with the legitimate local writer
    // is allowed to apply the usual interrupted-attempt recovery transaction.
    let store=StudyStore::open(&control)?;assert_eq!(store.snapshot()?.tasks.iter().find(|t|t.id==abandoned).unwrap().status,TaskStatus::Interrupted);Ok(())
}

/// Exercise the *same compiled daemon* through the actual generated VS Code
/// TypeScript client. Keep temporary canonical project/library/config roots
/// alive until Node's framed stdio test finishes. No dependency build/relink.
#[test]
#[ignore = "requires explicitly prepared compiled VS Code native Research test entry"]
fn native_research_vscode_cross_language()->Result<()>{
    let entry=PathBuf::from(std::env::var_os("LITSHOP_TEST_VSCODE_NATIVE_RESEARCH_ENTRY").context("Actual VS Code test entry required")?).canonicalize()?;
    for (reclaim,graph) in [(false,0),(true,0),(false,1),(false,2)]{let f=if reclaim{reclaim_fixture()?}else if graph==1{graph_roles(fixture()?)?.0}else if graph==2{graph_fixture()?}else{fixture()?};
        let status=Command::new("node").arg("--test").arg("--test-name-pattern=actual native research daemon").arg(&entry)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_DAEMON",daemon()).env("LITSHOP_TEST_NATIVE_RESEARCH_LIBRARY",&f.library)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_BASE",f.root.parent().unwrap()).env("LITSHOP_TEST_NATIVE_RESEARCH_ROOT",&f.root)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_CONFIG",&f.config).env("LITSHOP_TEST_NATIVE_RESEARCH_PROJECT",&f.project_id)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_GENERATION",f.generation.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_TASK",&f.task_id)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_TASK_REVISION",f.task_revision.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_RECLAIM",if reclaim{"1"}else{"0"}).env("LITSHOP_TEST_NATIVE_RESEARCH_GRAPH",graph.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_RESIDENT","0").env("LITSHOP_TEST_NATIVE_RESEARCH_ORIGINAL","0").env("LITSHOP_TEST_NATIVE_RESEARCH_RESERVATION_REBIND","0").status()?;
        assert!(status.success(),"Actual VS Code native Research client fixture failed");
        let store=StudyStore::open(&f.root.join("schedule"))?;
        if graph==1{let project=StudyProject::open(&f.root,&f.library)?;let p=project.snapshot()?;let scope=store.graph_control_scope(&project,&p)?.context("Expected actual revoked GraphControl receipt")?;assert!(scope.policy.is_none()&&!store.graph_control_scope_active(&project,&p)?);}
        if graph==2{let project=StudyProject::open(&f.root,&f.library)?;let p=project.snapshot()?;let guard=litshop_plugins::execution_result_guard::ResultGuard::default();let proposals=store.graph_proposals(&project,&p,0,8,&guard,&||true)?;
            assert_eq!(proposals.len(),1);assert!(matches!(proposals[0].state,litshop_research::study_scheduler::GraphProposalState::Applied{graph_revision:1,pins_complete:true,..}));
            let tasks=store.snapshot()?.tasks.into_iter().filter(|t|t.title.starts_with("Graph ")).collect::<Vec<_>>();assert_eq!(tasks.len(),2);assert!(tasks.iter().all(|t|t.status==TaskStatus::Pending&&t.active_run.is_none()&&store.task_graph_pin(&t.id).unwrap().unwrap().graph.revision==1));}
        if reclaim{assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Pending);assert_eq!(store.dashboard()?.timelines[&f.task_id].attempt_count,1);}
        else{assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Succeeded);assert_eq!(store.snapshot()?.tasks[0].revision,f.task_revision);}
    }
    // Actual resident verification transport through the same compiled
    // native TypeScript client and exact protobuf daemon, not a framed mock.
    // Mode 5 directly submits the retained plaintext range. Mode 6 first
    // opens the actual owner-issued disposable Markdown source, then submits
    // the exact editor-style selection proof at a nonzero UTF-8 offset.
    for (original_mode,rebind_mode) in [(false,false),(true,false),(false,true)]{
    let (f,source,quote,reference)=resident_fixture_with_original_markdown(original_mode)?;
    let Some(native_resident_claim_source::Locator::Plaintext(locator))=source.locator.as_ref()else{panic!("Exact fixture plaintext locator")};
    let manifest=litshop_core::LibraryReader::open(&f.library)?.load(&source.unit_id)?;
    let attachment=manifest.attachments.iter().find(|a|a.id==source.attachment_id).context("Exact retained fixture attachment")?;
    let status=Command::new("node").arg("--test").arg("--test-name-pattern=actual native research daemon").arg(&entry)
        .env("LITSHOP_TEST_NATIVE_RESEARCH_DAEMON",daemon()).env("LITSHOP_TEST_NATIVE_RESEARCH_LIBRARY",&f.library)
        .env("LITSHOP_TEST_NATIVE_RESEARCH_BASE",f.root.parent().unwrap()).env("LITSHOP_TEST_NATIVE_RESEARCH_ROOT",&f.root)
        .env("LITSHOP_TEST_NATIVE_RESEARCH_CONFIG",&f.config).env("LITSHOP_TEST_NATIVE_RESEARCH_PROJECT",&f.project_id)
        .env("LITSHOP_TEST_NATIVE_RESEARCH_GENERATION",f.generation.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_TASK",&f.task_id)
        .env("LITSHOP_TEST_NATIVE_RESEARCH_TASK_REVISION",f.task_revision.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_RECLAIM","0")
        .env("LITSHOP_TEST_NATIVE_RESEARCH_GRAPH","0").env("LITSHOP_TEST_NATIVE_RESEARCH_RESIDENT","1")
        .env("LITSHOP_TEST_NATIVE_RESEARCH_ORIGINAL",if original_mode{"1"}else{"0"})
        .env("LITSHOP_TEST_NATIVE_RESEARCH_RESERVATION_REBIND",if rebind_mode{"1"}else{"0"})
        .env("LITSHOP_TEST_NATIVE_RESIDENT_SOURCE_BYTE_OFFSET",locator.byte_offset.to_string())
        .env("LITSHOP_TEST_NATIVE_RESIDENT_UTF8_BOM_BYTES",if original_mode{"3"}else{"0"})
        .env("LITSHOP_TEST_NATIVE_RESIDENT_ORIGINAL_BYTE_LENGTH",attachment.size.to_string())
        .env("LITSHOP_TEST_NATIVE_RESIDENT_ORIGINAL_KIND",if original_mode{"markdown"}else{"plaintext"})
        .env("LITSHOP_TEST_NATIVE_RESIDENT_REFERENCE",&reference).env("LITSHOP_TEST_NATIVE_RESIDENT_UNIT",&source.unit_id)
        .env("LITSHOP_TEST_NATIVE_RESIDENT_UNIT_REVISION",source.unit_revision.to_string()).env("LITSHOP_TEST_NATIVE_RESIDENT_ATTACHMENT",&source.attachment_id)
        .env("LITSHOP_TEST_NATIVE_RESIDENT_ATTACHMENT_VERSION",source.attachment_version.to_string()).env("LITSHOP_TEST_NATIVE_RESIDENT_ATTACHMENT_SHA256",&source.attachment_sha256)
        .env("LITSHOP_TEST_NATIVE_RESIDENT_QUOTE",&quote).status()?;
    assert!(status.success(),"Actual VS Code native resident fixture failed");
    let store=StudyStore::open(&f.root.join("schedule"))?;let board=store.snapshot()?;
    let original=board.tasks.iter().find(|t|t.id==f.task_id).context("Original terminal task")?;
    assert_eq!(original.status,TaskStatus::Succeeded);assert_eq!(original.revision,f.task_revision);assert!(board.tasks.iter().all(|t|t.active_run.is_none()));
    let progress=store.coordinator_progress()?.context("Actual Coordinator journal")?;
    let reservation=progress.resident_reservation.context("Actual durable reservation")?;
    let resident=progress.resident_verifier.context("Actual resident binding")?;
    assert_eq!(reservation.task_id,resident.task_id);
    if rebind_mode{assert!(reservation.sequence>reservation.origin_sequence,"Actual Node actor-only rebind journal missing");}
    assert_eq!(board.tasks.iter().filter(|t|t.title=="Verify evidence").count(),1);assert!(board.tasks.iter().any(|t|t.id==resident.task_id&&t.title=="Verify evidence"));
    let project=StudyProject::open(&f.root,&f.library)?;let runner=litshop_research::study_runner::StudyRunner::new(store,2)?;
    let records=runner.native_claim_history(&project,0,16)?;
    let assessed=records.iter().find(|r|r.request.reference_id==reference&&r.request.claim=="Measurement reported was 42."&&r.grade()==litshop_research::claim_assessment::ClaimGrade::Supported&&r.request.approval_actor.task_id==resident.task_id).context("Actual Node supported claim receipt missing")?;
    let litshop_research::claim_assessment::ClaimSource::Plaintext{selection}= &assessed.request.source else{panic!("Actual claim must retain plaintext source locator")};
    assert_eq!(selection.offset,locator.byte_offset);
    assert_eq!(selection.length,locator.byte_length);
    // The actual native source copy is private and revocable, not an opened
    // authoritative unit. The daemon has finished/reaped before this check.
    if original_mode{
        assert!(!std::fs::read_dir(&f.config)?.filter_map(|e|e.ok()).any(|e|e.file_name().to_string_lossy().starts_with("resident-display-")),"Owner-issued display copy not revoked");
    }
    runner.shutdown_blocking()?;
    }
    Ok(())
}

// Same private owner lane; local registered roles, no added execution grant.
fn graph_roles(mut f:Fixture)->Result<(Fixture,Vec<litshop_research::study_project::StudyAgentBinding>)>{
    let registry=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;let child=registry.profiles.iter().find(|p|p.name=="Native synthetic ACP").context("Synthetic child profile")?;
    let project=StudyProject::open(&f.root,&f.library)?;let mut snapshot=project.snapshot()?;
    for (role,name) in [(StudyAgentRole::Researcher,"Graph Researcher"),(StudyAgentRole::Executor,"Graph Executor")]{snapshot=project.declare_agent(snapshot.generation,role,name,&child.id,&child.name)?;}
    f.generation=snapshot.generation;let roles=snapshot.agent_bindings.iter().filter(|b|matches!(b.role,StudyAgentRole::Researcher|StudyAgentRole::Executor)).cloned().collect();Ok((f,roles))
}
fn graph_fixture()->Result<Fixture>{
    use litshop_plugins::agent_profiles::{ResearchAccess,ResearchTransport};use litshop_research::study_scheduler::TaskAgentChoice;
    let (mut f,roles)=graph_roles(fixture()?)?;let peer=f._temp.path().join("graph.py");
    std::fs::write(&peer,r#"import json,sys
ext='litshop.researchTools';session='native-graph-peer';n=800
loaded=False
def emit(v):print(json.dumps({'jsonrpc':'2.0',**v}),flush=True)
def call(turn,name,args):
 global n
 n+=1;emit({'id':n,'method':'_litshop/research/call','params':{'sessionId':session,'turnId':turn,'callId':'graph-'+str(n),'name':name,'arguments':args}});r=json.loads(sys.stdin.readline());assert r['id']==n and 'result' in r,r;return r['result']['value']
for line in sys.stdin:
 r=json.loads(line);m=r['method'];p=r.get('params',{})
 if m=='initialize':v={'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'systemPrompt':{}},'_meta':{ext:{'version':1}}}}
 elif m=='session/new':assert ext in p['_meta'];v={'sessionId':session}
 elif m=='session/prompt':
  turn=p['_meta'][ext]['turnId'];prompt=p['prompt'][-1]['text']
  if not loaded:
   for name in ('read_coordinator_progress','propose_prompt_graph'):call(turn,'load',{'name':name})
   loaded=True
  current=call(turn,'read_coordinator_progress',{});tasks={t['title']:t['id'] for t in current['tasks']};a=tasks['Graph source'];b=tasks['Graph target']
  if prompt=='Propose graph':
   edits=[{'operation':'include_task','task_id':a},{'operation':'include_task','task_id':b},{'operation':'declare_output','task_id':a,'port_id':'plan_ready','kind':'experiment_plan'},{'operation':'declare_input','task_id':b,'slot_id':'plan_input','kind':'experiment_plan'},{'operation':'link','source_task':a,'output_port':'plan_ready','target_task':b,'input_slot':'plan_input'}];base=0
  elif prompt=='Configure auto':
   edits=[{'operation':'set_task_rules','task_id':a,'rules':['Actual scoped graph rule']}];base=1
  else:raise AssertionError(prompt)
  out=call(turn,'propose_prompt_graph',{'expected_main_revision':current['main_revision'],'request':{'base_revision':base,'edits':edits,'pin_task_ids':[]}})
  assert out['status']==('pending_owner_review' if base==0 else 'applied'),out;v={'stopReason':'end_turn'}
 elif m=='session/cancel':continue
 elif m=='session/close':break
 else:raise AssertionError(m)
 emit({'id':r['id'],'result':v})
"#)?;
    let mut registry=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;let mut coordinator=AgentProfile::new("Graph fixture Coordinator".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;coordinator.args=vec![peer.to_str().unwrap().into()];coordinator.timeout_seconds=10;coordinator.research_access=ResearchAccess::ReadWrite;coordinator.research_transport=ResearchTransport::Native;coordinator.research_tools=Some(std::collections::BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));registry.insert(coordinator.clone())?;registry.save(&f.config.join("agent-profiles.json"))?;
    let project=StudyProject::open(&f.root,&f.library)?;let snapshot=project.snapshot()?;let snapshot=project.declare_agent(snapshot.generation,StudyAgentRole::Coordinator,"Graph Coordinator",&coordinator.id,&coordinator.name)?;f.generation=snapshot.generation;
    let mut store=StudyStore::open(&f.root.join("schedule"))?;let source=store.add_task(TaskSpec{title:"Graph source".into(),prompt:"Synthetic graph source".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;let target=store.add_task(TaskSpec{title:"Graph target".into(),prompt:"Synthetic graph target".into(),dependencies:vec![source.clone()],parent_id:None,prompt_config:None})?;
    for (id,role) in [(source,StudyAgentRole::Researcher),(target,StudyAgentRole::Executor)]{let b=roles.iter().find(|b|b.role==role).unwrap();let profile=registry.profiles.iter().find(|p|p.id==b.profile_id).unwrap();let rev=store.snapshot()?.tasks.iter().find(|t|t.id==id).unwrap().revision;store.assign_agent(&id,rev,TaskAgentChoice{profile_id:b.profile_id.clone(),profile_revision:profile.revision,binding:Some((b.id.clone(),b.revision))})?;}
    drop(store);Ok(f)
}
struct GraphHost{approve:Arc<AtomicBool>,graph_reviews:Arc<AtomicUsize>}
impl HostBridge for GraphHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_graph_review:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_research_action(&mut self,_:&ReviewNativeResearchAction)->bool{true}
    fn review_native_graph_action(&mut self,v:&ReviewNativeGraphAction)->bool{assert_eq!(v.review_sha256.len(),64);assert_eq!(v.request_sha256.len(),64);assert!(v.preview.is_some());self.graph_reviews.fetch_add(1,Ordering::AcqRel);self.approve.load(Ordering::Acquire)}
}
fn graph_view(c:&mut Client,s:&NativeResearchScope,rev:Option<u64>)->Result<NativeGraphView>{c.native_graph_view(NativeGraphViewRequest{scope:Some(s.clone()),proposal_after:0,proposal_limit:16,graph_revision:rev})}
fn graph_ctl(v:&NativeGraphView,action:native_graph_control_request::Action)->NativeGraphControlRequest{NativeGraphControlRequest{scope:v.scope.clone(),view_id:v.view_id.clone(),action:Some(action)}}
#[test]
fn actual_native_graph_control_owner_proposal_pin_scope_revoke_and_reopen()->Result<()>{
    use native_graph_control_request::Action as A;use native_graph_control_result::Outcome as O;
    let f=graph_fixture()?;let approve=Arc::new(AtomicBool::new(false));let reviews=Arc::new(AtomicUsize::new(0));let connect=||Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native graph owner actual"),Box::new(GraphHost{approve:approve.clone(),graph_reviews:reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation);
    let mut c=connect()?;assert!(c.capabilities().native_graph_control);let main=scope(&f,&c,false);
    let manual=scope(&f,&c,true);assert!(graph_view(&mut c,&manual,None).is_err());let v=graph_view(&mut c,&main,None)?;assert_eq!(v.latest_revision,0);assert!(v.scope_state.is_none()&&v.proposals.is_empty());
    let mut list=c.native_research_profiles(main.clone())?;list.profiles.retain(|p|p.name=="Graph fixture Coordinator");assert_eq!(list.profiles.len(),1);let status=c.native_research_status(main.clone())?;
    c.native_research_control(ctl(&status,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;let status=wait(&mut c,&main,|x|x.can_send)?;
    c.native_research_control(ctl(&status,NativeResearchOperation::Send,Some("Propose graph".into()),None,None))?;wait(&mut c,&main,|x|x.can_send)?;
    let v=graph_view(&mut c,&main,None)?;assert_eq!(v.latest_revision,0);let proposal=v.proposals.last().context("Actual pending graph proposal")?.clone();assert_eq!(proposal.state,NativeGraphProposalState::Pending as i32);assert_eq!(proposal.edits.len(),5);assert_eq!(v.task_labels.len(),2);
    let decide=A::ProposalDecision(NativeGraphProposalDecision{proposal_id:proposal.proposal_id.clone(),expected_proposal_revision:proposal.revision,apply:true});let request=graph_ctl(&v,decide.clone());assert!(c.native_graph_control(request.clone()).is_err());assert!(c.native_graph_control(request).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
    approve.store(true,Ordering::Release);let v=graph_view(&mut c,&main,None)?;let result=c.native_graph_control(graph_ctl(&v,decide))?.outcome.unwrap();let O::Proposal(result)=result else{panic!("Typed graph outcome missing")};assert_eq!(result.state,NativeGraphProposalState::Applied as i32);assert_eq!(result.graph_revision,Some(1));assert!(result.pinned_task_ids.is_empty());assert_eq!(result.graph_digest.as_deref(),Some(proposal.draft_digest.as_str()));
    let v=graph_view(&mut c,&main,Some(1))?;let graph=v.graph.as_ref().unwrap();assert_eq!(graph.tasks.len(),2);assert_eq!(graph.links.len(),1);
    let pins=graph.tasks.iter().map(|t|NativeGraphPinTask{task_id:t.task_id.clone(),expected_task_revision:t.task_revision}).collect::<Vec<_>>();let action=A::PinTasks(NativeGraphPinTasks{graph_revision:1,items:pins.clone()});let O::Pins(receipt)=c.native_graph_control(graph_ctl(&v,action))?.outcome.unwrap() else{panic!("Typed graph pins missing")};assert!(receipt.items.iter().all(|p|p.changed&&p.graph_revision==1));assert_eq!(receipt.items.len(),2);
    let v=graph_view(&mut c,&main,Some(1))?;let prior=reviews.load(Ordering::Acquire);assert!(c.native_graph_control(graph_ctl(&v,A::PinTasks(NativeGraphPinTasks{graph_revision:1,items:pins}))).is_err());assert_eq!(reviews.load(Ordering::Acquire),prior,"Stale task revision denied before reverse review");
    let v=graph_view(&mut c,&main,None)?;let coordinator=v.role_choices.iter().find(|r|r.name.as_deref()==Some("Graph Coordinator")).unwrap().selection_id.clone().unwrap();let children=v.role_choices.iter().filter(|r|matches!(ResearchRole::try_from(r.role),Ok(ResearchRole::Researcher|ResearchRole::Executor))).filter_map(|r|r.selection_id.clone()).collect::<Vec<_>>();assert_eq!(children.len(),2);
    let O::ScopeState(active)=c.native_graph_control(graph_ctl(&v,A::SetScope(NativeGraphSetScope{expected_scope_revision:None,coordinator_selection_id:coordinator,child_selection_ids:children,topology:true,task_rules:true,role_template:true,max_pins:2})))?.outcome.unwrap() else{panic!("Typed graph scope missing")};assert!(active.active&&active.policy.is_some());
    let status=c.native_research_status(main.clone())?;c.native_research_control(ctl(&status,NativeResearchOperation::Send,Some("Configure auto".into()),None,None))?;wait(&mut c,&main,|x|x.can_send)?;
    let v=graph_view(&mut c,&main,Some(2))?;assert_eq!(v.latest_revision,2);assert!(v.scope_state.as_ref().unwrap().active);assert!(v.proposals.iter().any(|p|p.auto_scope_revision==Some(active.revision)&&p.applied_graph_revision==Some(2)));
    assert!(v.graph.unwrap().tasks.iter().all(|t|t.saved_graph_revision==Some(1)),"New revision does not silently replace explicit pins");
    let s=c.native_research_status(main.clone())?;c.native_research_control(ctl(&s,NativeResearchOperation::Close,None,None,None))?;wait(&mut c,&main,|x|x.worker_reaped)?;c.stop();
    let mut c=connect()?;let main=scope(&f,&c,false);let v=graph_view(&mut c,&main,None)?;let saved=v.scope_state.as_ref().unwrap();assert!(saved.policy.is_some()&&!saved.active&&saved.revision==active.revision,"Saved scope replay never activates live authority");
    let O::ScopeState(revoked)=c.native_graph_control(graph_ctl(&v,A::RevokeScope(NativeGraphRevokeScope{expected_scope_revision:active.revision})))?.outcome.unwrap() else{panic!("Typed revoke missing")};assert!(!revoked.active&&revoked.policy.is_none());c.stop();
    let store=StudyStore::open(&f.root.join("schedule"))?;let project=StudyProject::open(&f.root,&f.library)?;let snapshot=project.snapshot()?;assert!(store.graph_control_scope(&project,&snapshot)?.unwrap().policy.is_none());assert!(store.snapshot()?.tasks.iter().filter(|t|t.title.starts_with("Graph ")).all(|t|t.status==TaskStatus::Pending&&t.active_run.is_none()&&store.task_graph_pin(&t.id).unwrap().unwrap().graph.revision==1));Ok(())
}

#[test]
fn forged_graph_reverse_and_superseded_view_cannot_activate_scope()->Result<()>{
    use native_graph_control_request::Action as A;
    let (f,_)=graph_roles(fixture()?)?;
    let mut child=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-research-root").arg(&f.root).arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(&f.project_id).arg("--native-research-project-generation").arg(f.generation.to_string()).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
    fn send(w:&mut impl std::io::Write,id:u64,method:Method)->Result<()>{write_frame(w,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))})}
    fn response(r:&mut impl std::io::Read,id:u64)->Result<Reply>{let v=read_frame(r)?.context("Graph response missing")?;let Some(Direction::ApplicationResponse(v))=v.direction else{panic!("Unexpected reverse review")};assert_eq!(v.request_id,id);v.result.context("Graph result missing")}
    send(&mut input,1,Method::Initialize(Initialize{protocol_version:1,client_name:"forged graph review fixture".into(),host:Some(HostCapabilities{native_research_review:true,native_graph_review:true,..Default::default()})}))?;let Reply::Capabilities(c)=response(&mut output,1)? else{panic!("Native graph capability missing")};assert!(c.native_graph_control);
    let scope=NativeResearchScope{owner_session:c.native_research_session,project_id:f.project_id.clone(),project_generation:f.generation,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
    let read=NativeGraphViewRequest{scope:Some(scope),proposal_after:0,proposal_limit:8,graph_revision:None};
    send(&mut input,2,Method::NativeGraphView(read.clone()))?;let Reply::NativeGraphView(old)=response(&mut output,2)? else{panic!("Graph view absent")};
    send(&mut input,3,Method::NativeGraphView(read))?;let Reply::NativeGraphView(current)=response(&mut output,3)? else{panic!("Current graph view absent")};
    let action=|v:&NativeGraphView|A::SetScope(NativeGraphSetScope{expected_scope_revision:None,coordinator_selection_id:v.role_choices.iter().find(|r|r.role==ResearchRole::Coordinator as i32).unwrap().selection_id.clone().unwrap(),child_selection_ids:vec![v.role_choices.iter().find(|r|r.role==ResearchRole::Researcher as i32).unwrap().selection_id.clone().unwrap()],topology:true,task_rules:true,role_template:false,max_pins:1});
    send(&mut input,4,Method::NativeGraphControl(graph_ctl(&old,action(&old))))?;assert!(matches!(response(&mut output,4)?,Reply::Error(e) if e.code==-32161));
    // Stale consumed the witness. Refresh to obtain actual one-use state.
    let read=NativeGraphViewRequest{scope:current.scope.clone(),proposal_after:0,proposal_limit:8,graph_revision:None};send(&mut input,5,Method::NativeGraphView(read))?;let Reply::NativeGraphView(v)=response(&mut output,5)? else{panic!("Fresh graph view absent")};let req=graph_ctl(&v,action(&v));send(&mut input,6,Method::NativeGraphControl(req.clone()))?;
    let frame=read_frame(&mut output)?.context("Reverse graph review missing")?;let Some(Direction::HostRequest(r))=frame.direction else{panic!("Missing graph Host request")};let Some(host_request::Method::ReviewNativeGraphAction(challenge))=r.method else{panic!("Wrong graph reverse operation")};
    write_frame(&mut input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:r.request_id,result:Some(host_response::Result::NativeGraphActionDecision(NativeGraphActionDecision{review_id:challenge.review_id,request_sha256:challenge.request_sha256,review_sha256:"0".repeat(64),approved:true}))}))})?;
    assert!(matches!(response(&mut output,6)?,Reply::Error(e) if e.code==-32162));send(&mut input,7,Method::NativeGraphControl(req))?;assert!(matches!(response(&mut output,7)?,Reply::Error(e) if e.code==-32161));drop(input);assert!(child.wait()?.success());
    let store=StudyStore::open(&f.root.join("schedule"))?;let project=StudyProject::open(&f.root,&f.library)?;let p=project.snapshot()?;assert!(store.graph_control_scope(&project,&p)?.is_none());Ok(())
}

/// Actual scheduled ACP signal, not a fabricated journal or RPC peer. The
/// ordinary progress client must project two original enqueue events once each.
#[test]
fn actual_board_signal_rpc_pages_native_fanout_without_payload_or_writer()->Result<()>{
    use litshop_plugins::{agent_profiles::{ResearchAccess,ResearchTransport},execution_result_guard::ResultGuard};
    use litshop_research::{lifecycle_tools::LifecycleLease,prompt_framework::{PromptGraphRegistry,TaskContract,TaskLink,TaskSlot,SignalPort,SignalSchema,SignalKind},study_runner::StudyRunner,study_scheduler::TaskAgentChoice};
    use std::os::unix::fs::{PermissionsExt,DirBuilderExt};
    let temp=tempfile::tempdir()?;
    let root=temp.path().canonicalize()?;
    let library=root.join("library");drop(Library::open(&library)?);
    let base=root.join("projects");let project=StudyProject::create(&base,&library,"Board signal fixture","")?;
    let peer=root.join("reviewed-signal-peer");
    std::fs::write(&peer,include_bytes!("../../litshop-research/tests/fixtures/owned_signal_agent.py"))?;
    std::fs::set_permissions(&peer,std::fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Owned signal fixture".into(),peer)?;
    profile.timeout_seconds=10;profile.research_access=ResearchAccess::Read;profile.research_transport=ResearchTransport::Native;
    profile.args=vec!["native".into(),"plan_ready".into()];
    let registry_path=root.join("profiles.json");let mut registry=AgentRegistry::default();registry.insert(profile)?;registry.save(&registry_path)?;
    let profile=AgentRegistry::load(&registry_path)?.profiles[0].clone();
    let mut p=project.snapshot()?;
    for (role,name) in [(StudyAgentRole::Coordinator,"Coordinate"),(StudyAgentRole::Researcher,"Research"),(StudyAgentRole::Executor,"Execute")]{
        p=project.declare_agent(p.generation,role,name,&profile.id,&profile.name)?;
    }
    let coord=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();
    let src=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Researcher).unwrap();
    let dst=p.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Executor).unwrap();
    let control=project.root().join("schedule");std::fs::DirBuilder::new().mode(0o700).create(&control)?;
    let mut store=StudyStore::create(&control,"Board signals","Verify actual enqueue paging")?;
    let spec=|title:&str,prompt:&str,dependencies|TaskSpec{title:title.into(),prompt:prompt.into(),dependencies,parent_id:None,prompt_config:None};
    let source=store.add_task(spec("Signal source","Emit frozen plan",vec![]))?;
    let target_a=store.add_task(spec("Signal target A","Consume plan A",vec![source.clone()]))?;
    let target_b=store.add_task(spec("Signal target B","Consume plan B",vec![source.clone()]))?;
    for (id,role) in [(&source,src),(&target_a,dst),(&target_b,dst)]{
        let revision=store.snapshot()?.tasks.iter().find(|t|&t.id==id).unwrap().revision;
        store.assign_agent(id,revision,TaskAgentChoice{profile_id:profile.id.clone(),profile_revision:profile.revision,binding:Some((role.id.clone(),role.revision))})?;
    }
    let schema=SignalSchema::handoff(SignalKind::ExperimentPlan);
    let contract=|id:&str,role:&litshop_research::study_project::StudyAgentBinding,is_source:bool|->Result<TaskContract>{
        Ok(TaskContract{task_id:uuid::Uuid::parse_str(id)?,task_revision:store.snapshot()?.tasks.iter().find(|t|t.id==id).unwrap().revision,role:role.role,
            binding_id:uuid::Uuid::parse_str(&role.id)?,binding_revision:role.revision,
            inputs:if is_source{vec![]}else{vec![TaskSlot{id:"experiment_plan".into(),schema:schema.clone()}]},
            outputs:if is_source{vec![SignalPort{id:"plan_ready".into(),schema:schema.clone()}]}else{vec![]},
            rules:Default::default(),coordinator_rules:vec![],role_prompt_override:None})
    };
    let contracts=vec![contract(&source,src,true)?,contract(&target_a,dst,false)?,contract(&target_b,dst,false)?];
    let links=[&target_a,&target_b].into_iter().map(|id|Ok(TaskLink{source_task:uuid::Uuid::parse_str(&source)?,output_port:"plan_ready".into(),
        target_task:uuid::Uuid::parse_str(id)?,input_slot:"experiment_plan".into()})).collect::<Result<Vec<_>>>()?;
    let guard=ResultGuard::default();
    let reviewed=PromptGraphRegistry::prepare(&project,&p,&store,&coord.id,contracts,links,&guard)?;
    let graph=PromptGraphRegistry::commit(&project,&p,&store,reviewed,true,&guard,&||true)?;
    let frozen=PromptGraphRegistry::load_task(&project,&p,&store,graph.revision,&source,&guard)?;
    let mut runner=StudyRunner::new(store,2)?;
    let reviewed=runner.review(&source,profile.review()?)?.with_agent_role(project.clone(),src.clone(),registry_path)?
        .with_prompt_binding(frozen)?.with_lifecycle(project.clone(),vec![])?;
    let reviewed=runner.review_pending_handoffs(reviewed)?;
    let attempt=runner.approve_with_lifecycle(reviewed,None,true,|binding|LifecycleLease::new(binding,
        &litshop_plugins::lifecycle_wire::TOOLS.iter().map(|s|s.to_string()).collect(),|_,_|Ok(None)))?;
    let deadline=Instant::now()+Duration::from_secs(20);
    while runner.active_count()>0{runner.poll()?;assert!(Instant::now()<deadline,"Actual ACP signal peer deadline");std::thread::sleep(Duration::from_millis(10));}
    let before=runner.snapshot()?;
    assert_eq!(before.tasks.iter().find(|t|t.id==source).unwrap().status,TaskStatus::Succeeded);
    let original=runner.handoff_history(&project,&p,&source,0,32,&||true)?;
    assert_eq!(original.records.len(),2);
    let mut opts=SpawnOptions::new(daemon(),library,"actual board signal read-only");opts.research_base=Some(base);
    let mut client=Client::connect(opts)?;
    assert!(client.capabilities().research_board_signals&&!client.capabilities().native_graph_control&&!client.capabilities().mutation);
    let scope=client.open_research_progress(p.id.clone(),p.generation)?.scope.context("Exact held board progress")?;
    let first=client.read_board_signals(scope.clone(),0,1)?;
    assert_eq!(first.rows.len(),1);assert_eq!(first.high_water_sequence,before.revision);
    let cursor=first.next_after_sequence.context("Second original signal")?;
    let second=client.read_board_signals(scope.clone(),cursor,1)?;
    assert_eq!(second.rows.len(),1);assert!(second.next_after_sequence.is_none());
    let mut ids=std::collections::BTreeSet::new();let mut targets=std::collections::BTreeSet::new();
    for row in first.rows.iter().chain(&second.rows){
        let expected=original.records.iter().find(|r|r.record.id==row.event_id).context("Exact original event")?;
        let original_route=expected.record.route.as_ref().context("Original frozen signal route")?;
        assert!(ids.insert(row.event_id.clone()));assert!(row.detail.is_none());
        let from=row.source.as_ref().context("Board source")?;let to=row.target.as_ref().context("Board target")?;
        assert_eq!(from.participant_id,source);assert_eq!(from.attempt_id.as_deref(),Some(attempt.as_str()));targets.insert(to.participant_id.clone());
        let route=row.route.as_ref().context("Board route")?;
        assert_eq!(route.graph_revision,graph.revision);assert_eq!(route.output_port,"plan_ready");assert_eq!(route.input_slot,"experiment_plan");
        assert_eq!(route.origin_protocol,ResearchSignalProtocol::Native as i32);assert_eq!(route.schema_kind,ResearchSignalKind::ExperimentPlan as i32);
        assert_eq!(route.source_turn,original_route.origin.turn);assert_eq!(row.summary,"Actual frozen plan");
    }
    assert_eq!(targets,std::collections::BTreeSet::from([target_a.clone(),target_b.clone()]));
    let mut forged=scope.clone();forged.project_id=uuid::Uuid::new_v4().to_string();
    assert!(client.read_board_signals(forged,0,1).is_err());
    client.release_research_progress(scope.clone())?;
    assert!(client.read_board_signals(scope,0,1).is_err());
    client.stop();
    assert_eq!(runner.snapshot()?,before,"Ordinary board RPC cannot mutate or recover the live writer");
    runner.shutdown_blocking()?;
    Ok(())
}

/// Real local Coordinator delegates one standalone Verifier. No DOI in this
/// synthetic library, so approving Crossref proves the exact source-worker
/// edge without issuing a network query.
fn resident_fixture()->Result<(Fixture,NativeResidentClaimSource,String,String)>{
    resident_fixture_with_original_markdown(false)
}
fn resident_fixture_with_original_markdown(markdown:bool)->Result<(Fixture,NativeResidentClaimSource,String,String)>{
    use litshop_plugins::agent_profiles::{ResearchAccess,ResearchTransport};
    use litshop_core::Metadata;
    let mut f=fixture()?;let peer=f._temp.path().join("resident.py");
    std::fs::write(&peer,r#"import json,sys
ext='litshop.researchTools';session='resident-rpc-peer';n=1500
def emit(v):print(json.dumps({'jsonrpc':'2.0',**v}),flush=True)
def call(turn,name,args):
 global n
 n+=1;emit({'id':n,'method':'_litshop/research/call','params':{'sessionId':session,'turnId':turn,'callId':'resident-'+str(n),'name':name,'arguments':args}});r=json.loads(sys.stdin.readline());assert r['id']==n and 'result' in r,r;return r['result']['value']
for line in sys.stdin:
 r=json.loads(line);m=r['method'];p=r.get('params',{})
 if m=='initialize':v={'protocolVersion':1,'agentCapabilities':{'sessionCapabilities':{'systemPrompt':{}},'_meta':{ext:{'version':1}}},'authMethods':[]}
 elif m=='session/new':assert p.get('mcpServers',[])==[];v={'sessionId':session}
 elif m=='session/prompt':
  prompt=p['prompt'][-1]['text']
  if sys.argv[1]=='main':
   turn=p['_meta'][ext]['turnId']
   for name in ('read_coordinator_progress','delegate_study_task'):call(turn,'load',{'name':name})
   current=call(turn,'read_coordinator_progress',{});candidate=next(c for c in current['candidates'] if c['role']=='verifier')
   d=call(turn,'delegate_study_task',{'expected_schedule_revision':current['schedule_revision'],'title':'Verify evidence','prompt':'Inspect bibliographic evidence','dependencies':[],'candidate_id':candidate['candidate_id'],'intent':'resident_verifier'})
   assert d['status']=='pending' and d['dispatched'] is False and d['intent']=='resident_verifier',d
   answer='Dedicated verifier reserved'
  elif 'Assess only the following claim' in prompt:
   data=json.loads(prompt.splitlines()[-1]);assert data['original_excerpt']=='The synthetic measurement was 42.',data
   answer=json.dumps({'claim_id':data['claim_id'],'grade':'supported','reason':'Exact excerpt states measurement.'})
  else:
   assert 'Bibliographic verification work items' in prompt and 'official_source' in prompt,prompt
   answer='No official source; this bibliography remains unverifiable.'
  emit({'method':'session/update','params':{'sessionId':session,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':answer}}}})
  v={'stopReason':'end_turn'}
 elif m=='session/cancel':continue
 elif m=='session/close':break
 else:raise AssertionError(m)
 emit({'id':r['id'],'result':v})
"#)?;
    let mut library=Library::open(&f.library)?;
    let unit=library.create_with_metadata("No DOI fixture",Metadata{creators:vec!["Fixture Author".into()],date:Some("2024".into()),publication:Some("Synthetic Journal".into()),..Default::default()})?;
    let quote="The synthetic measurement was 42.".to_owned();
    // Repeated quote, BOM, CJK, emoji and CRLF prevent a successful proof
    // from relying on first substring, byte/UTF-16 equality or normalized EOL.
    let (original,bytes,offset)=if markdown{
        let prefix=format!("\u{feff}# 原始证据 🧪\r\n{quote}\r\n选中这一次：");
        (f._temp.path().join("excerpt.md"),format!("{prefix}{quote}\r\n末尾").into_bytes(),prefix.len() as u64)
    }else{(f._temp.path().join("excerpt.txt"),quote.as_bytes().to_vec(),0)};
    std::fs::write(&original,&bytes)?;library.add_attachment(&unit,&original)?;
    let manifest=library.load(&unit)?;let a=&manifest.attachments[0];
    assert_eq!(a.size,bytes.len() as u64);assert_eq!(&bytes[offset as usize..offset as usize+quote.len()],quote.as_bytes());
    let source=NativeResidentClaimSource{unit_id:unit,unit_revision:manifest.revision,attachment_id:a.id.clone(),attachment_version:a.version,attachment_sha256:a.sha256.clone(),locator:Some(native_resident_claim_source::Locator::Plaintext(NativeResidentClaimPlaintext{byte_offset:offset,byte_length:quote.len() as u32}))};
    let project=StudyProject::open(&f.root,&f.library)?;let mut p=project.link(project.snapshot()?.generation,litshop_research::study_project::LiteratureSnapshot::from_manifest(&manifest)?)?;
    let reference=p.references.iter().find(|r|r.current().is_some_and(|v|v.literature.unit_id==manifest.id)).unwrap().id.clone();
    let mut registry=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;let python=PathBuf::from("/usr/bin/python3").canonicalize()?;
    for (role,mode) in [(StudyAgentRole::Coordinator,"main"),(StudyAgentRole::Verifier,"verifier")]{
        let mut profile=AgentProfile::new(format!("Resident fixture {role:?}"),python.clone())?;profile.args=vec![peer.to_str().unwrap().into(),mode.into()];profile.timeout_seconds=15;profile.research_transport=ResearchTransport::Native;
        profile.research_access=if role==StudyAgentRole::Coordinator{ResearchAccess::ReadWrite}else{ResearchAccess::Off};
        if role==StudyAgentRole::Coordinator{profile.research_tools=Some(std::collections::BTreeSet::from([litshop_plugins::todo_wire::DELEGATE.into()]));}
        registry.insert(profile.clone())?;p=project.declare_agent(p.generation,role,&format!("Resident {role:?}"),&profile.id,&profile.name)?;
    }
    registry.save(&f.config.join("agent-profiles.json"))?;f.generation=p.generation;
    Ok((f,source,quote,reference))
}
struct ResidentHost{approve:Arc<AtomicBool>,reviews:Arc<AtomicUsize>,doi_reviews:Arc<AtomicUsize>}
impl HostBridge for ResidentHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_resident_review:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_research_action(&mut self,_:&ReviewNativeResearchAction)->bool{true}
    fn review_native_resident_action(&mut self,v:&ReviewNativeResidentAction)->bool{
        use review_native_resident_action::Preview;
        assert_eq!(v.review_sha256.len(),64);assert_eq!(v.request_sha256.len(),64);
        match v.preview.as_ref().expect("Typed exact review"){
            Preview::Doi(d)=>{assert!(d.canonical_dois.is_empty());assert_eq!(d.provider,NativeResidentDoiProvider::Crossref as i32);self.doi_reviews.fetch_add(1,Ordering::AcqRel);},
            Preview::Association(a)=>{assert!(a.references.iter().all(|r|r.manifest_sha256.is_some()));
                if a.reservation_rebind{assert!(a.references.is_empty()&&a.launch.is_none()&&a.reviewed_prompt.is_none());
                    assert!(a.task.as_ref().is_some_and(|t|t.reservation_rebind&&t.can_renew&&!t.can_launch));
                    assert!(matches!(v.request.as_ref().and_then(|r|r.action.as_ref()),Some(native_resident_control_request::Action::Renew(r)) if r.reservation_rebind&&r.selection.as_ref().is_some_and(|s|s.reference_ids.is_empty())));}
            },
            Preview::Claim(c)=>{assert_eq!(c.quote_sha256.len(),64);assert_eq!(c.claim_sha256.len(),64);assert!(c.reference.as_ref().unwrap().manifest_sha256.is_some());},_=>{}
        }
        self.reviews.fetch_add(1,Ordering::AcqRel);self.approve.load(Ordering::Acquire)
    }
}
fn resident_view(c:&mut Client,s:&NativeResearchScope)->Result<NativeResidentView>{c.native_resident_view(NativeResidentViewRequest{scope:Some(s.clone()),claim_after_sequence:0,claim_limit:16,reference_offset:0,reference_limit:64})}
fn resident_ctl(v:&NativeResidentView,action:native_resident_control_request::Action)->NativeResidentControlRequest{NativeResidentControlRequest{scope:v.scope.clone(),view_id:v.view_id.clone(),action:Some(action)}}
fn resident_wait(c:&mut Client,s:&NativeResearchScope,ready:impl Fn(&NativeResidentView)->bool)->Result<NativeResidentView>{
    let deadline=Instant::now()+Duration::from_secs(35);loop{let v=resident_view(c,s)?;if ready(&v){return Ok(v)}assert!(Instant::now()<deadline,"Actual resident fixture deadline: {:?}",v.live.as_ref().map(|v|v.phase));std::thread::sleep(Duration::from_millis(25));}
}
fn resident_actor(v:&NativeResidentView)->NativeResidentActorScope{let l=v.live.as_ref().unwrap();NativeResidentActorScope{actor:l.actor.clone(),association_revision:l.association_revision.clone().unwrap()}}
fn resident_selection(v:&NativeResidentView,reference:&str,renew:bool)->NativeResidentSelection{
    let t=v.task_choices.iter().find(|t|if renew{t.can_renew}else{t.can_launch}).unwrap();
    NativeResidentSelection{task_id:t.task_id.clone(),expected_task_revision:t.task_revision,reference_ids:vec![reference.into()],coordinator_epoch:v.coordinator_epoch.clone().unwrap()}
}
#[test]
fn actual_native_resident_owner_scope_local_only_doi_claim_stop_and_same_task_renewal()->Result<()>{
    use native_resident_control_request::Action as A;use native_resident_control_result::Outcome as O;
    use litshop_core::literature_validation::{research_validation_key,research_validation_status,ValidationState};
    for local_only in [true,false]{
        let (f,source,quote,reference)=resident_fixture()?;let approve=Arc::new(AtomicBool::new(false));let reviews=Arc::new(AtomicUsize::new(0));let doi_reviews=Arc::new(AtomicUsize::new(0));
        let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native resident owner actual"),Box::new(ResidentHost{approve:approve.clone(),reviews:reviews.clone(),doi_reviews:doi_reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
        assert!(c.capabilities().native_resident_verification);let main=scope(&f,&c,false);
        let manual=scope(&f,&c,true);assert!(resident_view(&mut c,&manual).is_err());
        let initial=resident_view(&mut c,&main)?;assert!(initial.coordinator_epoch.is_none()&&initial.task_choices.is_empty()&&initial.live.is_none());
        let mut list=c.native_research_profiles(main.clone())?;list.profiles.retain(|p|p.name=="Resident fixture Coordinator");assert_eq!(list.profiles.len(),1);
        let st=c.native_research_status(main.clone())?;c.native_research_control(ctl(&st,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;
        let st=wait(&mut c,&main,|s|s.can_send)?;
        // Resident read-only view must NOT invalidate the Main owner nonce.
        resident_view(&mut c,&main)?;
        c.native_research_control(ctl(&st,NativeResearchOperation::Send,Some("Delegate verifier".into()),None,None))?;wait(&mut c,&main,|s|s.can_send)?;
        let v=resident_view(&mut c,&main)?;assert_eq!(v.task_choices.len(),1);let selection=resident_selection(&v,&reference,false);
        assert!(v.eligible_references.iter().any(|r|r.reference_id==reference&&r.manifest_sha256.is_none()));let task_id=selection.task_id.clone();
        let request=resident_ctl(&v,A::Launch(NativeResidentLaunch{selection:Some(selection),allow_profile_auth:false}));
        assert!(c.native_resident_control(request.clone()).is_err());assert!(c.native_resident_control(request).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
        approve.store(true,Ordering::Release);let v=resident_view(&mut c,&main)?;let launch=resident_selection(&v,&reference,false);
        let O::Launched(receipt)=c.native_resident_control(resident_ctl(&v,A::Launch(NativeResidentLaunch{selection:Some(launch),allow_profile_auth:false})))?.outcome.unwrap()else{panic!("Missing exact resident launch")};assert_eq!(receipt.task_id,task_id);
        let v=resident_wait(&mut c,&main,|v|v.live.as_ref().is_some_and(|l|l.phase==NativeResidentPhase::NeedsSourceReview as i32))?;
        let actor=resident_actor(&v);assert_eq!(actor.actor.as_ref().unwrap().attempt_id,receipt.attempt_id);assert!(!v.live.as_ref().unwrap().local_only&&v.live.as_ref().unwrap().doi_provider==0);
        // No source authorization yet: a queued claim stays pending, and a
        // separately reviewed cancellation does not dispatch it.
        let pending=A::QueueClaim(NativeResidentQueueClaim{scope:Some(actor.clone()),reference_id:reference.clone(),source:Some(source.clone()),selected_quote:quote.clone(),claim:"Pending cancelled claim".into(),supersedes:None});
        let O::ClaimQueued(pending)=c.native_resident_control(resident_ctl(&v,pending))?.outcome.unwrap()else{panic!("Missing claim receipt")};
        let v=resident_view(&mut c,&main)?;let row=v.claims.iter().find(|r|r.claim_id==pending.claim_id).unwrap();assert_eq!(row.state,NativeResidentClaimState::Pending as i32);
        let cancel=A::CancelClaim(NativeResidentCancelClaim{scope:Some(actor.clone()),claim_id:row.claim_id.clone(),expected_updated_sequence:row.updated_sequence});
        let O::ClaimCancelled(cancelled)=c.native_resident_control(resident_ctl(&v,cancel))?.outcome.unwrap()else{panic!("Missing cancellation receipt")};assert_eq!(cancelled,pending);
        approve.store(false,Ordering::Release);let v=resident_view(&mut c,&main)?;
        let doi=A::DoiSource(NativeResidentDoiSource{scope:Some(actor.clone()),provider:NativeResidentDoiProvider::Crossref as i32});
        assert!(c.native_resident_control(resident_ctl(&v,doi.clone())).is_err());assert_eq!(doi_reviews.load(Ordering::Acquire),1);
        approve.store(true,Ordering::Release);let v=resident_view(&mut c,&main)?;
        if local_only{assert!(matches!(c.native_resident_control(resident_ctl(&v,A::LocalOnly(actor.clone())))?.outcome,Some(O::LocalOnly(_))));}
        else{assert!(matches!(c.native_resident_control(resident_ctl(&v,doi))?.outcome,Some(O::DoiAttached(_))));assert_eq!(doi_reviews.load(Ordering::Acquire),2);}
        let key=research_validation_key(&f.library,&source.unit_id,source.unit_revision)?;let deadline=Instant::now()+Duration::from_secs(30);
        loop{resident_view(&mut c,&main)?;if research_validation_status(&f.library,&f.project_id,&key)?.is_some_and(|r|r.state==ValidationState::Unverifiable){break}assert!(Instant::now()<deadline,"Bibliography no-source result missing");std::thread::sleep(Duration::from_millis(25));}
        let v=resident_view(&mut c,&main)?;assert_eq!(v.live.as_ref().unwrap().actor,actor.actor);
        let action=A::QueueClaim(NativeResidentQueueClaim{scope:Some(actor.clone()),reference_id:reference.clone(),source:Some(source.clone()),selected_quote:quote.clone(),claim:"Measurement reported was 42.".into(),supersedes:None});
        let O::ClaimQueued(claim)=c.native_resident_control(resident_ctl(&v,action))?.outcome.unwrap()else{panic!("Missing claim receipt")};
        let v=resident_wait(&mut c,&main,|v|v.claims.iter().any(|r|r.claim_id==claim.claim_id&&r.state==NativeResidentClaimState::Assessed as i32))?;
        let row=v.claims.iter().find(|r|r.claim_id==claim.claim_id).unwrap();assert_eq!(row.grade,NativeResidentClaimGrade::Supported as i32);assert_eq!(row.quote_sha256,claim.quote_sha256);
        // A distinct ordinary RPC connection observes actual held evidence
        // without acquiring any live owner capability or projecting the
        // selected original excerpt, actor epoch, or inferred Running state.
        let mut opts=SpawnOptions::new(daemon(),f.library.clone(),"resident evidence read-only actual");opts.research_base=Some(f.root.parent().unwrap().to_owned());
        let mut read=Client::connect(opts)?;assert!(read.capabilities().research_evidence&&!read.capabilities().native_resident_verification&&!read.capabilities().mutation);
        let held=read.open_research_progress(f.project_id.clone(),f.generation)?.scope.context("Exact evidence view")?;
        let page=read.read_research_evidence(held.clone(),ResearchEvidenceSelection::References,0,16)?;
        let Some(research_evidence_page::Rows::References(refs))=page.rows else{panic!("Missing actual reference projection")};
        let r=refs.rows.iter().find(|r|r.reference_id==reference).context("Exact linked reference")?;assert_eq!(r.claim_count,2);assert_eq!(r.association,ReferenceEvidenceAssociation::AttachedExact as i32);
        let verification=r.verification.as_ref().context("Actual persisted bibliography")?;
        assert_eq!(verification.bibliography,BibliographicEvidenceState::InsufficientEvidence as i32);assert_eq!(verification.original,OriginalEvidenceState::NotEstablished as i32);assert_eq!(verification.official_receipts,0);
        let page=read.read_research_evidence(held.clone(),ResearchEvidenceSelection::Claims,0,16)?;
        let Some(research_evidence_page::Rows::Claims(claims))=page.rows else{panic!("Missing actual claim projection")};
        assert_eq!(claims.rows.len(),2);
        let assessed=claims.rows.iter().find(|r|r.state==ClaimEvidenceState::Assessed as i32).context("Actual assessed claim")?;
        assert_eq!(assessed.grade,Some(ClaimEvidenceGrade::Supported as i32));assert!(assessed.observed_turn.is_some_and(|t|t>0));assert_eq!(assessed.source_availability,ClaimEvidenceAvailability::CurrentExactManifest as i32);
        let cancelled=claims.rows.iter().find(|r|r.state==ClaimEvidenceState::Unassessed as i32).unwrap();assert_eq!(cancelled.unavailable,Some(ClaimEvidenceUnavailable::OwnerCancelled as i32));assert!(cancelled.observed_turn.is_none()&&cancelled.grade.is_none());
        let mut wrong=held.clone();wrong.project_generation+=1;assert!(read.read_research_evidence(wrong,ResearchEvidenceSelection::References,0,16).is_err());
        read.release_research_progress(held.clone())?;assert!(read.read_research_evidence(held,ResearchEvidenceSelection::Claims,0,16).is_err());read.stop();
        let l=v.live.as_ref().unwrap();let stop=A::Stop(NativeResidentStop{task_id:l.task_id.clone(),expected_task_revision:l.task_revision,attempt_id:l.attempt_id.clone(),actor:l.actor.clone()});
        assert!(matches!(c.native_resident_control(resident_ctl(&v,stop))?.outcome,Some(O::StopAccepted(_))));
        let v=resident_wait(&mut c,&main,|v|v.task_choices.iter().any(|r|r.can_renew))?;let renew=resident_selection(&v,&reference,true);
        let O::Renewed(renewed)=c.native_resident_control(resident_ctl(&v,A::Renew(NativeResidentRenew{selection:Some(renew),reservation_rebind:false})))?.outcome.unwrap()else{panic!("Missing renewal receipt")};assert_eq!(renewed.task_id,task_id);
        let v=resident_view(&mut c,&main)?;let selection=resident_selection(&v,&reference,false);
        let O::Launched(second)=c.native_resident_control(resident_ctl(&v,A::Launch(NativeResidentLaunch{selection:Some(selection),allow_profile_auth:false})))?.outcome.unwrap()else{panic!("Missing same-task retry launch")};assert_eq!(second.task_id,task_id);assert_ne!(second.attempt_id,receipt.attempt_id);
        let v=resident_wait(&mut c,&main,|v|v.live.as_ref().is_some_and(|l|l.actor.is_some()))?;
        assert_ne!(v.live.as_ref().unwrap().actor.as_ref().unwrap().session_epoch,actor.actor.as_ref().unwrap().session_epoch);let prior=reviews.load(Ordering::Acquire);
        assert!(c.native_resident_control(resident_ctl(&v,A::LocalOnly(actor))).is_err());assert_eq!(reviews.load(Ordering::Acquire),prior,"Old actor denied before reverse review");
        let v=resident_view(&mut c,&main)?;let l=v.live.as_ref().unwrap();let stop=A::Stop(NativeResidentStop{task_id:l.task_id.clone(),expected_task_revision:l.task_revision,attempt_id:l.attempt_id.clone(),actor:l.actor.clone()});
        c.native_resident_control(resident_ctl(&v,stop))?;
        c.stop();
        let store=StudyStore::open(&f.root.join("schedule"))?;let board=store.snapshot()?;assert_eq!(board.tasks.iter().filter(|r|r.title=="Verify evidence").count(),1);assert!(board.tasks.iter().all(|r|r.active_run.is_none()));
        assert_eq!(store.coordinator_progress()?.unwrap().resident_verifier.unwrap().task_id,task_id);
    }
    Ok(())
}

/// Drive a real local Coordinator and resident Verifier to their terminal
/// receipts, publish only the reviewed files, export/import the sealed .lit,
/// then exercise the exact ItemDetail wire on both native and optional TS
/// clients. The archived service must not become a completed deliverable.
#[test]
fn actual_imported_resident_result_detail_and_full_seal_projection()->Result<()>{
    use native_resident_control_request::Action as A;
    use native_resident_control_result::Outcome as O;
    use litshop_core::{Metadata,RESEARCH_RESULT_ITEM_TYPE,RESEARCH_RESULT_MANIFEST_KEY,RESEARCH_RESULT_DIGEST_KEY};
    use litshop_research::{research_result::{ResearchResultManifest,ArchivePreview,ResultFileRole},
        research_result_controller::{ArchiveProject,ArchiveLifetime},
        research_result_service::{ArchiveRequest,ArchiveFileRequest,ArchiveConfirmation,ArchiveCommitOutcome}};
    use sha2::{Digest,Sha256};
    let (f,_source,_quote,reference)=resident_fixture()?;
    let mut client=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"actual archived resident result"),
        Box::new(ResidentHost{approve:Arc::new(AtomicBool::new(true)),reviews:Arc::new(AtomicUsize::new(0)),doi_reviews:Arc::new(AtomicUsize::new(0))}),
        f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    let main=scope(&f,&client,false);
    let mut profiles=client.native_research_profiles(main.clone())?;
    profiles.profiles.retain(|p|p.name=="Resident fixture Coordinator");assert_eq!(profiles.profiles.len(),1);
    let st=client.native_research_status(main.clone())?;
    client.native_research_control(ctl(&st,NativeResearchOperation::Start,None,Some(selected(&profiles)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;
    let st=wait(&mut client,&main,|s|s.can_send)?;
    client.native_research_control(ctl(&st,NativeResearchOperation::Send,Some("Delegate verifier".into()),None,None))?;
    wait(&mut client,&main,|s|s.can_send)?;
    let v=resident_view(&mut client,&main)?;let selection=resident_selection(&v,&reference,false);
    let O::Launched(launched)=client.native_resident_control(resident_ctl(&v,A::Launch(NativeResidentLaunch{selection:Some(selection),allow_profile_auth:false})))?.outcome.context("Actual resident launch")? else{anyhow::bail!("No launched receipt")};
    let v=resident_wait(&mut client,&main,|v|v.live.as_ref().is_some_and(|l|l.phase==NativeResidentPhase::NeedsSourceReview as i32&&l.actor.is_some()))?;
    let l=v.live.as_ref().unwrap();assert_eq!(l.task_id,launched.task_id);assert_eq!(l.attempt_id.as_deref(),Some(launched.attempt_id.as_str()));
    // Deliberately no approved network/source route. Stop the actual actor.
    assert!(matches!(client.native_resident_control(resident_ctl(&v,A::Stop(NativeResidentStop{task_id:l.task_id.clone(),expected_task_revision:l.task_revision,attempt_id:l.attempt_id.clone(),actor:l.actor.clone()})))?.outcome,Some(O::StopAccepted(_))));
    resident_wait(&mut client,&main,|v|v.live.as_ref().is_some_and(|l|l.phase==NativeResidentPhase::Stopped as i32&&l.actor.is_none()))?;
    let st=wait(&mut client,&main,|s|s.can_close)?;
    client.native_research_control(ctl(&st,NativeResearchOperation::Close,None,None,None))?;
    wait(&mut client,&main,|s|s.worker_reaped)?;client.stop();drop(client);
    let project=StudyProject::open(&f.root,&f.library)?;let store=StudyStore::open(&f.root.join("schedule"))?;
    let board=store.snapshot()?;let progress=store.coordinator_progress()?.context("Actual Coordinator journal")?;
    let saved_reservation=progress.resident_reservation.context("Actual durable reservation")?;
    let saved_binding=progress.resident_verifier.context("Actual resident binding")?;
    assert_eq!(saved_reservation.task_id,launched.task_id);assert_eq!(saved_binding.task_id,launched.task_id);
    let terminal=board.tasks.iter().find(|t|t.id==launched.task_id).context("Actual stopped task")?;
    assert_eq!(terminal.status,TaskStatus::Cancelled);assert!(board.tasks.iter().all(|t|t.active_run.is_none()));
    assert_eq!(store.dashboard()?.timelines[&launched.task_id].attempt_count,1);let terminal_revision=terminal.revision;drop(store);
    let sentinel="private-archive-file-sentinel";
    let report=project.workspace().join("report.md");let evidence_name=format!("{sentinel}.txt");let evidence=project.workspace().join(&evidence_name);
    std::fs::write(&report,b"# Actual completed ordinary work")?;std::fs::write(&evidence,b"Retained exact evidence")?;
    let life=ArchiveLifetime::default();let guard=life.guard();let mut library=Library::open(&f.library)?;
    let inspected=ArchiveProject::inspect(library.root(),project.root(),&guard)?;
    let review=inspected.prepare(&library,ArchiveRequest{title:"Actual imported resident result".into(),selected:vec![ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport},ArchiveFileRequest{path:evidence_name.clone(),role:ResultFileRole::Evidence}],remote_snapshot:None},true,&guard,&||true)?;
    let proof=review.view().preview.contents.resident_service.clone().context("Actual quiescent resident witness")?;
    assert_eq!(proof.task_id,launched.task_id);assert_eq!(proof.task_revision,terminal_revision);assert_eq!(proof.status,TaskStatus::Cancelled);assert_eq!(proof.attempt_count,1);
    assert_eq!(proof.reservation_sequence,Some(saved_reservation.sequence));assert!(proof.assignment_sequence.is_some());
    let confirmation=ArchiveConfirmation{candidate_unit_id:review.view().preview.unit_id.clone(),review_sha256:review.view().review_sha256.clone(),approved:true};
    let ArchiveCommitOutcome::Published{selection}=review.confirm(&mut library,confirmation,&||true)? else{anyhow::bail!("Missing actual archive commit")};
    let published=library.load(&selection.selected_unit_id)?;let sealed=ResearchResultManifest::from_unit(&published)?;
    assert_eq!(sealed.contents.resident_service.as_ref(),Some(&proof));
    assert_eq!(sealed.contents.tasks.iter().filter(|t|t.status==TaskStatus::Succeeded).count(),1);
    assert!(sealed.contents.todos.is_empty());assert_eq!(sealed.contents.references.len(),1);assert_eq!(sealed.contents.references[0].id,reference);
    assert_eq!(sealed.contents.references[0].history.len(),1);assert_eq!(sealed.contents.references[0].current().unwrap().status,litshop_research::study_project::ReferenceStatus::Attached);
    let package=f._temp.path().join("resident-result.lit");library.export_lit(&published.id,&package)?;drop(library);
    let import_root=f._temp.path().join("imported-resident-result");let mut imported=Library::open(&import_root)?;
    let id=imported.import_lit(&package)?;let before=imported.load(&id)?;assert_eq!(ResearchResultManifest::from_unit(&before)?,sealed);drop(imported);
    let expected=ResearchResultSummary{item_revision:before.revision,completed_tasks:1,attached_refs:1,reference_versions:1,
        file_roles:vec![ResearchResultFileCount{role:ResearchResultFileRole::FinalReport as i32,count:1},ResearchResultFileCount{role:ResearchResultFileRole::Evidence as i32,count:1}],
        resident_service:Some(ResearchResultResidentSummary{status:ResearchTaskStatus::Cancelled as i32,attempt_count:1,reserved_before_first_launch:false}),..Default::default()};
    for (root,id) in [(&f.library,&published.id),(&import_root,&id)]{
        let mut read=Client::connect(SpawnOptions::new(daemon(),root.clone(),"actual sealed result projection"))?;
        let detail=read.get(GetItem{id:id.clone()})?;
        assert_eq!(detail.research_result.as_ref(),Some(&expected));assert!(detail.editable.is_none()&&detail.manifest_sha256.is_empty());assert!(detail.verification.is_none());
        let projected=format!("{:?}",detail.research_result);for hidden in [sentinel,reference.as_str(),launched.task_id.as_str(),f.project_id.as_str()]{assert!(!projected.contains(hidden));}read.stop();
    }
    if let Some(entry)=std::env::var_os("LITSHOP_TEST_VSCODE_SEALED_RESULT_ENTRY"){
        let entry=PathBuf::from(entry).canonicalize()?;
        // Golden scalar expectation originates in the independently verified
        // sealed domain fixture above, not the RPC projection under test.
        let golden=serde_json::json!({"itemRevision":before.revision.to_string(),"completedTasks":1,"invalidatedTasks":0,"doneTodos":0,"invalidatedTodos":0,"pendingTodos":0,"runningTodos":0,"fileRoles":[{"role":"final_report","count":1},{"role":"evidence","count":1}],"attachedRefs":1,"missingRefs":0,"detachedRefs":0,"referenceVersions":1,"remoteWorkspaceSnapshotRecorded":false,"residentService":{"status":"cancelled","attemptCount":"1","reservedBeforeFirstLaunch":false}});
        let status=Command::new("node").arg("--test").arg("--test-name-pattern=actual sealed imported Rust result").arg(entry)
            .env("LITSHOP_TEST_INSPECTOR_SEALED_DAEMON",daemon()).env("LITSHOP_TEST_INSPECTOR_SEALED_LIBRARY",&import_root).env("LITSHOP_TEST_INSPECTOR_SEALED_ITEM",&id)
            .env("LITSHOP_TEST_INSPECTOR_SEALED_EXPECTED_JSON",golden.to_string()).env("LITSHOP_TEST_INSPECTOR_SEALED_PRIVATE_SENTINEL",sentinel).env("LITSHOP_TEST_INSPECTOR_SEALED_RESIDENT","1").status()?;
        assert!(status.success(),"Actual compiled native TypeScript sealed-result inspector failed");
    }
    assert_eq!(litshop_core::LibraryReader::open(&import_root)?.load(&id)?,before);
    // Optional actual browser-preview HTTP proof on a separately marked
    // disposable root. Ordinary lookalike type labels exceed the 12-candidate
    // page bound; only the actual imported .lit result can be selected.
    if let Some(entry)=std::env::var_os("LITSHOP_TEST_BROWSER_SEALED_RESULT_ENTRY"){
        let entry=PathBuf::from(entry).canonicalize()?;
        let preview_root=f._temp.path().join("result-preview");std::fs::create_dir(&preview_root)?;
        std::fs::write(preview_root.join(".litshop-preview.json"),br#"{"version":1,"purpose":"litshop-dev-preview"}"#)?;
        let mut preview_lib=Library::open(preview_root.join("library"))?;
        let preview_id=preview_lib.import_lit(&package)?;
        assert_eq!(ResearchResultManifest::from_unit(&preview_lib.load(&preview_id)?)?,sealed);
        let mut ordinary=Vec::new();for i in 0..25{ordinary.push(preview_lib.create_with_metadata(&format!("Ordinary result-labelled item {i}"),Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),..Default::default()})?);}
        let lookalike=ordinary.first().context("Ordinary lookalike fixture")?.clone();drop(preview_lib);
        let status=Command::new("node").arg("--test").arg("--test-name-pattern=actual preview sealed-result root").arg(entry)
            .env("LITSHOP_PREVIEW_SEALED_DAEMON",daemon()).env("LITSHOP_PREVIEW_SEALED_ROOT",&preview_root).env("LITSHOP_PREVIEW_SEALED_ITEM",&preview_id)
            .env("LITSHOP_PREVIEW_SEALED_LOOKALIKE",&lookalike).env("LITSHOP_PREVIEW_SEALED_MUST_PAGE","1").status()?;
        assert!(status.success(),"Actual loopback browser-preview result pagination fixture failed");
        let reader=litshop_core::LibraryReader::open(preview_root.join("library"))?;
        assert_eq!(ResearchResultManifest::from_unit(&reader.load(&preview_id)?)?,sealed);
        assert_eq!(reader.list()?.len(),26,"Read-only loopback preview did not mutate the library");
    }
    // Create a separate synthetic unit through the real Core staging API.
    // Its shallow seal and exact attachment identities are valid but its
    // historical resident task revision is forged. Real GetItem must deny.
    let bad_root=f._temp.path().join("forged-resident-result");let mut bad=Library::open(&bad_root)?;
    let mut stage=bad.begin_import_unit(&sealed.contents.title)?;stage.add_attachment(&report)?;stage.add_attachment(&evidence)?;let staged=stage.load()?;
    let mut contents=sealed.contents.clone();contents.resident_service.as_mut().unwrap().task_revision+=1;
    for file in &mut contents.files{let a=staged.attachments.iter().find(|a|a.file_name==file.path).context("Forged fixture attachment")?;file.attachment_id=a.id.clone();assert_eq!((file.size,&file.sha256),(a.size,&a.sha256));}
    let preview=ArchivePreview{schema:sealed.schema,unit_id:staged.id,unit_revision:staged.revision+1,contents};let review_sha=preview.review_sha256()?;
    let forgery=ResearchResultManifest{schema:preview.schema,unit_id:preview.unit_id,unit_revision:preview.unit_revision,contents:preview.contents,reviewed_sha256:review_sha.clone(),owner_confirmed_ms:sealed.owner_confirmed_ms};
    let raw=serde_json::to_string(&forgery)?;let digest=format!("{:x}",Sha256::digest(raw.as_bytes()));
    let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:BTreeMap::from([(RESEARCH_RESULT_MANIFEST_KEY.into(),raw),(RESEARCH_RESULT_DIGEST_KEY.into(),digest)]),..Default::default()};
    let bad_id=bad.publish_reviewed_research_result_checked(stage,metadata,&review_sha,true,&||Ok(()))?;
    let bad_manifest=bad.load(&bad_id)?;assert!(litshop_core::is_sealed_research_result(&bad_manifest));assert!(ResearchResultManifest::from_unit(&bad_manifest).is_err());
    let valid_id=bad.import_lit(&package)?;assert!(ResearchResultManifest::from_unit(&bad.load(&valid_id)?).is_ok());drop(bad);
    let mut read=Client::connect(SpawnOptions::new(daemon(),bad_root,"forged full-seal actual denial"))?;
    assert!(read.get(GetItem{id:bad_id.clone()}).is_err());
    let mixed=read.list_sealed_research_results(ListSealedResearchResults{after:None,candidate_limit:12})?;
    assert_eq!(mixed.examined,2);assert_eq!(mixed.unverified,1);assert_eq!(mixed.items.len(),1);assert_eq!(mixed.items[0].id,valid_id);
    assert!(!format!("{mixed:?}").contains(&bad_id));assert!(mixed.next.is_none());read.stop();
    Ok(())
}

#[test]
fn actual_native_reserved_verifier_rebind_is_actor_only_and_keeps_same_task()->Result<()>{
    use native_resident_control_request::Action as A;use native_resident_control_result::Outcome as O;
    let (f,_source,_quote,reference)=resident_fixture()?;
    let approve=Arc::new(AtomicBool::new(false));let reviews=Arc::new(AtomicUsize::new(0));let doi_reviews=Arc::new(AtomicUsize::new(0));
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"actual pre-first resident Coordinator rebind"),Box::new(ResidentHost{approve:approve.clone(),reviews:reviews.clone(),doi_reviews:doi_reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    let main=scope(&f,&c,false);
    let start=|c:&mut Client|->Result<NativeResearchStatus>{
        let mut list=c.native_research_profiles(main.clone())?;list.profiles.retain(|p|p.name=="Resident fixture Coordinator");
        let ready=c.native_research_status(main.clone())?;
        c.native_research_control(ctl(&ready,NativeResearchOperation::Start,None,Some(selected(&list)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;
        wait(c,&main,|s|s.can_send)
    };
    let ready=start(&mut c)?;let first_epoch=ready.session_epoch.clone().context("First actual Coordinator")?;
    c.native_research_control(ctl(&ready,NativeResearchOperation::Send,Some("Delegate verifier".into()),None,None))?;
    let ready=wait(&mut c,&main,|s|s.can_send)?;
    let view=resident_view(&mut c,&main)?;
    let reservation=view.reservation.clone().context("Persisted first reservation")?;
    assert_eq!(view.task_choices.len(),1);assert!(view.task_choices[0].can_launch&&!view.task_choices[0].reservation_rebind&&view.live.is_none());
    let old=resident_ctl(&view,A::Launch(NativeResidentLaunch{selection:Some(resident_selection(&view,&reference,false)),allow_profile_auth:false}));
    // Resident observation does not consume the Main status view.
    c.native_research_control(ctl(&ready,NativeResearchOperation::Close,None,None,None))?;
    wait(&mut c,&main,|s|s.worker_reaped)?;
    let blocked=resident_view(&mut c,&main)?;
    assert_eq!(blocked.reservation.as_ref(),Some(&reservation));
    assert!(blocked.coordinator_epoch.is_none()&&blocked.task_choices.is_empty()&&blocked.live.is_none());
    let ready=start(&mut c)?;assert_ne!(ready.session_epoch.as_deref(),Some(first_epoch.as_str()));
    assert!(c.native_resident_control(old).is_err());assert_eq!(reviews.load(Ordering::Acquire),0);
    let build=|v:&NativeResidentView,rebind:bool,refs:Vec<String>|{
        let choice=v.task_choices.first().expect("Exact rebind choice");
        resident_ctl(v,A::Renew(NativeResidentRenew{selection:Some(NativeResidentSelection{task_id:choice.task_id.clone(),expected_task_revision:choice.task_revision,reference_ids:refs,coordinator_epoch:v.coordinator_epoch.clone().unwrap()}),reservation_rebind:rebind}))
    };
    let v=resident_view(&mut c,&main)?;assert_eq!(v.reservation.as_ref(),Some(&reservation));assert_eq!(v.task_choices.len(),1);
    assert!(v.task_choices[0].can_renew&&!v.task_choices[0].can_launch&&v.task_choices[0].reservation_rebind);
    assert!(c.native_resident_control(build(&v,false,vec![])).is_err());
    let v=resident_view(&mut c,&main)?;assert!(c.native_resident_control(build(&v,true,vec![reference])).is_err());
    assert_eq!(reviews.load(Ordering::Acquire),0,"Wrong intent or source scope must fail before owner review");
    let v=resident_view(&mut c,&main)?;let denied=build(&v,true,vec![]);
    assert!(c.native_resident_control(denied.clone()).is_err());assert!(c.native_resident_control(denied).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
    approve.store(true,Ordering::Release);let v=resident_view(&mut c,&main)?;
    let O::Renewed(receipt)=c.native_resident_control(build(&v,true,vec![]))?.outcome.context("Actual actor rebind receipt")?else{panic!("Wrong resident rebind outcome")};
    assert_eq!(receipt.task_id,reservation.task_id);assert!(receipt.task_revision>reservation.task_revision);
    let v=resident_view(&mut c,&main)?;let current=v.reservation.context("Same reservation after rebind")?;
    assert_eq!(current.task_id,reservation.task_id);assert_eq!(current.task_revision,receipt.task_revision);
    assert!(v.live.is_none()&&v.task_choices.len()==1&&v.task_choices[0].can_launch&&!v.task_choices[0].can_renew&&!v.task_choices[0].reservation_rebind);
    c.stop();let store=StudyStore::open(&f.root.join("schedule"))?;
    let progress=store.coordinator_progress()?.context("Durable actor-only rebind")?;let saved=progress.resident_reservation.context("Persisted re-bound reservation")?;
    assert_eq!(saved.task_id,reservation.task_id);assert!(saved.sequence>saved.origin_sequence);
    assert!(progress.resident_verifier.is_none(),"Rebind cannot grant a live resident or source lease");
    assert_eq!(store.dashboard()?.timelines.get(&saved.task_id).map_or(0,|t|t.attempt_count),0);assert_eq!(doi_reviews.load(Ordering::Acquire),0);
    Ok(())
}

#[test]
fn forged_resident_reverse_digest_and_replayed_view_never_start_verifier()->Result<()>{
    let (f,_source,_quote,reference)=resident_fixture()?;
    let mut child=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-research-root").arg(&f.root)
        .arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(&f.project_id)
        .arg("--native-research-project-generation").arg(f.generation.to_string()).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap())
        .env("PATH","/usr/bin:/bin").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();let mut next=0u64;let mut reverse_count=0u32;
    let mut exchange=|method:Method,forge_resident:bool|->Result<Reply>{
        next+=1;write_frame(&mut input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:next,method:Some(method)}))})?;
        let mut reviewed=false;
        loop{
            let frame=read_frame(&mut output)?.context("Missing exact owner reply")?;
            match frame.direction{
                Some(Direction::ApplicationResponse(r))=>{assert_eq!(r.request_id,next);return r.result.context("Missing result")},
                Some(Direction::HostRequest(r))=>{
                    assert!(!reviewed);reviewed=true;reverse_count+=1;
                    let answer=match r.method{
                        Some(host_request::Method::ReviewNativeResearchAction(v))=>host_response::Result::NativeResearchActionDecision(NativeResearchActionDecision{review_id:v.review_id,request_sha256:v.request_sha256,review_sha256:v.review_sha256,approved:true}),
                        Some(host_request::Method::ReviewNativeResidentAction(v))=>{assert!(forge_resident);host_response::Result::NativeResidentActionDecision(NativeResidentActionDecision{review_id:v.review_id,request_sha256:v.request_sha256,review_sha256:"0".repeat(64),approved:true})},
                        _=>panic!("Unexpected reverse capability")
                    };
                    write_frame(&mut input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:r.request_id,result:Some(answer)}))})?;
                },_=>panic!("Wrong native direction")
            }
        }
    };
    let Reply::Capabilities(caps)=exchange(Method::Initialize(Initialize{protocol_version:1,client_name:"native resident forged review".into(),host:Some(HostCapabilities{native_research_review:true,native_resident_review:true,..Default::default()})}),false)?else{panic!("Missing native capability")};
    assert!(caps.native_resident_verification);
    let scope=NativeResearchScope{owner_session:caps.native_research_session,project_id:f.project_id.clone(),project_generation:f.generation,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
    let Reply::NativeResearchProfiles(mut profiles)=exchange(Method::NativeResearchProfiles(NativeResearchProfilesRequest{scope:Some(scope.clone())}),false)?else{panic!("Missing Coordinator profile")};
    profiles.profiles.retain(|p|p.name=="Resident fixture Coordinator");assert_eq!(profiles.profiles.len(),1);
    let Reply::NativeResearchStatus(status)=exchange(Method::NativeResearchStatus(NativeResearchStatusRequest{scope:Some(scope.clone())}),false)?else{panic!("Missing status")};
    assert!(matches!(exchange(Method::NativeResearchControl(ctl(&status,NativeResearchOperation::Start,None,Some(selected(&profiles)),Some(NativeResearchWorkflow{delegate:true,..Default::default()}))),false)?,Reply::NativeResearchControlResult(_)));
    let deadline=Instant::now()+Duration::from_secs(25);
    let ready=loop{let Reply::NativeResearchStatus(v)=exchange(Method::NativeResearchStatus(NativeResearchStatusRequest{scope:Some(scope.clone())}),false)?else{panic!("Missing Coordinator status")};if v.can_send{break v}assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(10));};
    assert!(matches!(exchange(Method::NativeResearchControl(ctl(&ready,NativeResearchOperation::Send,Some("Delegate verifier".into()),None,None)),false)?,Reply::NativeResearchControlResult(_)));
    let v=loop{let Reply::NativeResidentView(v)=exchange(Method::NativeResidentView(NativeResidentViewRequest{scope:Some(scope.clone()),claim_after_sequence:0,claim_limit:0,reference_offset:0,reference_limit:64}),false)?else{panic!("Missing resident view")};if !v.task_choices.is_empty(){break v}assert!(Instant::now()<deadline);std::thread::sleep(Duration::from_millis(10));};
    let request=resident_ctl(&v,native_resident_control_request::Action::Launch(NativeResidentLaunch{selection:Some(resident_selection(&v,&reference,false)),allow_profile_auth:false}));
    assert!(matches!(exchange(Method::NativeResidentControl(request.clone()),true)?,Reply::Error(e) if e.code==-32166));
    assert!(matches!(exchange(Method::NativeResidentControl(request),false)?,Reply::Error(e) if e.code==-32165));
    let Reply::NativeResidentView(v)=exchange(Method::NativeResidentView(NativeResidentViewRequest{scope:Some(scope),claim_after_sequence:0,claim_limit:0,reference_offset:0,reference_limit:64}),false)?else{panic!("Missing read-after-denial")};
    assert!(v.live.is_none()&&v.task_choices.iter().any(|t|t.can_launch));
    drop(exchange);assert_eq!(reverse_count,3,"Only two Main approvals and one forged resident review");drop(input);assert!(child.wait()?.success());
    let store=StudyStore::open(&f.root.join("schedule"))?;assert!(store.coordinator_progress()?.unwrap().resident_verifier.is_none());assert!(store.snapshot()?.tasks.iter().any(|t|t.title=="Verify evidence"&&t.status==TaskStatus::Pending&&t.active_run.is_none()));Ok(())
}

/// Future owner-only original editor lane, actual daemon -> resident ACP.
/// No network, user files, browser, fake path or second scheduler writer.
struct OriginalHost;
impl HostBridge for OriginalHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_resident_review:true,native_resident_original_editor:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_research_action(&mut self,_:&ReviewNativeResearchAction)->bool{true}
    fn review_native_resident_action(&mut self,_:&ReviewNativeResidentAction)->bool{true}
}
#[test]
fn actual_native_resident_original_display_is_exact_one_use_and_revoked_on_stop_or_source_revision()->Result<()>{
    use native_resident_control_request::Action as A;
    for change_source in [false,true]{
    let (f,source,quote,reference)=resident_fixture()?;
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"actual native original display"),Box::new(OriginalHost),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    assert!(c.capabilities().native_resident_original_selection);let main=scope(&f,&c,false);
    let mut profiles=c.native_research_profiles(main.clone())?;profiles.profiles.retain(|p|p.name=="Resident fixture Coordinator");
    let st=c.native_research_status(main.clone())?;c.native_research_control(ctl(&st,NativeResearchOperation::Start,None,Some(selected(&profiles)),Some(NativeResearchWorkflow{delegate:true,..Default::default()})))?;
    let st=wait(&mut c,&main,|s|s.can_send)?;c.native_research_control(ctl(&st,NativeResearchOperation::Send,Some("Delegate verifier".into()),None,None))?;wait(&mut c,&main,|s|s.can_send)?;
    let v=resident_view(&mut c,&main)?;let selection=resident_selection(&v,&reference,false);
    c.native_resident_control(resident_ctl(&v,A::Launch(NativeResidentLaunch{selection:Some(selection),allow_profile_auth:false})))?;
    let v=resident_wait(&mut c,&main,|v|v.live.as_ref().is_some_and(|l|l.phase==NativeResidentPhase::NeedsSourceReview as i32))?;
    let r=v.live.as_ref().unwrap().references.iter().find(|r|r.reference_id==reference).unwrap();
    let source_scope=NativeResidentOriginalScope{scope:Some(main.clone()),actor:Some(resident_actor(&v)),reference_id:reference.clone(),manifest_sha256:r.manifest_sha256.clone().unwrap()};
    let list_request=NativeResidentOriginalListRequest{source:Some(source_scope.clone()),offset:0,limit:16};
    let mut wrong=list_request.clone();wrong.source.as_mut().unwrap().manifest_sha256="a".repeat(64);assert!(c.native_resident_original_list(wrong).is_err());
    let old=c.native_resident_original_list(list_request.clone())?;let choice=old.choices[0].clone();assert_eq!(choice.attachment_sha256,source.attachment_sha256);assert_eq!(choice.attachment_version,source.attachment_version);assert_eq!(choice.byte_length,quote.len() as u64);assert_eq!(choice.kind,NativeResidentOriginalKind::Plaintext as i32);assert_eq!(old.total,1);
    let newer=c.native_resident_original_list(list_request.clone())?;let invalidated=NativeResidentOriginalOpenRequest{source:Some(source_scope.clone()),list_id:old.list_id.clone(),selection_id:choice.selection_id.clone()};assert!(c.native_resident_original_open(invalidated,&old).is_err());
    // Even a stale open consumes the held page. Obtain a new exact page.
    let list=c.native_resident_original_list(list_request.clone())?;assert_ne!(newer.list_id,list.list_id);
    let request=NativeResidentOriginalOpenRequest{source:Some(source_scope.clone()),list_id:list.list_id.clone(),selection_id:list.choices[0].selection_id.clone()};
    let display=c.native_resident_original_open(request.clone(),&list)?;let path=PathBuf::from(&display.display_file);assert!(path.starts_with(&f.config)&&!path.starts_with(&f.library));assert_eq!(std::fs::read(&path)?,quote.as_bytes());assert!(std::fs::metadata(&path)?.permissions().readonly());assert_eq!(display.utf8_bom_bytes,0);
    assert!(c.native_resident_original_open(request,&list).is_err());
    let mut read=Client::connect(SpawnOptions::new(daemon(),f.library.clone(),"ordinary read-only"))?;assert!(!read.capabilities().native_resident_original_selection);read.stop();
    if change_source{
        // The project's retained association does NOT change, only the
        // library's exact unit revision. Poll must drop the old copy anyway.
        let mut library=Library::open(&f.library)?;library.set_title(&source.unit_id,"Changed exact original fixture metadata")?;drop(library);
        let _=resident_view(&mut c,&main); // old actor may now be blocked
        assert!(!path.exists(),"Owned display must revoke on source revision, even without a project-generation change");
    }else{
        let v=resident_view(&mut c,&main)?;let l=v.live.as_ref().unwrap();c.native_resident_control(resident_ctl(&v,A::Stop(NativeResidentStop{task_id:l.task_id.clone(),expected_task_revision:l.task_revision,attempt_id:l.attempt_id.clone(),actor:l.actor.clone()})))?;
        resident_wait(&mut c,&main,|v|v.live.as_ref().is_some_and(|l|l.phase==NativeResidentPhase::Stopped as i32))?;
        assert!(!path.exists(),"Owned display is revoked on actual actor stop");
    }
    assert!(c.native_resident_original_list(list_request).is_err());
    c.stop();let m=litshop_core::LibraryReader::open(&f.library)?.load(&source.unit_id)?;let original=m.attachments.iter().find(|a|a.id==source.attachment_id).unwrap();assert_eq!(std::fs::read(f.library.join("units").join(&source.unit_id).join(&original.relative_path))?,quote.as_bytes());
    }
    Ok(())
}

/// Exact terminal scheduler fixture: a historical ordinary leaf with the
/// matching retained attempt and project binding. Core's separate live peer
/// test verifies the original actual ACP execution and reviewed delivery.
fn task_replacement_fixture()->Result<Fixture>{
    use litshop_research::study_scheduler::{TaskAgentChoice,AttemptAgentReceipt,AttemptRoleReceipt};
    let mut f=fixture()?;let project=StudyProject::open(&f.root,&f.library)?;
    let registry=AgentRegistry::load(&f.config.join("agent-profiles.json"))?;
    let profile=registry.profiles.first().context("Fixture profile missing")?;
    let ps=project.declare_agent(project.snapshot()?.generation,StudyAgentRole::Executor,"Executor",&profile.id,&profile.name)?;
    let binding=ps.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Executor).context("Fixture binding missing")?;
    f.generation=ps.generation;
    let mut store=StudyStore::open(&f.root.join("schedule"))?;
    let task=store.add_task(TaskSpec{title:"Historical authored routine".into(),prompt:"Archived ordinary work".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
    let revision=|s:&StudyStore|->Result<u64>{Ok(s.snapshot()?.tasks.into_iter().find(|t|t.id==task).context("Fixture task missing")?.revision)};
    store.assign_agent(&task,revision(&store)?,TaskAgentChoice{profile_id:profile.id.clone(),profile_revision:profile.revision,binding:Some((binding.id.clone(),binding.revision))})?;
    let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),revision(&store)?)]))?.remove(0);
    let role=AttemptRoleReceipt{project_id:ps.id.clone(),project_generation:ps.generation,binding_id:binding.id.clone(),binding_revision:binding.revision,role:binding.role,name:binding.name.clone()};
    store.mark_running_with_agent(&task,&claim.run_id,Some(AttemptAgentReceipt{prompt_graph:None,profile_id:profile.id.clone(),profile_revision:profile.revision,profile_name:profile.name.clone(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(role)}))?;
    store.finish(&task,&claim.run_id,TaskStatus::Succeeded,"Historical fixture result preserved")?;
    f.task_revision=revision(&store)?;f.task_id=task;drop(store);Ok(f)
}
fn replacement_request(v:&NativeResearchStatus)->NativeTaskReplacementRequest{
    NativeTaskReplacementRequest{scope:v.scope.clone(),view_id:v.view_id.clone(),expected_revision:v.revision,session_epoch:v.session_epoch.clone(),active_turn:v.active_turn,
        draft:Some(NativeTaskReplacementDraft{title:"Continue proof".into(),prompt:"Continue the independent owner-reviewed work".into(),reason:"Explicit owner review".into(),summary:"Retain the completed historical evidence".into(),references:vec![],artifacts:vec![]})}
}
struct ReplacementHost{approve:Arc<AtomicBool>,reviews:Arc<AtomicUsize>}
impl HostBridge for ReplacementHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,native_task_replacement_review:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_research_action(&mut self,_:&ReviewNativeResearchAction)->bool{true} // explicit controlled test owner
    fn review_native_task_replacement(&mut self,review:&ReviewNativeTaskReplacement)->bool{
        self.reviews.fetch_add(1,Ordering::AcqRel);
        let p=review.preview.as_ref().unwrap();assert_eq!(p.old_task.as_ref().unwrap().authored_title,"Historical authored routine");
        assert_eq!(p.profile_name,"Native synthetic ACP");assert_ne!(p.new_task_id,p.old_task.as_ref().unwrap().task_id);
        assert_ne!(p.new_task_id,p.handoff_id);self.approve.load(Ordering::Acquire)
    }
}
#[test]
fn native_task_replacement_one_review_exact_durable_receipt_rejects_replay()->Result<()>{
    let f=task_replacement_fixture()?;
    let approve=Arc::new(AtomicBool::new(false));let reviews=Arc::new(AtomicUsize::new(0));
    let mut c=Client::connect_with_native_research_owner(SpawnOptions::new(daemon(),f.library.clone(),"native-task-replacement"),Box::new(ReplacementHost{approve:approve.clone(),reviews:reviews.clone()}),f.root.clone(),f.config.clone(),f.project_id.clone(),f.generation)?;
    assert!(c.capabilities().native_task_replacement);assert!(StudyStore::open(&f.root.join("schedule")).is_err());
    let manual=scope(&f,&c,true);let main=scope(&f,&c,false);
    let v=c.native_research_status(main)?;assert_ne!(v.can_replace,Some(true));assert!(c.native_task_replacement(replacement_request(&v)).is_err());assert_eq!(reviews.load(Ordering::Acquire),0);
    let v=c.native_research_status(manual.clone())?;assert_eq!(v.can_replace,Some(true));assert!(v.worker_reaped);
    let req=replacement_request(&v);
    let mut stale_req=req.clone();stale_req.expected_revision+=1;
    assert!(c.native_task_replacement(stale_req).is_err());assert!(c.native_task_replacement(req).is_err());assert_eq!(reviews.load(Ordering::Acquire),0);
    let v=c.native_research_status(manual.clone())?;let req=replacement_request(&v);
    assert!(c.native_task_replacement(req.clone()).is_err());assert!(c.native_task_replacement(req).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
    // A real historical manual actor keeps replacement unavailable until
    // its exact worker is reaped. Its archived transcript remains readable
    // from the original historical source after the replacement.
    let profiles=c.native_research_profiles(manual.clone())?;
    let v=c.native_research_status(manual.clone())?;
    c.native_research_control(ctl(&v,NativeResearchOperation::Start,None,Some(selected(&profiles)),None))?;
    let active=wait(&mut c,&manual,|v|v.can_send)?;assert_eq!(active.can_replace,Some(false));
    assert!(c.native_task_replacement(replacement_request(&active)).is_err());assert_eq!(reviews.load(Ordering::Acquire),1);
    let active=c.native_research_status(manual.clone())?;
    c.native_research_control(ctl(&active,NativeResearchOperation::Send,Some("Retained manual owner evidence".into()),None,None))?;
    let completed=wait(&mut c,&manual,|v|v.can_send&&v.history_message_count>=2)?;
    c.native_research_control(ctl(&completed,NativeResearchOperation::Close,None,None,None))?;
    let ended=wait(&mut c,&manual,|v|v.worker_reaped)?;
    let history_request=NativeResearchHistoryRequest{scope:Some(manual.clone()),conversation_id:ended.conversation_id.clone().context("Missing stored manual conversation")?,expected_revision:ended.history_revision.context("Missing stored manual history revision")?,cursor:None,limit:16};
    let before_history=c.native_research_history(history_request.clone())?;
    assert!(before_history.history.as_ref().unwrap().chunks.iter().any(|c|c.text.contains("Retained manual owner evidence")));
    approve.store(true,Ordering::Release);
    let v=c.native_research_status(manual.clone())?;assert_eq!(v.can_replace,Some(true));let req=replacement_request(&v);
    let result=c.native_task_replacement(req.clone())?;assert!(result.applied&&result.old_revision==f.task_revision);assert_eq!(result.old_task_id,f.task_id);
    assert!(c.native_task_replacement(req).is_err());assert_eq!(reviews.load(Ordering::Acquire),2);
    let old=c.native_research_status(manual.clone())?;assert_ne!(old.can_replace,Some(true));assert!(!old.can_start&&!old.can_send);
    assert_eq!(c.native_research_history(history_request)?,before_history);
    let mut successor=manual;successor.task_id=Some(result.new_task_id.clone());successor.task_revision=Some(result.new_revision);
    let fresh=c.native_research_status(successor)?;assert!(fresh.worker_reaped&&!fresh.can_start&&!fresh.can_send&&fresh.can_replace!=Some(true));c.stop();
    let store=StudyStore::open(&f.root.join("schedule"))?;let snap=store.snapshot()?;
    let old=snap.tasks.iter().find(|t|t.id==f.task_id).unwrap();let new=snap.tasks.iter().find(|t|t.id==result.new_task_id).unwrap();
    assert_eq!(old.status,TaskStatus::Invalidated);assert_eq!(old.title,"Historical authored routine");assert_eq!(old.last_output.as_deref(),Some("Historical fixture result preserved"));
    assert_eq!(new.status,TaskStatus::Pending);assert!(new.active_run.is_none());assert_eq!(old.assigned_agent,new.assigned_agent);
    let receipts=store.task_replacement_history(&f.task_id)?;assert_eq!(receipts.len(),1);assert_eq!(receipts[0].old_attempt_id,result.old_attempt_id);assert_eq!(receipts[0].handoff_id,result.handoff_id);assert_eq!(receipts[0].old_status,TaskStatus::Succeeded);drop(store);
    // Ordinary read-only progress sees the same durable enqueue identity and
    // explicit owner attribution in both directions, not a new Agent signal.
    let mut opts=SpawnOptions::new(daemon(),f.library.clone(),"read-only replacement attribution");opts.research_base=Some(f.root.parent().unwrap().to_owned());
    let mut reader=Client::connect(opts)?;assert!(!reader.capabilities().native_task_replacement);
    let held=reader.open_research_progress(f.project_id.clone(),f.generation)?.scope.context("Missing exact progress scope")?;
    for (participant,direction) in [(&f.task_id,ResearchHandoffDirection::Outgoing),(&result.new_task_id,ResearchHandoffDirection::Incoming)]{
        let history=reader.read_handoff_history(held.clone(),participant.clone(),0,16,None)?;
        assert_eq!(history.rows.len(),1);let row=&history.rows[0];assert_eq!(row.direction,direction as i32);
        assert_eq!(row.event_id,result.handoff_id);assert_eq!(row.sequence,result.sequence);assert!(row.route.is_none());
        let origin=row.owner_replacement.as_ref().context("Missing actual owner replacement attribution")?;
        assert!(origin.owner_reviewed);assert_eq!(origin.archived_source_status,result.old_status);
        assert_eq!(row.source.as_ref().unwrap().attempt_id.as_deref(),Some(result.old_attempt_id.as_str()));
        assert_eq!(row.target.as_ref().unwrap().participant_id,result.new_task_id);assert!(row.target.as_ref().unwrap().attempt_id.is_none());
        let detail=reader.read_handoff_history(held.clone(),participant.clone(),0,1,Some(result.handoff_id.clone()))?;
        assert_eq!(detail.rows[0].owner_replacement,row.owner_replacement);
    }
    reader.release_research_progress(held)?;reader.stop();Ok(())
}
#[test]
fn native_task_replacement_wrong_reverse_digest_never_mutates()->Result<()>{
    let f=task_replacement_fixture()?;
    let mut child=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-research-root").arg(&f.root).arg("--native-research-config-root").arg(&f.config).arg("--native-research-project-id").arg(&f.project_id).arg("--native-research-project-generation").arg(f.generation.to_string()).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
    fn send(w:&mut impl std::io::Write,id:u64,m:Method)->Result<()>{write_frame(w,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(m)}))})}
    fn response(r:&mut impl std::io::Read,id:u64)->Result<Reply>{let frame=read_frame(r)?.context("Missing reply")?;let Some(Direction::ApplicationResponse(v))=frame.direction else{panic!("Unexpected reverse review")};assert_eq!(v.request_id,id);v.result.context("Missing result")}
    send(&mut input,1,Method::Initialize(Initialize{protocol_version:1,client_name:"forged task replacement review".into(),host:Some(HostCapabilities{native_research_review:true,native_task_replacement_review:true,..Default::default()})}))?;
    let Reply::Capabilities(c)=response(&mut output,1)? else{panic!("Missing capabilities")};assert!(c.native_task_replacement);
    let scope=NativeResearchScope{owner_session:c.native_research_session,project_id:f.project_id.clone(),project_generation:f.generation,target:NativeResearchTarget::Manual as i32,task_id:Some(f.task_id.clone()),task_revision:Some(f.task_revision)};
    send(&mut input,2,Method::NativeResearchStatus(NativeResearchStatusRequest{scope:Some(scope)}))?;
    let Reply::NativeResearchStatus(v)=response(&mut output,2)? else{panic!("Missing status")};assert_eq!(v.can_replace,Some(true));
    let req=replacement_request(&v);send(&mut input,3,Method::NativeTaskReplacement(req.clone()))?;
    let frame=read_frame(&mut output)?.context("Missing reverse review")?;let Some(Direction::HostRequest(h))=frame.direction else{panic!("Missing host request")};
    let Some(host_request::Method::ReviewNativeTaskReplacement(v))=h.method else{panic!("Missing exact replacement review")};
    write_frame(&mut input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:h.request_id,result:Some(host_response::Result::NativeTaskReplacementDecision(NativeTaskReplacementDecision{review_id:v.review_id,request_sha256:v.request_sha256,review_sha256:"0".repeat(64),approved:true}))}))})?;
    assert!(matches!(response(&mut output,3)?,Reply::Error(e) if e.code==-32170));
    send(&mut input,4,Method::NativeTaskReplacement(req))?;assert!(matches!(response(&mut output,4)?,Reply::Error(e) if e.code==-32169));drop(input);assert!(child.wait()?.success());
    let store=StudyStore::open(&f.root.join("schedule"))?;assert!(store.task_replacement_history(&f.task_id)?.is_empty());assert_eq!(store.snapshot()?.tasks.iter().find(|t|t.id==f.task_id).unwrap().revision,f.task_revision);Ok(())
}
#[test]
#[ignore="requires frozen Node test runner and isolated real daemon fixture"]
fn native_task_replacement_vscode_cross_language()->Result<()>{
    let f=task_replacement_fixture()?;
    let entry=std::env::var_os("LITSHOP_TEST_VSCODE_NATIVE_REPLACEMENT_ENTRY").context("Set exact compiled TypeScript test runner")?;
    let status=Command::new("node").arg("--test").arg("--test-name-pattern").arg("actual native task replacement").arg(entry)
        .env("LITSHOP_TEST_NATIVE_REPLACEMENT_DAEMON",daemon()).env("LITSHOP_TEST_NATIVE_REPLACEMENT_LIBRARY",&f.library).env("LITSHOP_TEST_NATIVE_REPLACEMENT_BASE",f.root.parent().unwrap())
        .env("LITSHOP_TEST_NATIVE_REPLACEMENT_ROOT",&f.root).env("LITSHOP_TEST_NATIVE_REPLACEMENT_CONFIG",&f.config)
        .env("LITSHOP_TEST_NATIVE_REPLACEMENT_PROJECT",&f.project_id).env("LITSHOP_TEST_NATIVE_REPLACEMENT_GENERATION",f.generation.to_string()).env("LITSHOP_TEST_NATIVE_REPLACEMENT_TASK",&f.task_id)
        .status()?;
    anyhow::ensure!(status.success(),"Native task replacement TypeScript proof failed");
    let store=StudyStore::open(&f.root.join("schedule"))?;assert_eq!(store.task_replacement_history(&f.task_id)?.len(),1);Ok(())
}
