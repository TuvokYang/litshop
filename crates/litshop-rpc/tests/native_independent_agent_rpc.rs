//! Real daemon + native HostBridge review/ACP peer. Synthetic provider auth
//! only; no browser, live account, external network, or actual credentials.
#![cfg(unix)]
use anyhow::{Context,Result};
use litshop_plugins::agent_profiles::{AgentProfile,AgentRegistry};
use litshop_research::agent_chat_catalog::ChatCatalog;
use litshop_rpc::{application_request::Method,application_response::Result as Reply,client::{Client,SpawnOptions},
    frame::Direction,host_request::Method as HostMethod,host_response::Result as HostReply,*};
use std::{path::{Path,PathBuf},process::{Command,Stdio},sync::{Arc,Mutex,atomic::{AtomicBool,AtomicUsize,Ordering}},time::{Duration,Instant}};

fn daemon()->PathBuf{PathBuf::from(env!("CARGO_BIN_EXE_litshopd"))}
struct Fixture{_temp:tempfile::TempDir,library:PathBuf,config:PathBuf,workspace:PathBuf,profiles:Vec<AgentProfile>}
fn fixture()->Result<Fixture>{
    let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
    let library=root.join("library");drop(litshop_core::Library::open(&library)?);
    let config=root.join("config/litshop");let workspace=root.join("chats");
    std::fs::create_dir_all(&config)?;std::fs::create_dir_all(&workspace)?;
    let path=config.join("agent-profiles.json");let mut registry=AgentRegistry::load(&path)?;
    let mut profiles=Vec::new();
    for (name,arg) in [("Selected plain ACP","--synthetic-acp-peer-v1"),("Selected auth ACP","--synthetic-acp-auth-peer-v1")]{
        let mut p=AgentProfile::new(name.into(),daemon().canonicalize()?)?;
        p.args=vec![arg.into()];p.timeout_seconds=10;
        registry.insert(p.clone())?;profiles.push(p);
    }
    registry.save(&path)?;Ok(Fixture{_temp:temp,library,config,workspace,profiles})
}
#[derive(Default)]
struct Decisions{
    approve:AtomicBool,auth:AtomicBool,action_calls:AtomicUsize,auth_calls:AtomicUsize,
    projected:Mutex<Vec<String>>,
}
struct NativeHost(Arc<Decisions>);
impl HostBridge for NativeHost{
    fn capabilities(&self)->HostCapabilities{HostCapabilities{independent_chat_owner:true,native_independent_agent_review:true,native_independent_agent_auth:true,..Default::default()}}
    fn preview_capability(&mut self,_:DocumentKind)->PreviewAvailability{PreviewAvailability::Unsupported}
    fn review_native_independent_action(&mut self,review:&ReviewNativeIndependentAgentAction)->bool{
        self.0.action_calls.fetch_add(1,Ordering::SeqCst);
        if let Some(launch)=&review.launch{
            assert!(launch.profile_name.starts_with("Selected "));
            assert!(launch.program.ends_with("litshopd")&&launch.executable_sha256.len()==64);
            assert!(launch.workspace.ends_with("/workspace")&&launch.working_directory.is_none());
            assert!(launch.environment_refs.is_empty()&&!launch.os_contained);
            assert_eq!(launch.argv.len(),1);assert!(launch.argv[0].starts_with("--synthetic-acp-"));
            assert!(!launch.network_summary.is_empty());assert!(launch.config_choices.is_empty());
        }
        if let Some(projected)=&review.projected_text{self.0.projected.lock().unwrap().push(projected.clone());}
        self.0.approve.load(Ordering::SeqCst)
    }
    fn review_native_independent_auth(&mut self,review:&ReviewNativeIndependentAgentAuth)->Option<String>{
        self.0.auth_calls.fetch_add(1,Ordering::SeqCst);
        assert_eq!(review.choices.len(),1,"terminal auth must not be offered");
        assert_eq!(review.choices[0].name,"Synthetic owner authentication");
        assert!(uuid::Uuid::parse_str(&review.choices[0].selection_id).is_ok());
        assert_ne!(review.choices[0].selection_id,"fixture-native-auth-method");
        self.0.auth.load(Ordering::SeqCst).then(||review.choices[0].selection_id.clone())
    }
}
fn options(lib:&Path)->SpawnOptions{let mut options=SpawnOptions::new(daemon(),lib.to_owned(),"native owner ACP acceptance");options.timeout=Duration::from_secs(20);options}
fn control(state:&IndependentAgentStatus,op:IndependentAgentOperation,text:Option<&str>,profile:Option<NativeIndependentProfileRef>)->NativeIndependentControlRequest{
    NativeIndependentControlRequest{owner_session:state.owner_session.clone(),view_id:state.view_id.clone(),chat_id:state.chat_id.clone(),expected_catalog_revision:state.catalog_revision,
        session_epoch:state.session_epoch.clone(),active_turn:state.active_turn,operation:op as i32,text:text.map(str::to_owned),profile}
}
fn selected(list:&NativeIndependentProfiles,name:&str)->NativeIndependentProfileRef{
    let p=list.profiles.iter().find(|p|p.name==name).unwrap();
    NativeIndependentProfileRef{list_id:list.list_id.clone(),selection_id:p.selection_id.clone(),expected_profile_revision:p.profile_revision}
}
fn status(client:&mut Client,id:&str,epoch:Option<String>)->Result<IndependentAgentStatus>{
    client.native_independent_status(id,epoch)?.state.context("Native state missing")
}
fn wait(client:&mut Client,id:&str,epoch:Option<String>,f:impl Fn(&IndependentAgentStatus)->bool)->Result<IndependentAgentStatus>{
    let deadline=Instant::now()+Duration::from_secs(30);
    loop{
        let s=status(client,id,epoch.clone())?;
        if f(&s){return Ok(s)}
        assert_ne!(s.phase,IndependentAgentPhase::Failed as i32,"Native actor unexpectedly failed");
        assert!(!s.archive_failed,"Native archive failed");
        anyhow::ensure!(Instant::now()<deadline,"Native runtime phase or actual receipt did not arrive");
        std::thread::sleep(Duration::from_millis(20));
    }
}
#[test]
fn actual_native_rpc_owner_review_launch_send_cancel_and_provider_auth()->Result<()>{
    let f=fixture()?;let decisions=Arc::new(Decisions::default());
    let mut ordinary=Client::connect_with_host(options(&f.library),Box::new(NativeHost(decisions.clone())))?;
    assert!(!ordinary.capabilities().native_independent_agent_owner&&!ordinary.capabilities().native_independent_agent_auth);
    assert!(ordinary.native_independent_profiles().is_err());ordinary.stop();
    assert_eq!(decisions.action_calls.load(Ordering::SeqCst),0);
    let mut owner=Client::connect_with_native_independent_agent(options(&f.library),Box::new(NativeHost(decisions.clone())),f.config.clone(),Some(f.workspace.clone()))?;
    assert!(owner.capabilities().native_independent_agent_owner&&owner.capabilities().native_independent_agent_auth);
    assert!(!owner.capabilities().independent_agent_runtime&&!owner.capabilities().agent_runtime_bridge);
    let chat=ChatCatalog::new_id();owner.native_create_independent_chat(chat.clone())?;
    let list=owner.native_independent_profiles()?;assert_eq!(list.profiles.len(),2);
    assert!(list.profiles.iter().all(|p|f.profiles.iter().all(|saved|p.selection_id!=saved.id)));
    let old=selected(&list,"Selected plain ACP");
    let list=owner.native_independent_profiles()?;
    let plain=selected(&list,"Selected plain ACP");
    let auth=selected(&list,"Selected auth ACP");
    let idle=status(&mut owner,&chat,None)?;
    assert!(idle.can_start&&!idle.can_send);
    assert!(owner.native_independent_control(control(&idle,IndependentAgentOperation::Start,None,Some(old))).is_err());
    assert_eq!(decisions.action_calls.load(Ordering::SeqCst),0);
    let idle=status(&mut owner,&chat,None)?;
    let rejected=control(&idle,IndependentAgentOperation::Start,None,Some(plain.clone()));
    assert!(owner.native_independent_control(rejected.clone()).is_err());
    assert_eq!(decisions.action_calls.load(Ordering::SeqCst),1);
    let db=ChatCatalog::open_readonly(&f.config.join("research-chats.sqlite3"))?;
    assert!(db.get(&chat)?.unwrap().body.messages.is_empty());
    decisions.approve.store(true,Ordering::SeqCst);
    assert!(owner.native_independent_control(rejected).is_err(),"Owner review must be one use");
    assert_eq!(decisions.action_calls.load(Ordering::SeqCst),1);
    let idle=status(&mut owner,&chat,None)?;
    let launch=owner.native_independent_control(control(&idle,IndependentAgentOperation::Start,None,Some(plain)))?;
    let epoch=launch.session_epoch.context("Native launch epoch missing")?;
    let ready=wait(&mut owner,&chat,Some(epoch.clone()),|s|s.can_send)?;
    // Wrong epoch or revision must fail before reverse review.
    let call_count=decisions.action_calls.load(Ordering::SeqCst);
    let mut stale=control(&ready,IndependentAgentOperation::Send,Some("must not send"),None);
    stale.session_epoch=Some(uuid::Uuid::new_v4().to_string());
    assert!(owner.native_independent_control(stale).is_err());
    assert_eq!(decisions.action_calls.load(Ordering::SeqCst),call_count);
    let ready=status(&mut owner,&chat,Some(epoch.clone()))?;
    decisions.approve.store(false,Ordering::SeqCst);
    assert!(owner.native_independent_control(control(&ready,IndependentAgentOperation::Send,Some("denied ordinary text"),None)).is_err());
    assert!(db.get(&chat)?.unwrap().body.messages.is_empty());
    decisions.approve.store(true,Ordering::SeqCst);
    let ready=status(&mut owner,&chat,Some(epoch.clone()))?;
    let synthetic="sk-proj-SyntheticCode0123456789Example";
    let sent=owner.native_independent_control(control(&ready,IndependentAgentOperation::Send,Some(&format!("native owner {synthetic}")),None))?;
    assert!(sent.admitted_turn.is_some()&&sent.history_persisted);
    let complete=wait(&mut owner,&chat,Some(epoch.clone()),|s|s.can_send&&s.last_outcome==IndependentAgentOutcome::Completed as i32)?;
    assert_eq!(complete.message_count,2);
    assert!(decisions.projected.lock().unwrap().iter().any(|p|p.contains("******")&&!p.contains(synthetic)));
    let saved=db.get(&chat)?.unwrap().body.messages;
    assert_eq!(saved.len(),2);assert!(saved.iter().all(|(_,m)|!m.contains(synthetic)));
    let second=owner.native_independent_control(control(&complete,IndependentAgentOperation::Send,Some("cancel real wire turn"),None))?;
    let turn=second.admitted_turn.unwrap();
    let running=wait(&mut owner,&chat,Some(epoch.clone()),|s|s.active_turn==Some(turn)&&s.can_stop&&s.active_agent_text.is_some())?;
    owner.native_independent_control(control(&running,IndependentAgentOperation::Stop,None,None))?;
    let cancelled=wait(&mut owner,&chat,Some(epoch.clone()),|s|s.can_send&&s.last_outcome==IndependentAgentOutcome::Cancelled as i32)?;
    let count=cancelled.message_count;
    owner.native_independent_control(control(&cancelled,IndependentAgentOperation::Close,None,None))?;
    let closed=wait(&mut owner,&chat,Some(epoch.clone()),|s|s.worker_reaped&&s.can_start)?;
    assert_eq!(closed.message_count,count);

    // Actual provider auth exchange. Merely polling with no epoch does not
    // ask the native host to authorize an authentication method.
    let launched=owner.native_independent_control(control(&closed,IndependentAgentOperation::Start,None,Some(auth.clone())))?;
    let auth_epoch=launched.session_epoch.unwrap();assert_ne!(auth_epoch,epoch);
    std::thread::sleep(Duration::from_millis(100));
    let _=status(&mut owner,&chat,None)?;
    assert_eq!(decisions.auth_calls.load(Ordering::SeqCst),0);
    decisions.auth.store(true,Ordering::SeqCst);
    let ready=wait(&mut owner,&chat,Some(auth_epoch.clone()),|s|s.can_send)?;
    assert_eq!(decisions.auth_calls.load(Ordering::SeqCst),1);
    assert_eq!(ready.message_count,count,"saved display history must not be replayed");
    owner.native_independent_control(control(&ready,IndependentAgentOperation::Close,None,None))?;
    let closed=wait(&mut owner,&chat,Some(auth_epoch),|s|s.worker_reaped&&s.can_start)?;

    // Explicit decline of another auth request terminates the exact actor.
    decisions.auth.store(false,Ordering::SeqCst);
    let denied_epoch=owner.native_independent_control(control(&closed,IndependentAgentOperation::Start,None,Some(auth)))?.session_epoch.unwrap();
    let until=Instant::now()+Duration::from_secs(20);
    let failed=loop{
        let state=status(&mut owner,&chat,Some(denied_epoch.clone()))?;
        if state.worker_reaped&&state.phase==IndependentAgentPhase::Failed as i32{break state}
        anyhow::ensure!(Instant::now()<until,"Declined native authentication must cancel and reap the exact actor");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(decisions.auth_calls.load(Ordering::SeqCst),2);
    assert_eq!(failed.message_count,count);
    owner.stop();
    let saved=ChatCatalog::open_readonly(&f.config.join("research-chats.sqlite3"))?;
    assert_eq!(saved.get(&chat)?.unwrap().body.messages.len(),count as usize);
    assert!(saved.get(&chat)?.unwrap().body.messages.iter().all(|(_,m)|!m.contains(synthetic)));
    Ok(())
}

#[test]
fn forged_reverse_decision_cannot_start_real_provider()->Result<()>{
    let f=fixture()?;
    let mut child=Command::new(daemon()).arg("--library").arg(&f.library).arg("--native-independent-agent-root").arg(&f.config)
        .arg("--independent-chat-workspace-base").arg(&f.workspace).env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
    let mut id=0u64;
    fn request(input:&mut impl std::io::Write,id:&mut u64,method:Method)->Result<()>{
        *id+=1;write_frame(input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:*id,method:Some(method)}))})
    }
    fn reply(output:&mut impl std::io::Read,id:u64)->Result<Reply>{
        let frame=read_frame(output)?.context("Native reply missing")?;
        let Some(Direction::ApplicationResponse(r))=frame.direction else{panic!("Unexpected reverse review")};
        assert_eq!(r.request_id,id);r.result.context("Native result missing")
    }
    request(&mut input,&mut id,Method::Initialize(Initialize{protocol_version:1,client_name:"explicit native owner proof".into(),
        host:Some(HostCapabilities{independent_chat_owner:true,native_independent_agent_review:true,..Default::default()})}))?;
    let Reply::Capabilities(caps)=reply(&mut output,id)? else{panic!("Native capability missing")};
    assert!(caps.native_independent_agent_owner);
    let chat=ChatCatalog::new_id();
    request(&mut input,&mut id,Method::CreateIndependentChat(CreateIndependentChat{owner_session:caps.independent_chat_session,chat_id:chat.clone()}))?;
    assert!(matches!(reply(&mut output,id)?,Reply::IndependentChatCreated(_)));
    request(&mut input,&mut id,Method::NativeIndependentProfiles(NativeIndependentProfilesRequest{owner_session:caps.native_independent_agent_session.clone()}))?;
    let Reply::NativeIndependentProfiles(list)=reply(&mut output,id)? else{panic!("Native profile missing")};
    request(&mut input,&mut id,Method::NativeIndependentStatus(NativeIndependentStatusRequest{owner_session:caps.native_independent_agent_session,chat_id:chat.clone(),expected_epoch:None}))?;
    let Reply::NativeIndependentStatus(state)=reply(&mut output,id)? else{panic!("Native status missing")};
    let req=control(&state.state.unwrap(),IndependentAgentOperation::Start,None,Some(selected(&list,"Selected plain ACP")));
    request(&mut input,&mut id,Method::NativeIndependentControl(req.clone()))?;
    let reverse=read_frame(&mut output)?.context("Native owner review missing")?;
    let Some(Direction::HostRequest(h))=reverse.direction else{panic!("Unexpected native review direction")};
    let Some(HostMethod::ReviewNativeIndependentAction(review))=h.method else{panic!("Native action review missing")};
    // Raw owner flag + an approved Boolean is not sufficient: the decision
    // must bind the exact native reverse receipt/digests.
    write_frame(&mut input,&Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:h.request_id,
        result:Some(HostReply::NativeIndependentActionDecision(NativeIndependentAgentDecision{review_id:review.review_id,
            request_sha256:"0".repeat(64),review_sha256:review.review_sha256,approved:true}))}))})?;
    assert!(matches!(reply(&mut output,id)?,Reply::Error(e) if e.code==-32142));
    request(&mut input,&mut id,Method::NativeIndependentControl(req))?;
    assert!(matches!(reply(&mut output,id)?,Reply::Error(_)),"Forged approval must consume the view");
    drop(input);assert!(child.wait()?.success());
    let db=ChatCatalog::open_readonly(&f.config.join("research-chats.sqlite3"))?;
    assert!(db.get(&chat)?.unwrap().body.messages.is_empty());
    Ok(())
}

