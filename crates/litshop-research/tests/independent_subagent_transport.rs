#![cfg(target_os="linux")]
//! Real two-process ACP proof of independent helper dispatch. The parent ACP
//! peer uses either the native lazy extension or the actual SessionManager XML
//! loop; the helper provider opens a distinct child ACP peer only after exact
//! owner confirmation. Neither test creates a research project or task.
use anyhow::{ensure,Context,Result};
use litshop_plugins::{
    acp::{AcpNativeTools,AcpSessionSetup},
    acp_sessions::{SessionManager,SessionPhase,SessionStatus},
    agent_loop::{TerminalReason,ToolResult},
    agent_profiles::{AgentProfile,AgentRegistry},
    execution_result_guard::ResultGuard,
    subagent_wire::TOOL,
};
use litshop_research::{
    agent_chat_catalog::{ChatCatalog,ChatBody},
    independent_subagents::{IndependentSubagents,SubagentCandidateConfig,SubagentPhase},
    lazy_transport::{LazyTransport,tool_directory},
};
use serde_json::Value;
use std::{fs,os::unix::fs::PermissionsExt,path::{Path,PathBuf},sync::{Arc,atomic::{AtomicUsize,Ordering}},thread,time::{Duration,Instant}};
use uuid::Uuid;

const CHILD:&str=r#"#!/usr/bin/python3
import json,sys
sid="nested-helper"
for line in sys.stdin:
    request=json.loads(line); method=request.get("method"); p=request.get("params",{}); i=request.get("id")
    if method=="initialize":
        result={"protocolVersion":1,"agentCapabilities":{"sessionCapabilities":{"systemPrompt":{}},"_meta":{"litshop.researchTools":{"version":1}}},"authMethods":[]}
    elif method=="session/new":
        assert "_meta" not in p and p.get("mcpServers",[])==[]
        assert "run_subagent" not in str(p.get("systemPrompt"))
        result={"sessionId":sid}
    elif method=="session/prompt":
        assert "_meta" not in p
        assert p["prompt"][0]["text"]=="Examine the premise independently."
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Verified helper response."}}}}),flush=True)
        result={"stopReason":"end_turn"}
    elif method=="session/close": result={}
    else: raise ValueError(method)
    if i is not None: print(json.dumps({"jsonrpc":"2.0","id":i,"result":result}),flush=True)
"#;

const PARENT:&str=r#"#!/usr/bin/python3
import json,sys,xml.etree.ElementTree as ET
kind=sys.argv[1]
sid="standalone-parent"
cap="litshop.researchTools"
rounds=0
seq=0
def emit(value): print(json.dumps(dict(jsonrpc="2.0",**value)),flush=True)
def chunk(text): emit(dict(method="session/update",params=dict(sessionId=sid,update=dict(sessionUpdate="agent_message_chunk",content=dict(type="text",text=text)))))
def native(method,turn,params,denied=False):
    global seq
    seq+=1
    ident="host-call-"+str(seq)
    emit(dict(id=ident,method="_litshop/research/"+method,params=dict(sessionId=sid,turnId=turn,**params)))
    reply=json.loads(sys.stdin.readline())
    assert reply["id"]==ident
    assert ("error" in reply)==denied
    if not denied: return reply["result"]
def call(turn,name,args,denied=False):
    reply=native("call",turn,dict(callId="native-"+str(seq+1),name=name,arguments=args),denied)
    if not denied: return reply["value"]
def assert_report(value,alias):
    assert value["candidate_id"]==alias
    assert value["status"]=="completed"
    assert value["report"]=="Verified helper response."
    assert set(value)=={"chat_id","candidate_id","invocation_id","status","report","elapsed_ms","worker_reaped"}
def frame(name,ident,args):
    return '<tool_call name="'+name+'" id="'+ident+'"><arguments>'+json.dumps(args)+'</arguments></tool_call>'
