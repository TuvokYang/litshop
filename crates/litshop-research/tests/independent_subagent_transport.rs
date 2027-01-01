#![cfg(target_os="linux")]
//! Real two-process ACP proof of independent helper dispatch. The parent ACP
//! peer uses either the native lazy extension or the actual SessionManager XML
//! loop; the helper provider opens a distinct child ACP peer only after exact
//! owner confirmation. Neither test creates a research project or task.
use anyhow::{ensure,Context,Result};
use litshop_plugins::{
    acp_sessions::{SessionManager,SessionPhase,SessionStatus},
    agent_loop::{TerminalReason,ToolResult},
    agent_profiles::{AgentProfile,AgentRegistry,ResearchTransport},
    execution_result_guard::ResultGuard,
    subagent_wire::TOOL,
};
use litshop_research::{
    agent_chat_catalog::{ChatCatalog,ChatBody},
    independent_subagents::{IndependentSubagents,SubagentCandidateConfig,SubagentPhase},
    independent_lazy_tools::{IndependentLazyTools,capability_directory},
    study_workspace_tools::IndependentWorkspaceToolReview,
};
use serde_json::Value;
use std::{collections::BTreeSet,fs,os::unix::fs::PermissionsExt,path::{Path,PathBuf},sync::{Arc,atomic::{AtomicUsize,Ordering}},thread,time::{Duration,Instant}};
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
read_args={"path":"source.txt","encoding":"utf8"}
write_args={"path":"result.txt","expected_sha256":"missing","encoding":"utf8","data":"reviewed fixture output"}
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
            assert {x["name"] for x in params["_meta"][cap]["tools"]}=={"load","call_loaded","read_workspace_file"}
        else: assert "_meta" not in params
        # The reviewed host prompt contains logical candidate descriptions,
        # never profile ID, auth configuration, executable or workspace paths.
        assert "Helper" in str(params["systemPrompt"])
        assert "PRIVATE-CHILD-PROFILE" not in str(params["systemPrompt"])
        assert "PRIVATE-CHILD-BINARY" not in str(params["systemPrompt"])
        result={"sessionId":sid}
    elif method=="session/prompt":
        text=params["prompt"][0]["text"]
        if kind=="xml" and text=="Cold write":
            chunk(frame("write_workspace_file","cold-write",write_args))
        elif kind=="xml" and text=="Cold helper":
            chunk(frame("run_subagent","cold-helper",{"candidate_id":"00000000-0000-4000-a000-000000000001","instruction":"must not execute"}))
        else:
            rounds+=1
            if kind=="native":
                assert rounds==1
                turn=params["_meta"][cap]["turnId"]
                call(turn,"write_workspace_file",write_args,True)
                call(turn,"run_subagent",{"candidate_id":"cold","instruction":"must not execute"},True)
                call(turn,"delegate_study_task",{},True)
                assert call(turn,"read_workspace_file",read_args)["data"]=="fixture source"
                assert call(turn,"load",{"name":"write_workspace_file"})["tool"]["name"]=="write_workspace_file"
                assert call(turn,"call_loaded",{"name":"write_workspace_file","arguments":write_args})["committed"] is True
                loaded=call(turn,"load",{"name":"run_subagent"})["tool"]
                alias=loaded["inputSchema"]["properties"]["candidate_id"]["enum"][0]
                assert {x["name"] for x in native("list",turn,{})["tools"]}=={"load","call_loaded","read_workspace_file","write_workspace_file","run_subagent"}
                args={"candidate_id":alias,"instruction":"Examine the premise independently."}
                out=call(turn,"call_loaded",{"name":"run_subagent","arguments":args})
                assert_report(out,alias)
                chunk("PARENT VERIFIED NATIVE")
            elif rounds==1:
                chunk(frame("read_workspace_file","read-source",read_args))
            elif rounds==2:
                assert json.loads(ET.fromstring(text).find("untrusted_json").text)["data"]=="fixture source"
                chunk(frame("load","load-write",{"name":"write_workspace_file"}))
            elif rounds==3:
                assert json.loads(ET.fromstring(text).find("untrusted_json").text)["tool"]["name"]=="write_workspace_file"
                chunk(frame("write_workspace_file","write-result",write_args))
            elif rounds==4:
                assert json.loads(ET.fromstring(text).find("untrusted_json").text)["committed"] is True
                chunk(frame("load","load-helper",{"name":"run_subagent"}))
            elif rounds==5:
                loaded=json.loads(ET.fromstring(text).find("untrusted_json").text)["tool"]
                alias=loaded["inputSchema"]["properties"]["candidate_id"]["enum"][0]
                chunk(frame("run_subagent","run-helper",{"candidate_id":alias,"instruction":"Examine the premise independently."}))
            elif rounds==6:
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
fn finish_xml(manager:&SessionManager,id:&str,turn:u64,expected:&str,surface:&IndependentLazyTools)->Result<(u64,Value)>{
    wait(manager,id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn))?;
    let call=manager.xml_pending_call(id,turn).context("No XML call")?;
    ensure!(call.name==expected,"Unexpected XML tool");
    let permit=manager.xml_authorize_tool(id,&call)?;
    assert!(manager.xml_authorize_tool(id,&call).is_err()); // one-shot
    let guard=permit.guard();
    let live=||guard.guard_current();
    let value=surface.xml_call(&call.name,&call.arguments,&live)?;
    let wire=permit.finish(ToolResult::Returned(value.clone()))?.context("No XML result disclosure")?;
    assert!(manager.send_xml_continuation(id,turn,"forged","forged".into(),true).is_err());
    let next=manager.send_xml_continuation(id,turn,&wire,"Helper result".into(),true)?;
    Ok((next,value))
}
fn deny_cold_xml(manager:&SessionManager,id:&str,turn:u64,name:&str,surface:&IndependentLazyTools)->Result<()>{
    wait(manager,id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(turn))?;
    let call=manager.xml_pending_call(id,turn).context("No cold call")?;
    assert_eq!(call.name,name);
    let permit=manager.xml_authorize_tool(id,&call)?;
    let guard=permit.guard();
    let err=surface.xml_call(&call.name,&call.arguments,&||guard.guard_current()).unwrap_err();
    assert!(litshop_plugins::acp::is_definite_precommit_denial(&err));
    assert!(permit.finish(ToolResult::Denied)?.is_none());
    assert_eq!(manager.logical_terminal(id).unwrap().reason,TerminalReason::Denied);
    Ok(())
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
    let presence=Arc::new(catalog.hold(&chat)?);
    fs::write(root.join("source.txt"),b"fixture source")?;
    let writes=Arc::new(AtomicUsize::new(0));let written=writes.clone();
    let names=BTreeSet::from(["read_workspace_file".to_owned(),"write_workspace_file".to_owned()]);
    let workspace=Arc::new(IndependentWorkspaceToolReview::prepare(&catalog,presence.clone(),&library,"Fixture chat",&names)?
        .approve(true,move|review|{
            ensure!(review.tool_name()=="write_workspace_file","Unexpected fixture write");
            written.fetch_add(1,Ordering::AcqRel);Ok(true)
        })?);
    let provider=IndependentSubagents::prepare(&catalog,presence,&registry_file,&[candidate],guard.clone(),move|review,deadline|{
        ensure!(Instant::now()<deadline&&review.launch.program()==reviewed_program&&review.launch.cwd().is_none(),"Wrong child review");
        ensure!(review.instruction=="Examine the premise independently.","Wrong reviewed request");
        count.fetch_add(1,Ordering::AcqRel);Ok(true)
    })?;
    let prompt=format!("Independent parent, no research scheduler. {}",capability_directory(workspace.tool_definitions(),Some(provider.as_ref()))?);
    for private in [child.id.as_str(),child.name.as_str(),child_program.to_str().unwrap(),root.to_str().unwrap()]{
        assert!(!prompt.contains(private));
    }
    assert!(!prompt.contains("expected_sha256"),"Cold write schema must not appear in initial prompt");
    let surface=IndependentLazyTools::new(workspace.clone(),Some(provider.clone()))?;
    let parent_program=executable(t.path(),"parent-acp",PARENT)?;
    let mut parent=AgentProfile::new("Parent fixture".into(),parent_program)?;
    parent.args=vec![kind.into()];parent.timeout_seconds=20;
    parent.research_transport=if kind=="native"{ResearchTransport::Native}else{ResearchTransport::Xml};
    let review=parent.review()?;
    let setup=surface.setup(review.effective_tool_transport()?,prompt)?;
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    manager.open_new_with_setup(chat.clone(),review,vec![],setup,true,|_|None)?;
    wait(&manager,&chat,|s|s.phase==SessionPhase::Ready)?;
    if kind=="xml"{
        let cold=manager.send(&chat,"Cold write".into(),true)?;
        deny_cold_xml(&manager,&chat,cold,"write_workspace_file",&surface)?;
        let cold=manager.send(&chat,"Cold helper".into(),true)?;
        deny_cold_xml(&manager,&chat,cold,TOOL,&surface)?;
        assert!(!root.join("result.txt").exists());
        assert_eq!(writes.load(Ordering::Acquire),0);assert_eq!(seen.load(Ordering::Acquire),0);
    }
    let first=manager.send(&chat,"Review this premise.".into(),true)?;
    let final_turn=if kind=="xml"{
        let (second,read)=finish_xml(&manager,&chat,first,"read_workspace_file",&surface)?;
        assert_eq!(read["data"],"fixture source");
        let (third,loaded)=finish_xml(&manager,&chat,second,"load",&surface)?;
        assert_eq!(loaded["tool"]["name"],"write_workspace_file");
        let (fourth,written)=finish_xml(&manager,&chat,third,"write_workspace_file",&surface)?;
        assert_eq!(written["committed"],true);
        let (fifth,loaded)=finish_xml(&manager,&chat,fourth,"load",&surface)?;
        assert_eq!(loaded["tool"]["name"],TOOL);
        let (sixth,out)=finish_xml(&manager,&chat,fifth,TOOL,&surface)?;
        assert_eq!(out["status"],"completed");assert_eq!(out["chat_id"],chat);
        let encoded=serde_json::to_string(&out)?;
        assert!(!encoded.contains(&child.id)&&!encoded.contains(&child.name)&&!encoded.contains(root.to_str().unwrap()));
        sixth
    }else{first};
    wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(final_turn))?;
    let terminal=manager.logical_terminal(&chat).context("No logical terminal")?;
    assert_eq!(terminal.reason,TerminalReason::Completed);
    assert!(terminal.provider_end_turn_verified);
    assert_eq!(terminal.admitted_tool_calls,5);
    assert_eq!(terminal.provider_rounds,if kind=="xml"{6}else{1});
    let history=manager.history(&chat)?;
    assert!(history.project_scope.is_none());
    assert_eq!(history.turns.last().unwrap().result.text,if kind=="xml"{"PARENT VERIFIED XML"}else{"PARENT VERIFIED NATIVE"});
    let visible_history=serde_json::to_string(&history.turns)?;
    assert!(!visible_history.contains(&child.id)&&!visible_history.contains(&child.name)&&!visible_history.contains(root.to_str().unwrap()));
    assert_eq!(seen.load(Ordering::Acquire),1);
    assert_eq!(writes.load(Ordering::Acquire),1);
    assert_eq!(fs::read(root.join("source.txt"))?,b"fixture source");
    assert_eq!(fs::read(root.join("result.txt"))?,b"reviewed fixture output");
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

