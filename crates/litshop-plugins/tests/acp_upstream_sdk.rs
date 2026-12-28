// Explicit opt-in integration test: uses local pinned official SDK fixture.
// Requires no external ACP provider, account, or network after installation.
use litshop_plugins::{acp::{AcpAttach,AcpClient,AcpConfigChoice,AcpEvent,AcpRemoteError},acp_sessions::{SessionManager,SessionPhase,SavedConversation,HistoryRestoreBlock},agent_profiles::AgentProfile};
use serde_json::{json,Value};
use std::{path::{Path,PathBuf},time::{Duration,Instant},thread,fs};
fn profile(root:&Path, auth:bool, stable_cwd:bool)->AgentProfile{
    let node=PathBuf::from(std::env::var_os("LIT_ACP_SDK_NODE").expect("set exact local Node executable"));
    let fixture=PathBuf::from(std::env::var_os("LIT_ACP_SDK_FIXTURE").expect("set local pinned fixture agent.mjs"));
    let fixture=fixture.canonicalize().unwrap();
    let mut p=AgentProfile::new("Owned upstream SDK fixture".into(),node).unwrap();
    p.timeout_seconds=20;
    let state=root.join("state");fs::create_dir_all(&state).unwrap();
    let cwd=root.join("cwd");fs::create_dir_all(&cwd).unwrap();
    if stable_cwd {p.cwd=Some(cwd);}
    p.args=vec![fixture.to_str().unwrap().into(),state.to_str().unwrap().into()];
    if auth{p.args.push("--fixture-auth".into());}
    p
}
fn record(root:&Path,id:&str)->Value{
    serde_json::from_slice(&fs::read(root.join("state").join(format!("{id}.json"))).unwrap()).unwrap()
}
fn wait(m:&SessionManager,id:&str,phase:SessionPhase){
    // The unoptimized test build repeatedly hashes the real Node executable.
    // Managed workspace checks add several full rehashes before Ready.
    let until=Instant::now()+Duration::from_secs(120);
    loop{
       let status=m.status(id).unwrap();
       if status.phase==phase{return}
       assert!(!matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed),"unexpected terminal state {status:?}");
       assert!(Instant::now()<until,"deadline {status:?}");
       thread::sleep(Duration::from_millis(10));
    }
}
fn forget(m:&mut SessionManager,id:&str){
    let until=Instant::now()+Duration::from_secs(3);
    while m.forget_closed(id).is_err(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(10));}
}
#[test]
#[ignore="requires explicit local official SDK test fixture"]
fn official_sdk_v1_initialize_consent_config_stream_denial_load_resume(){
    let tmp=tempfile::tempdir().unwrap();
    let p=profile(tmp.path(),true,true);let review=p.review().unwrap();
    assert!(AcpClient::spawn_reviewed(&review,false).is_err());
    let mut c=AcpClient::spawn_reviewed(&review,true).unwrap();
    assert_eq!(c.initialize().unwrap()["protocolVersion"],1);
    assert_eq!(c.new_session().unwrap_err().downcast_ref::<AcpRemoteError>().unwrap().code,-32000);
    let operation=AcpAttach::New{choices:vec![
      AcpConfigChoice{config_id:"model".into(),value:json!("local-large"),kind:None},
      AcpConfigChoice{config_id:"safe".into(),value:json!(true),kind:Some("boolean".into())},
    ]};
    assert!(c.attach_with_native_consent(operation.clone(),|methods|{assert_eq!(methods[0].id,"fixture-consent");None}).is_err());
    assert!(c.attach_with_native_consent(operation.clone(),|_|Some("not-offered".into())).is_err());
    let session=c.attach_with_native_consent(operation,|methods|Some(methods[0].id.clone())).unwrap();
    let id=session.session_id;
    assert_eq!(session.state["configOptions"][0]["currentValue"],"local-large");
    assert_eq!(session.state["configOptions"][1]["currentValue"],true);
    let changed=c.set_config_option(&id,AcpConfigChoice{config_id:"safe".into(),value:json!(false),kind:Some("boolean".into())}).unwrap();
    assert_eq!(changed["configOptions"][1]["currentValue"],false);
    let mut events=Vec::new();
    let result=c.prompt_with_events(&id,"only approved source",|e|events.push(e)).unwrap();
    assert_eq!(result.text,"sdk:only approved source");
    assert_eq!(result.stop_reason,"end_turn");
    assert!(events.iter().any(|e|matches!(e,AcpEvent::ToolStatus{..})));
    let visible=serde_json::to_string(&events).unwrap();
    assert!(!visible.contains("DO_NOT_SHOW"));
    assert!(c.prompt("unattached-owned-id","must not send").is_err());
    c.close_session(&id).unwrap();
    assert!(c.prompt(&id,"closed must not send").is_err());
    // Explicit load and resume validate session cwd and differ in replay.
    let mut replay=Vec::new();c.load_session(&id,|e|replay.push(e)).unwrap();
    assert!(replay.iter().any(|e|matches!(e,AcpEvent::UserText{text} if text=="only approved source")));
    assert!(replay.iter().any(|e|matches!(e,AcpEvent::AgentText{text} if text=="sdk explicit replay")));
    c.close_session(&id).unwrap();
    c.resume_session(&id).unwrap();
    assert_eq!(c.prompt(&id,"after explicit resume").unwrap().text,"sdk:after explicit resume");
    assert_eq!(record(tmp.path(),&id)["turns"],json!(["only approved source","after explicit resume"]));
    c.close_session(&id).unwrap();
}
#[test]
#[ignore="requires explicit local official SDK test fixture"]
fn official_sdk_v1_independent_children_cancel_and_exact_local_history(){
    let tmp=tempfile::tempdir().unwrap();let p=profile(tmp.path(),false,true);
    let review=p.review().unwrap();let mut m=SessionManager::new();
    m.open_new("a".into(),review.clone(),vec![],true,|_|None).unwrap();
    m.open_new("b".into(),review.clone(),vec![],true,|_|None).unwrap();
    wait(&m,"a",SessionPhase::Ready);wait(&m,"b",SessionPhase::Ready);
    let a_id=m.status("a").unwrap().remote_id.unwrap();let b_id=m.status("b").unwrap().remote_id.unwrap();
    assert_ne!(a_id,b_id);
    let a=m.send("a","WAIT only A".into(),true).unwrap();
    let until=Instant::now()+Duration::from_secs(10);
    loop{
      let changes=m.drain_updates("a").unwrap();
      assert!(changes.iter().all(|e|e.local_id=="a"));
      if changes.iter().any(|e|matches!(&e.event,AcpEvent::AgentText{text} if text=="waiting:WAIT only A")){break}
      assert!(Instant::now()<until);
      thread::sleep(Duration::from_millis(10));
    }
    let b=m.send("b","only B".into(),true).unwrap();wait(&m,"b",SessionPhase::Ready);
    assert_eq!(m.status("a").unwrap().phase,SessionPhase::Running);
    assert_eq!(m.last_turn("b").unwrap().turn,b);
    assert_eq!(m.last_turn("b").unwrap().result.text,"sdk:only B");
    assert!(m.cancel("a",a+1).is_err());
    m.cancel("a",a).unwrap();wait(&m,"a",SessionPhase::Ready);
    let result=m.last_turn("a").unwrap().result;
    assert_eq!(result.stop_reason,"cancelled");assert!(!result.text.contains("DO_NOT_SHOW"));
    let after=m.send("a","only A after cancel".into(),true).unwrap();
    assert!(m.cancel("a",a).is_err());
    wait(&m,"a",SessionPhase::Ready);assert_eq!(m.last_turn("a").unwrap().turn,after);
    assert_eq!(record(tmp.path(),&a_id)["turns"],json!(["WAIT only A","only A after cancel"]));
    assert_eq!(record(tmp.path(),&b_id)["turns"],json!(["only B"]));
    let history=m.history("a").unwrap();let save=tmp.path().join("history.json");
    assert_eq!(history.format,2);assert_eq!(history.binding.cwd_fingerprint.as_deref(),review.cwd_fingerprint());
    history.save_new(&save,true).unwrap();
    fs::write(tmp.path().join("cwd").join("agent-output.txt"),"synthetic content change").unwrap();
    assert_eq!(p.review().unwrap().cwd_fingerprint(),review.cwd_fingerprint());
    let mut changed=p.clone();changed.revision+=1;
    assert!(m.open_saved(SavedConversation::read(&save).unwrap(),changed.review().unwrap(),false,true,|_|None).is_err());
    m.close("a").unwrap();wait(&m,"a",SessionPhase::Closed);forget(&mut m,"a");
    // B remains live even when A reconnects.
    m.open_saved(SavedConversation::read(&save).unwrap(),review.clone(),false,true,|_|None).unwrap();
    wait(&m,"a",SessionPhase::Ready);
    assert!(m.drain_updates("a").unwrap().iter().any(|e|matches!(&e.event,AcpEvent::AgentText{text} if text=="sdk explicit replay")));
    assert_eq!(record(tmp.path(),&a_id)["turns"],json!(["WAIT only A","only A after cancel"]));
    m.close("a").unwrap();wait(&m,"a",SessionPhase::Closed);forget(&mut m,"a");
    m.open_saved(SavedConversation::read(&save).unwrap(),review.clone(),true,true,|_|None).unwrap();
    wait(&m,"a",SessionPhase::Ready);assert!(m.drain_updates("a").unwrap().is_empty());
    let next=m.send("a","A resumed without replay".into(),true).unwrap();assert!(next>after);
    wait(&m,"a",SessionPhase::Ready);
    m.send("b","B still active".into(),true).unwrap();wait(&m,"b",SessionPhase::Ready);
    assert_eq!(record(tmp.path(),&a_id)["turns"],json!(["WAIT only A","only A after cancel","A resumed without replay"]));
    assert_eq!(record(tmp.path(),&b_id)["turns"],json!(["only B","B still active"]));
    m.close("a").unwrap();m.close("b").unwrap();wait(&m,"a",SessionPhase::Closed);wait(&m,"b",SessionPhase::Closed);forget(&mut m,"a");forget(&mut m,"b");
    let persisted=SavedConversation::read(&save).unwrap();
    let mut legacy=serde_json::to_value(&persisted).unwrap();legacy["format"]=json!(1);
    legacy["binding"].as_object_mut().unwrap().remove("cwd_fingerprint");
    let legacy_file=tmp.path().join("legacy.json");fs::write(&legacy_file,serde_json::to_vec(&legacy).unwrap()).unwrap();
    let local=SavedConversation::read(&legacy_file).unwrap();local.save_new(&tmp.path().join("legacy-export.json"),true).unwrap();
    for resume in [false,true] {
        let err=m.open_saved(local.clone(),review.clone(),resume,true,|_|panic!("legacy cannot auth")).unwrap_err();
        assert_eq!(err.downcast_ref::<HistoryRestoreBlock>(),Some(&HistoryRestoreBlock::Legacy));
    }
    // The strict SDK fixture would accept the byte-identical cwd string;
    // host's durable native identity must reject the replacement before attach.
    let cwd=tmp.path().join("cwd");fs::rename(&cwd,tmp.path().join("old-cwd")).unwrap();fs::create_dir(&cwd).unwrap();
    let replacement=p.review().unwrap();assert_eq!(review.cwd(),replacement.cwd());assert_ne!(review.cwd_fingerprint(),replacement.cwd_fingerprint());
    for current in [review.clone(),replacement] {
        for resume in [false,true] {
            let err=m.open_saved(persisted.clone(),current.clone(),resume,true,|_|panic!("replaced cwd cannot auth")).unwrap_err();
            assert_eq!(err.downcast_ref::<HistoryRestoreBlock>(),Some(&HistoryRestoreBlock::DirectoryChanged));
            assert!(m.status("a").is_none());
        }
    }
    assert_eq!(record(tmp.path(),&a_id)["turns"],json!(["WAIT only A","only A after cancel","A resumed without replay"]));
}
#[test]
#[ignore="requires explicit local official SDK test fixture"]
fn official_sdk_v1_temporary_cwd_history_cannot_reattach_after_new_process(){
    let tmp=tempfile::tempdir().unwrap();let p=profile(tmp.path(),false,false);let review=p.review().unwrap();
    let mut c=AcpClient::spawn_reviewed(&review,true).unwrap();c.initialize().unwrap();let id=c.new_session().unwrap();
    let original=record(tmp.path(),&id)["cwd"].as_str().unwrap().to_owned();
    c.close_session(&id).unwrap();drop(c);assert!(!Path::new(&original).exists());
    // Limitation: default temporary working dir changes on each process, and
    // strict ACP load/resume agents reject the different cwd. No path rewrite
    // or silent new session. Configure stable, explicitly reviewed cwd first.
    let mut next=AcpClient::spawn_reviewed(&review,true).unwrap();next.initialize().unwrap();
    for op in [AcpAttach::Load{session_id:id.clone()},AcpAttach::Resume{session_id:id.clone()}] {
       let err=next.attach_with_native_consent(op,|_|None).unwrap_err();
       assert_eq!(err.downcast_ref::<AcpRemoteError>().unwrap().code,-32602);
       assert!(next.session_state(&id).is_none());
    }
}