for line in sys.stdin:
    request=json.loads(line); method=request.get("method"); params=request.get("params",{}); i=request.get("id")
    if method=="initialize":
        caps={"sessionCapabilities":{"systemPrompt":{}}}
        if kind=="native": caps["_meta"]={cap:{"version":1}}
        result={"protocolVersion":1,"agentCapabilities":caps,"authMethods":[]}
    elif method=="session/new":
        assert params.get("mcpServers",[])==[]
        if kind=="native":
            assert {x["name"] for x in params["_meta"][cap]["tools"]}=={"load","call_loaded"}
        else: assert "_meta" not in params
        # The reviewed host prompt contains logical candidate descriptions,
        # never profile ID, auth configuration, executable or workspace paths.
        assert "Helper" in str(params["systemPrompt"])
        assert "PRIVATE-CHILD-PROFILE" not in str(params["systemPrompt"])
        assert "PRIVATE-CHILD-BINARY" not in str(params["systemPrompt"])
        result={"sessionId":sid}
    elif method=="session/prompt":
        text=params["prompt"][0]["text"]
        rounds+=1
        if kind=="native":
            assert rounds==1
            turn=params["_meta"][cap]["turnId"]
            call(turn,"run_subagent",{"candidate_id":"cold","instruction":"must not execute"},True)
            call(turn,"delegate_study_task",{},True)
            loaded=call(turn,"load",{"name":"run_subagent"})["tool"]
            alias=loaded["inputSchema"]["properties"]["candidate_id"]["enum"][0]
            assert {x["name"] for x in native("list",turn,{})["tools"]}=={"load","call_loaded","run_subagent"}
            args={"candidate_id":alias,"instruction":"Examine the premise independently."}
            out=call(turn,"call_loaded",{"name":"run_subagent","arguments":args})
            assert_report(out,alias)
            chunk("PARENT VERIFIED NATIVE")
        elif rounds==1:
            chunk(frame("load","load-helper",{"name":"run_subagent"}))
        elif rounds==2:
            loaded=json.loads(ET.fromstring(text).find("untrusted_json").text)["tool"]
            alias=loaded["inputSchema"]["properties"]["candidate_id"]["enum"][0]
            chunk(frame("run_subagent","run-helper",{"candidate_id":alias,"instruction":"Examine the premise independently."}))
        elif rounds==3:
            out=json.loads(ET.fromstring(text).find("untrusted_json").text)
            assert_report(out,alias)
            chunk("PARENT VERIFIED XML")
        else: raise ValueError("unexpected extra round")
        result={"stopReason":"end_turn"}
    elif method=="session/close": result={}
    else: raise ValueError(method)
    if i is not None: emit(dict(id=i,result=result))
"#;