// A genuine independent workspace actor with an observed model and persisted
// physical turns. This only proves the prospective owner binding; no summary
// generation, context handoff, new actor or compaction activation is allowed.
const COMPACTION_OBSERVER_PEER:&str=r#"#!/usr/bin/python3
import json,sys,xml.etree.ElementTree as ET
kind=sys.argv[1];sid="independent-observer";cap="litshop.researchTools"
def send(v): print(json.dumps(dict(jsonrpc="2.0",**v)),flush=True)
for line in sys.stdin:
 r=json.loads(line);m=r.get("method");p=r.get("params",{});i=r.get("id")
 if m=="initialize":
  caps={"sessionCapabilities":{"systemPrompt":{}}}
  if kind=="native":caps["_meta"]={cap:{"version":1}}
  out={"protocolVersion":1,"agentCapabilities":caps,"authMethods":[]}
 elif m=="session/new":
  model="fixture-observed-model"
  out={"sessionId":sid,"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":model,"options":[{"value":model,"name":"Fixture model"}]}]}
 elif m=="session/prompt":
  t=p["prompt"][0]["text"]
  if kind=="xml" and t=="Read exact fixture":
   text='<tool_call name="read_workspace_file" id="observer-read"><arguments>{"path":"observer.txt","encoding":"utf8"}</arguments></tool_call>'
  elif t.startswith("<tool_result"):
   assert json.loads(ET.fromstring(t).find("untrusted_json").text)["data"]=="controlled observer evidence"
   text="Verified controlled XML terminal"
  else:text="Verified controlled terminal"
  send({"method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})
  out={"stopReason":"end_turn"}
 elif m=="session/close":out={}
 else:raise ValueError(m)
 if i is not None:send({"id":i,"result":out})
"#;
#[test]
fn actual_independent_compaction_owner_observes_exact_idle_native_and_xml_actors_without_enabling_compaction()->Result<()>{
    use litshop_plugins::turn_transcript::TranscriptScope;
    use litshop_research::independent_compaction_owner::IndependentCompactionOwnerReview;
    for kind in ["native","xml"]{
        let t=tempfile::tempdir()?;let library=t.path().join("library");fs::create_dir(&library)?;
        let mut catalog=ChatCatalog::open(&t.path().join("chats.sqlite3"))?;let chat=ChatCatalog::new_id();
        let saved=catalog.insert_independent_at(&chat,&ChatBody::default(),&t.path().join("chats"),&library,true)?;
        let presence=Arc::new(catalog.hold(&chat)?);let root=catalog.independent_workspace(&chat)?;
        fs::write(root.join("observer.txt"),b"controlled observer evidence")?;
        let workspace=Arc::new(IndependentWorkspaceToolReview::prepare(&catalog,presence.clone(),&library,"Independent source witness",&BTreeSet::from(["read_workspace_file".into()]))?.approve(true,|_|Ok(false))?);
        let surface=IndependentLazyTools::new(workspace.clone(),None)?;
        let program=executable(t.path(),"observer-acp",COMPACTION_OBSERVER_PEER)?;
        let mut profile=AgentProfile::new("Actual independent observer fixture".into(),program)?;profile.args=vec![kind.into()];profile.timeout_seconds=10;
        profile.research_transport=if kind=="native"{ResearchTransport::Native}else{ResearchTransport::Xml};
        let launch=profile.review()?;let setup=surface.setup(launch.effective_tool_transport()?,"Reviewed independent observer".into())?;
        let mut manager=SessionManager::new();manager.set_result_guard(ResultGuard::default())?;
        manager.open_new_with_setup(chat.clone(),launch,vec![],setup,true,|_|None)?;
        let ready=wait(&manager,&chat,|s|s.phase==SessionPhase::Ready)?;let epoch=ready.session_epoch;
        manager.bind_transcript_scope(&chat,&TranscriptScope::default())?;
        assert!(manager.independent_compaction_source(&chat,&epoch).is_err()); // no history
        let first=manager.send(&chat,"First ordinary prompt".into(),true)?;
        wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(first))?;
        assert!(manager.independent_compaction_source(&chat,&epoch).is_err()); // too few turns
        let second=manager.send(&chat,if kind=="xml"{"Read exact fixture".into()}else{"Second ordinary prompt".into()},true)?;
        wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(second))?;
        let final_turn=if kind=="xml"{
            assert!(manager.independent_compaction_source(&chat,&epoch).is_err(),"Physical Ready before XML result disclosure is not logical idle");
            let (turn,read)=finish_xml(&manager,&chat,second,"read_workspace_file",&surface)?;
            assert_eq!(read["data"],"controlled observer evidence");turn
        }else{second};
        wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(final_turn))?;
        let observed=manager.independent_compaction_source(&chat,&epoch)?;
        assert_eq!(observed.chat_id(),chat);assert_eq!(observed.epoch(),epoch);assert_eq!(observed.through_turn(),final_turn);
        assert!(manager.independent_compaction_source(&chat,"foreign-epoch").is_err());
        assert!(manager.independent_compaction_source(&ChatCatalog::new_id(),&epoch).is_err());
        // The new observer does not silently activate existing project-only
        // summary or continuation operations for independent conversations.
        assert!(!manager.ordinary_compaction_available(&chat));assert!(manager.prepare_context_compaction(&chat,&epoch,1).is_err());
        let review=IndependentCompactionOwnerReview::prepare(&catalog,presence.clone(),&library,saved.revision,&manager,&epoch)?;
        assert_eq!(review.revision(),saved.revision);assert_eq!(review.through_turn(),final_turn);review.revalidate(&catalog,&library,&manager)?;
        assert!(review.capture_history(&catalog,&library,&manager,&||true).is_err(),"An actual idle actor cannot manufacture an unflushed visible history");
        // Flush actual owner-visible conversation only, independently of the
        // physical ACP continuation records. The XML fixture's intermediate
        // tool exchange has its own transcript identity, not an extra human
        // message. The terminal replies come from the actual actor, not
        // reconstructed or fabricated fixture responses.
        let history=manager.history(&chat)?;
        let one=history.turns.iter().find(|t|t.turn==first).context("First actual reply")?;
        let two=history.turns.iter().find(|t|t.turn==second).context("Second actual human input")?;
        let terminal=history.turns.iter().find(|t|t.turn==final_turn).context("Actual final reply")?;
        assert_eq!(one.user_text,"First ordinary prompt");assert_eq!(two.user_text,if kind=="xml"{"Read exact fixture"}else{"Second ordinary prompt"});
        let messages=vec![(true,one.user_text.clone()),(false,one.result.text.clone()),(true,two.user_text.clone()),(false,terminal.result.text.clone())];
        assert!(messages.iter().all(|(_,t)|!t.is_empty()));
        let flushed=catalog.append_held(&presence,saved.revision,0,"Observed independent history","",None,&messages)?;
        let review=IndependentCompactionOwnerReview::prepare(&catalog,presence.clone(),&library,flushed.revision,&manager,&epoch)?;
        let transcript=litshop_plugins::turn_transcript::TurnTranscriptStore::device_existing()?.context("Actual persisted independent transcript")?;
        let first_record=transcript.read(&epoch,first)?;let final_record=transcript.read(&epoch,final_turn)?;
        let before=(serde_json::to_vec(&first_record.start)?,serde_json::to_vec(&final_record.terminal)?);
        assert!(review.capture_history(&catalog,&library,&manager,&||false).is_err());
        let review=IndependentCompactionOwnerReview::prepare(&catalog,presence.clone(),&library,flushed.revision,&manager,&epoch)?;
        let capture=review.capture_history(&catalog,&library,&manager,&||true)?;
        assert_eq!(capture.revision(),flushed.revision);assert_eq!(capture.message_count(),4);assert_eq!(capture.through_turn(),final_turn);
        assert_eq!(capture.title(),"Observed independent history");
        assert_eq!(capture.normalized_prefix_sha256().len(),64);assert_eq!(capture.transcript_sha256().len(),64);assert_ne!(capture.normalized_prefix_sha256(),capture.transcript_sha256());
        capture.revalidate(&catalog,&library,&manager,&||true)?;
        assert!(capture.revalidate(&catalog,&library,&manager,&||false).is_err());
        assert_eq!(catalog.get(&chat)?.unwrap().body.messages,messages);
        assert_eq!(before,(serde_json::to_vec(&transcript.read(&epoch,first)?.start)?,serde_json::to_vec(&transcript.read(&epoch,final_turn)?.terminal)?));
        // A further actual physical turn invalidates this exact capture even
        // if the owner has not yet filed that new visible message pair.
        let next=manager.send(&chat,"Another ordinary prompt".into(),true)?;
        wait(&manager,&chat,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(next))?;
        assert!(capture.revalidate(&catalog,&library,&manager,&||true).is_err(),"New completed turn invalidates old history capture");
        let next_history=manager.history(&chat)?;
        let last=next_history.turns.iter().find(|t|t.turn==next).context("Actual new terminal")?;
        let flushed=catalog.append_held(&presence,flushed.revision,4,"Observed independent history","",None,&[(true,last.user_text.clone()),(false,last.result.text.clone())])?;
        let fresh=IndependentCompactionOwnerReview::prepare(&catalog,presence.clone(),&library,flushed.revision,&manager,&epoch)?;
        let capture=fresh.capture_history(&catalog,&library,&manager,&||true)?;
        assert_eq!(capture.message_count(),6);assert_eq!(capture.through_turn(),next);capture.revalidate(&catalog,&library,&manager,&||true)?;
        let changed=catalog.append_held(&presence,flushed.revision,6,"Updated local chat","",None,&[])?;
        assert!(capture.revalidate(&catalog,&library,&manager,&||true).is_err(),"Chat revision change invalidates the exact history capture");
        let fresh=IndependentCompactionOwnerReview::prepare(&catalog,presence.clone(),&library,changed.revision,&manager,&epoch)?;
        workspace.revoke()?;assert!(fresh.revalidate(&catalog,&library,&manager).is_err());assert!(manager.independent_compaction_source(&chat,&epoch).is_err());
        manager.close(&chat)?;let deadline=Instant::now()+Duration::from_secs(15);
        while manager.forget_closed(&chat).is_err(){ensure!(Instant::now()<deadline,"Actual independent observer was not reaped");thread::sleep(Duration::from_millis(10))}
    }
    Ok(())
}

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