#[cfg(target_os="linux")]
#[test]
#[ignore="requires explicit local official SDK test fixture"]
fn official_sdk_v1_managed_history_reacquires_exact_workspace_and_lease(){
    use litshop_plugins::managed_workspace::{WorkspacePreview,ManagedLease};
    use std::os::unix::fs::DirBuilderExt;
    let tmp=tempfile::Builder::new().prefix(".managed-sdk-")
        .tempdir_in(std::env::current_dir().unwrap().canonicalize().unwrap()).unwrap();
    let root=tmp.path().join("private");
    let library=tmp.path().join("library");
    for dir in [&root,&library] {fs::DirBuilder::new().mode(0o700).create(dir).unwrap();}
    // Auth is local to the owned fixture. Every new child requires renewed
    // consent; load/resume both use the pinned SDK's stable v1 handlers.
    let p=profile(tmp.path(),true,false);
    let review=p.review().unwrap();
    let mut m=SessionManager::new();
    let preview=WorkspacePreview::new(&root,&library,review.clone()).unwrap();
    let workspace_id=preview.id();
    let cwd=preview.proposed_path();
    m.open_new_managed("managed".into(),review.clone(),preview,vec![],true,|methods|{
        assert_eq!(methods[0].id,"fixture-consent");Some(methods[0].id.clone())
    }).unwrap();
    wait(&m,"managed",SessionPhase::Ready);
    let id=m.status("managed").unwrap().remote_id.unwrap();
    assert_eq!(record(tmp.path(),&id)["cwd"],json!(cwd));
    fs::write(cwd.join("persistent-marker"),b"synthetic").unwrap();
    let turn=m.send("managed","approved initial turn".into(),true).unwrap();
    wait(&m,"managed",SessionPhase::Ready);
    let h=m.history("managed").unwrap();
    assert_eq!(h.format,3);
    assert_eq!(h.binding.managed.as_ref().unwrap().workspace_id,workspace_id);
    assert_eq!(h.remote_id,id);
    assert!(h.preview_managed_restore(&root,&library,review.clone()).is_err());
    assert!(ManagedLease::reopen(&root,&library,&workspace_id,&review,true).is_err());
    let save=tmp.path().join("history.json");h.save_new(&save,true).unwrap();
    assert!(!fs::read_to_string(&save).unwrap().contains(cwd.to_str().unwrap()));
    m.close("managed").unwrap();wait(&m,"managed",SessionPhase::Closed);forget(&mut m,"managed");
    // Recreate the manager to exercise persisted history rather than in-memory
    // remote state retained by the original session actor.
    drop(m);let mut m=SessionManager::new();
    let h=SavedConversation::read(&save).unwrap();
    assert!(m.open_saved(h.clone(),review.clone(),false,true,|_|panic!("must not attach")).is_err());
    let mut forged=h.clone();forged.remote_id="different-session".into();
    assert!(forged.preview_managed_restore(&root,&library,review.clone()).is_err());
    let denied=h.preview_managed_restore(&root,&library,review.clone()).unwrap();
    assert!(m.open_saved_managed(h.clone(),review.clone(),denied,false,false,|_|panic!("must not attach")).is_err());
    let load=h.preview_managed_restore(&root,&library,review.clone()).unwrap();
    assert_eq!(load.proposed_path(),cwd);
    m.open_saved_managed(h.clone(),review.clone(),load,false,true,|methods|Some(methods[0].id.clone())).unwrap();
    wait(&m,"managed",SessionPhase::Ready);
    assert_eq!(m.status("managed").unwrap().remote_id.as_deref(),Some(id.as_str()));
    let events=m.drain_updates("managed").unwrap();
    assert!(events.iter().any(|e|matches!(&e.event,AcpEvent::AgentText{text} if text=="sdk explicit replay")));
    assert!(events.iter().any(|e|matches!(&e.event,AcpEvent::UserText{text} if text=="approved initial turn")));
    assert_eq!(m.history("managed").unwrap().turns.len(),1);
    assert!(ManagedLease::reopen(&root,&library,&workspace_id,&review,true).is_err());
    assert_eq!(record(tmp.path(),&id)["turns"],json!(["approved initial turn"]));
    let load_turn=m.send("managed","approved after load".into(),true).unwrap();
    assert!(load_turn>turn);wait(&m,"managed",SessionPhase::Ready);
    let h2=m.history("managed").unwrap();assert_eq!(h2.binding,h.binding);
    let save2=tmp.path().join("history2.json");h2.save_new(&save2,true).unwrap();
    m.close("managed").unwrap();wait(&m,"managed",SessionPhase::Closed);forget(&mut m,"managed");
    drop(m);let mut m=SessionManager::new();
    let h2=SavedConversation::read(&save2).unwrap();
    let resume=h2.preview_managed_restore(&root,&library,review.clone()).unwrap();
    assert_eq!(resume.proposed_path(),cwd);
    m.open_saved_managed(h2.clone(),review.clone(),resume,true,true,|methods|Some(methods[0].id.clone())).unwrap();
    wait(&m,"managed",SessionPhase::Ready);
    assert!(m.drain_updates("managed").unwrap().is_empty());
    assert_eq!(m.status("managed").unwrap().remote_id.as_deref(),Some(id.as_str()));
    assert_eq!(record(tmp.path(),&id)["cwd"],json!(cwd));
    assert_eq!(fs::read(cwd.join("persistent-marker")).unwrap(),b"synthetic");
    assert!(ManagedLease::reopen(&root,&library,&workspace_id,&review,true).is_err());
    let resume_turn=m.send("managed","approved after resume".into(),true).unwrap();
    assert!(resume_turn>load_turn);wait(&m,"managed",SessionPhase::Ready);
    assert_eq!(record(tmp.path(),&id)["turns"],json!(["approved initial turn","approved after load","approved after resume"]));
    assert_eq!(m.history("managed").unwrap().binding,h.binding);
    m.close("managed").unwrap();wait(&m,"managed",SessionPhase::Closed);forget(&mut m,"managed");
    let stale=h2.preview_managed_restore(&root,&library,review.clone()).unwrap();
    fs::rename(&cwd,cwd.with_file_name("retained-original")).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&cwd).unwrap();
    assert!(m.open_saved_managed(h2,review.clone(),stale,true,true,|_|panic!("replaced path cannot auth")).is_err());
    assert_eq!(record(tmp.path(),&id)["turns"],json!(["approved initial turn","approved after load","approved after resume"]));
}