fn executable(dir:&Path,name:&str,source:&str)->Result<PathBuf>{
    let path=dir.join(name);
    fs::write(&path,source)?;
    fs::set_permissions(&path,fs::Permissions::from_mode(0o700))?;
    Ok(path)
}
fn wait(manager:&SessionManager,id:&str,predicate:impl Fn(&SessionStatus)->bool)->Result<SessionStatus>{
    let deadline=Instant::now()+Duration::from_secs(30);
    loop{
        let status=manager.status(id).context("parent session missing")?;
        if predicate(&status){return Ok(status)}
        ensure!(!matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed),"Unexpected parent terminal: {status:?}");
        ensure!(Instant::now()<deadline,"Parent timeout: {status:?}");
        thread::sleep(Duration::from_millis(10))
    }
}
fn finish_xml(manager:&SessionManager,id:&str,turn:u64,expected:&str,surface:&LazyTransport,provider:&Arc<IndependentSubagents>)->Result<(u64,Value)>{
    wait(manager,id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn))?;
    let call=manager.xml_pending_call(id,turn).context("No XML call")?;
    ensure!(call.name==expected,"Unexpected XML tool");
    let permit=manager.xml_authorize_tool(id,&call)?;
    assert!(manager.xml_authorize_tool(id,&call).is_err()); // one-shot
    let guard=permit.guard();
    let live=||guard.guard_current()&&provider.is_live();
    let value=surface.xml_call(&call.name,&call.arguments,||live(),||provider.call_tool_guarded(&call.name,&call.arguments,&live))?;
    let wire=permit.finish(ToolResult::Returned(value.clone()))?.context("No XML result disclosure")?;
    assert!(manager.send_xml_continuation(id,turn,"forged","forged".into(),true).is_err());
    let next=manager.send_xml_continuation(id,turn,&wire,"Helper result".into(),true)?;
    Ok((next,value))
}
fn proof(kind:&str)->Result<()>{
    let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
    let db_path=t.path().join("chat.sqlite");
    let mut catalog=ChatCatalog::open(&db_path)?;
    let chat=ChatCatalog::new_id();
    catalog.insert_independent_at(&chat,&ChatBody::default(),&t.path().join("chats"),&library,true)?;
    let root=catalog.independent_workspace(&chat)?;
    let child_program=executable(t.path(),"PRIVATE-CHILD-BINARY",CHILD)?;
    let mut child=AgentProfile::new("PRIVATE-CHILD-PROFILE".into(),child_program.clone())?;
    child.timeout_seconds=10;
    let mut registry=AgentRegistry::default();registry.insert(child.clone())?;
    let registry_file=t.path().join("registry.json");registry.save(&registry_file)?;
    let seen=Arc::new(AtomicUsize::new(0));let count=seen.clone();
    let candidate=SubagentCandidateConfig{profile_id:child.id.clone(),label:"Helper".into(),description:"Independent review of a premise.".into()};
    let guard=ResultGuard::default();
    let reviewed_program=child_program.clone();
    let provider=IndependentSubagents::prepare(&catalog,Arc::new(catalog.hold(&chat)?),&registry_file,&[candidate],guard.clone(),move|review,deadline|{
        ensure!(Instant::now()<deadline&&review.launch.program()==reviewed_program&&review.launch.cwd().is_none(),"Wrong child review");
        ensure!(review.instruction=="Examine the premise independently.","Wrong reviewed request");
        count.fetch_add(1,Ordering::AcqRel);Ok(true)
    })?;
    let def=provider.definition();
    let prompt=format!("Independent parent, no research scheduler. {}\nHelper candidates: {}",tool_directory(&[def.clone()])?,serde_json::to_string(&provider.directory())?);
    for private in [child.id.as_str(),child.name.as_str(),child_program.to_str().unwrap(),root.to_str().unwrap()]{
        assert!(!prompt.contains(private));
    }
    let surface=LazyTransport::new(Uuid::parse_str(&chat)?,None,&[def.clone()],None)?;
    let setup=if kind=="native"{
        let worker=provider.clone();
        let native=surface.native(AcpNativeTools::new_guarded(vec![def],move|name,args,guard|worker.call_tool_guarded(name,args,guard))?)?;
        AcpSessionSetup::new(Some(native),Some(prompt))?
    }else{
        AcpSessionSetup::new(None,Some(prompt))?.with_xml_loop(&surface.xml_names(),false)?.with_xml_lazy(surface.clone())?
    }.for_independent_chat(&chat)?;
    let live=provider.clone();
    let setup=setup.with_session_authority_guard(move||live.is_live());
    let parent_program=executable(t.path(),"parent-acp",PARENT)?;
    let mut parent=AgentProfile::new("Parent fixture".into(),parent_program)?;
    parent.args=vec![kind.into()];parent.timeout_seconds=20;
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    manager.open_new_with_setup(chat.clone(),parent.review()?,vec![],setup,true,|_|None)?;
    wait(&manager,&chat,|s|s.phase==SessionPhase::Ready)?;
    let first=manager.send(&chat,"Review this premise.".into(),true)?;
    let final_turn=if kind=="xml"{
        let (second,loaded)=finish_xml(&manager,&chat,first,"load",&surface,&provider)?;
        assert_eq!(loaded["tool"]["name"],TOOL);
        let (third,out)=finish_xml(&manager,&chat,second,TOOL,&surface,&provider)?;
        assert_eq!(out["status"],"completed");assert_eq!(out["chat_id"],chat);
        let encoded=serde_json::to_string(&out)?;
        assert!(!encoded.contains(&child.id)&&!encoded.contains(&child.name)&&!encoded.contains(root.to_str().unwrap()));
        third
    }else{first};
    wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(final_turn))?;
    let terminal=manager.logical_terminal(&chat).context("No logical terminal")?;
    assert_eq!(terminal.reason,TerminalReason::Completed);
    assert!(terminal.provider_end_turn_verified);
    assert_eq!(terminal.admitted_tool_calls,2);
    assert_eq!(terminal.provider_rounds,if kind=="xml"{3}else{1});
    let history=manager.history(&chat)?;
    assert!(history.project_scope.is_none());
    assert_eq!(history.turns.last().unwrap().result.text,if kind=="xml"{"PARENT VERIFIED XML"}else{"PARENT VERIFIED NATIVE"});
    let visible_history=serde_json::to_string(&history.turns)?;
    assert!(!visible_history.contains(&child.id)&&!visible_history.contains(&child.name)&&!visible_history.contains(root.to_str().unwrap()));
    assert_eq!(seen.load(Ordering::Acquire),1);
    let mut events=provider.drain_events();
    let deadline=Instant::now()+Duration::from_secs(15);
    while !events.iter().any(|v|v.phase==SubagentPhase::Reaped){
        ensure!(Instant::now()<deadline,"Child worker not reaped");
        thread::sleep(Duration::from_millis(10));events.extend(provider.drain_events());
    }
    for phase in [SubagentPhase::Review,SubagentPhase::Opening,SubagentPhase::Running,SubagentPhase::Completed,SubagentPhase::Reaped]{
        assert_eq!(events.iter().filter(|v|v.phase==phase).count(),1);
    }
    assert!(events.iter().all(|v|v.chat_id.to_string()==chat&&v.invocation_id==events[0].invocation_id));
    // Only parent row. No fake StudyProject, coordinator or persistent child.
    assert_eq!(catalog.list_independent(10)?.len(),1);
    assert!(catalog.get(&events[0].invocation_id.to_string())?.is_none());
    manager.close(&chat)?;
    let deadline=Instant::now()+Duration::from_secs(15);
    while manager.forget_closed(&chat).is_err(){ensure!(Instant::now()<deadline,"Parent worker not reaped");thread::sleep(Duration::from_millis(10))}
    provider.revoke();
    assert!(!provider.is_live());
    Ok(())
}

