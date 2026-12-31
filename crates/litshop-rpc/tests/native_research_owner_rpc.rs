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
struct Host{approve:Arc<AtomicBool>,reviews:Arc<AtomicUsize>}
impl HostBridge for Host{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{native_research_review:true,..Default::default()}}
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
        let Reply::Capabilities(v)=exchange(1,Method::Initialize(Initialize{protocol_version:1,client_name:"forged native research claim".into(),host:Some(HostCapabilities{native_research_review:claim,..Default::default()})}))? else{panic!("Capabilities missing")};assert!(!v.native_research_owner&&v.native_research_session.is_empty());assert!(StudyStore::open(&f.root.join("schedule")).is_ok());for (id,method) in [(2,Method::NativeResearchProfiles(NativeResearchProfilesRequest{scope:None})),(3,Method::NativeResearchStatus(NativeResearchStatusRequest{scope:None})),(4,Method::NativeResearchHistory(NativeResearchHistoryRequest::default())),(5,Method::NativeResearchControl(NativeResearchControlRequest::default()))]{assert!(matches!(exchange(id,method)?,Reply::Error(e) if e.code==-32150),"Native capability gate must deny before parsing or reverse review");}drop(exchange);drop(input);assert!(child.wait()?.success());}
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
    for reclaim in [false,true]{let f=if reclaim{reclaim_fixture()?}else{fixture()?};
        let status=Command::new("node").arg("--test").arg("--test-name-pattern=actual native research daemon").arg(&entry)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_DAEMON",daemon()).env("LITSHOP_TEST_NATIVE_RESEARCH_LIBRARY",&f.library)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_BASE",f.root.parent().unwrap()).env("LITSHOP_TEST_NATIVE_RESEARCH_ROOT",&f.root)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_CONFIG",&f.config).env("LITSHOP_TEST_NATIVE_RESEARCH_PROJECT",&f.project_id)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_GENERATION",f.generation.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_TASK",&f.task_id)
            .env("LITSHOP_TEST_NATIVE_RESEARCH_TASK_REVISION",f.task_revision.to_string()).env("LITSHOP_TEST_NATIVE_RESEARCH_RECLAIM",if reclaim{"1"}else{"0"}).status()?;
        assert!(status.success(),"Actual VS Code native Research client fixture failed");
        let store=StudyStore::open(&f.root.join("schedule"))?;
        if reclaim{assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Pending);assert_eq!(store.dashboard()?.timelines[&f.task_id].attempt_count,1);}
        else{assert_eq!(store.snapshot()?.tasks[0].status,TaskStatus::Succeeded);assert_eq!(store.snapshot()?.tasks[0].revision,f.task_revision);}
    }
    Ok(())
}