#[test]
fn raw_owner_claim_or_startup_flag_alone_never_enables_native_execution()->Result<()>{
    let f=fixture()?;
    for (startup,claim) in [(false,true),(true,false)]{
        let mut command=Command::new(daemon());command.arg("--library").arg(&f.library);
        command.arg(if startup{"--native-independent-agent-root"}else{"--independent-chat-root"}).arg(&f.config);
        let mut child=command.env_clear().env("XDG_CONFIG_HOME",f.config.parent().unwrap())
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut input=child.stdin.take().unwrap();let mut output=child.stdout.take().unwrap();
        let mut exchange=|id,method|->Result<Reply>{
            write_frame(&mut input,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))})?;
            let frame=read_frame(&mut output)?.context("Reply missing")?;
            let Some(Direction::ApplicationResponse(response))=frame.direction else{panic!("Unexpected reverse approval")};
            assert_eq!(response.request_id,id);response.result.context("Result missing")
        };
        let Reply::Capabilities(c)=exchange(1,Method::Initialize(Initialize{protocol_version:1,client_name:"untrusted capability fixture".into(),
            host:Some(HostCapabilities{independent_chat_owner:true,native_independent_agent_review:claim,native_independent_agent_auth:claim,..Default::default()})}))? else{panic!("Capabilities missing")};
        assert!(c.independent_chat_read&&!c.native_independent_agent_owner&&!c.native_independent_agent_auth&&c.native_independent_agent_session.is_empty());
        assert!(matches!(exchange(2,Method::NativeIndependentProfiles(NativeIndependentProfilesRequest{owner_session:c.independent_chat_session.clone()}))?,Reply::Error(e) if e.code==-32140));
        assert!(matches!(exchange(3,Method::NativeIndependentControl(NativeIndependentControlRequest{owner_session:c.independent_chat_session.clone(),..Default::default()}))?,Reply::Error(e) if e.code==-32140));
        drop(exchange);drop(input);assert!(child.wait()?.success());
    }
    assert!(!f.config.join("research-chats.sqlite3").exists());
    Ok(())
}