#[test]
fn actual_native_parent_loads_runs_and_reaps_temporary_child()->Result<()>{proof("native")}
#[test]
fn actual_xml_parent_claims_runs_and_discloses_temporary_child()->Result<()>{proof("xml")}

#[test]
fn explicit_denial_profile_drift_and_cancellation_do_not_publish_fake_report()->Result<()>{
    use serde_json::json;
    let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
    let mut catalog=ChatCatalog::open(&t.path().join("chat.sqlite"))?;
    let chat=ChatCatalog::new_id();
    catalog.insert_independent_at(&chat,&ChatBody::default(),&t.path().join("chats"),&library,true)?;
    let presence=Arc::new(catalog.hold(&chat)?);
    // Slow actual child emits an incomplete chunk and intentionally does not
    // return end_turn before cancellation. Never present it as a report.
    let slow=CHILD.replace("        result={\"stopReason\":\"end_turn\"}","        import time\n        time.sleep(30)\n        result={\"stopReason\":\"end_turn\"}");
    let program=executable(t.path(),"slow-helper",&slow)?;
    let mut profile=AgentProfile::new("Slow fixture".into(),program)?;profile.timeout_seconds=10;
    let path=t.path().join("registry.json");let mut registry=AgentRegistry::default();
    registry.insert(profile.clone())?;registry.save(&path)?;
    let candidate=||SubagentCandidateConfig{profile_id:profile.id.clone(),label:"Helper".into(),description:"Test bounded request.".into()};
    let denied=IndependentSubagents::prepare(&catalog,presence.clone(),&path,&[candidate()],ResultGuard::default(),|_,_|Ok(false))?;
    let args=json!({"candidate_id":denied.directory()[0]["candidate_id"],"instruction":"Examine the premise independently."});
    let result=denied.call_tool_guarded(TOOL,&args,&||true)?;
    assert_eq!(result["status"],"rejected");assert!(result["report"].is_null());
    assert!(denied.drain_events().iter().all(|e|!matches!(e.phase,SubagentPhase::Opening|SubagentPhase::Running)));
    denied.revoke();
    let approved=Arc::new(AtomicUsize::new(0));let count=approved.clone();
    let stale=IndependentSubagents::prepare(&catalog,presence.clone(),&path,&[candidate()],ResultGuard::default(),move|_,_|{count.fetch_add(1,Ordering::AcqRel);Ok(true)})?;
    let mut changed=profile.clone();changed.name="Updated profile".into();changed.revision=2;
    registry.update(changed,1)?;registry.save(&path)?;
    let args=json!({"candidate_id":stale.directory()[0]["candidate_id"],"instruction":"Examine the premise independently."});
    let result=stale.call_tool_guarded(TOOL,&args,&||true)?;
    assert_eq!(result["status"],"unavailable");assert!(result["report"].is_null());
    assert_eq!(approved.load(Ordering::Acquire),0);
    stale.revoke();
    let live=IndependentSubagents::prepare(&catalog,presence,&path,&[candidate()],ResultGuard::default(),|_,_|Ok(true))?;
    let args=json!({"candidate_id":live.directory()[0]["candidate_id"],"instruction":"Examine the premise independently."});
    let caller=live.clone();let worker=thread::spawn(move||caller.call_tool_guarded(TOOL,&args,&||true));
    let deadline=Instant::now()+Duration::from_secs(20);
    let mut events=vec![];
    let id=loop{
        events.extend(live.drain_events());
        if let Some(running)=events.iter().find(|e|e.phase==SubagentPhase::Running){break running.invocation_id;}
        ensure!(Instant::now()<deadline&&!worker.is_finished(),"Slow helper did not reach actual Running");
        thread::sleep(Duration::from_millis(10));
    };
    assert!(!live.cancel(Uuid::new_v4()));assert!(live.cancel(id));
    let result=worker.join().map_err(|_|anyhow::anyhow!("Helper caller panicked"))??;
    assert_eq!(result["status"],"cancelled");assert!(result["report"].is_null());
    let deadline=Instant::now()+Duration::from_secs(20);
    while !events.iter().any(|e|e.phase==SubagentPhase::Reaped){
        ensure!(Instant::now()<deadline,"Cancelled child worker failed to reap");
        thread::sleep(Duration::from_millis(20));events.extend(live.drain_events());
    }
    assert!(events.iter().any(|e|e.phase==SubagentPhase::Cancelled));
    assert!(!events.iter().any(|e|e.phase==SubagentPhase::Completed));
    assert_eq!(catalog.list_independent(10)?.len(),1);
    Ok(())
}
