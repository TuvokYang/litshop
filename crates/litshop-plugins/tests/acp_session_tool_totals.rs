#![cfg(all(feature="test-agent", target_os="linux"))]
//! Real stdio peer: cumulative *observed* calls, not receipt/status count.
use litshop_plugins::{acp::{AcpNativeTools,AcpSessionSetup},acp_sessions::{SessionManager,SessionPhase,SessionStatus},agent_loop::ToolResult,agent_profiles::AgentProfile,turn_telemetry::TurnTelemetryStore};
use serde_json::json;
use std::{fs,path::PathBuf,sync::{Arc,atomic::{AtomicUsize,Ordering}},thread,time::{Duration,Instant}};

const PEER:&str=r#"
import sys,json,time
mode=sys.argv[1]
session="same-peer-session"
turns=0
ext="litshop.researchTools"
def update(u):
    print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":u}}),flush=True)
def tool(name,status):
    update({"sessionUpdate":"tool_call" if status=="pending" else "tool_call_update","toolCallId":name,"title":"test","kind":"read","status":status})
def native(p,call,reply_id,allowed):
    print(json.dumps({"jsonrpc":"2.0","method":"_litshop/research/call","id":reply_id,"params":{"sessionId":session,"turnId":p["_meta"][ext]["turnId"],"callId":call,"name":"get_item","arguments":{"id":"fixture"}}}),flush=True)
    response=json.loads(sys.stdin.readline())
    assert response["id"]==reply_id
    assert ("result" in response)==allowed
for line in sys.stdin:
    v=json.loads(line); m=v.get("method"); p=v.get("params",{}); i=v.get("id")
    if m=="initialize":
        a={"loadSession":True,"sessionCapabilities":{}}
        if mode in ("native","mixed"):
            a["sessionCapabilities"]["systemPrompt"]={}
            a["_meta"]={ext:{"version":1}}
        r={"protocolVersion":1,"agentCapabilities":a,"authMethods":[]}
    elif m=="session/new": r={"sessionId":session}
    elif m=="session/load":
        assert p["sessionId"]==session
        r={}
    elif m=="session/prompt":
        turns+=1
        time.sleep(.15)
        if mode in ("native","mixed"):
            if turns>1: native(p,"n1",100,False)
            call="n"+str(turns)
            native(p,call,101,True)
            native(p,call,102,False)
        if mode=="provider" or (mode=="mixed" and turns==1):
            tool("p1","pending");tool("p1","completed");tool("p1","completed")
            if turns==1 and mode=="provider":
                tool("p2","pending");tool("p2","failed")
        update({"sessionUpdate":"token_usage","model":"fixture-model","usage":{"totalTokens":50,"inputTokens":40,"outputTokens":10,"cachedReadTokens":30,"cachedWriteTokens":0}})
        time.sleep(.15)
        text="result"
        if mode=="xml" and turns==1: text='<tool_call name="get_item" id="read-1"><arguments>{&quot;id&quot;:&quot;fixture&quot;}</arguments></tool_call>'
        if mode=="xml" and turns==2: assert p["prompt"][0]["text"].startswith("<tool_result")
        update({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
        r={"stopReason":"end_turn"}
    elif m=="session/close":r={}
    else:raise ValueError(m)
    if i is not None: print(json.dumps({"jsonrpc":"2.0","id":i,"result":r}),flush=True)
"#;
fn wait(m:&SessionManager,id:&str,p:impl Fn(&SessionStatus)->bool)->SessionStatus{
    let until=Instant::now()+Duration::from_secs(10);
    loop{let s=m.status(id).unwrap();if p(&s){return s}
        assert!(s.phase!=SessionPhase::Failed&&Instant::now()<until,"unexpected session status: {s:?}");thread::sleep(Duration::from_millis(5));}
}
fn profile(mode:&str,td:&tempfile::TempDir)->anyhow::Result<AgentProfile>{
    let script=td.path().join("peer.py");fs::write(&script,PEER)?;
    let mut p=AgentProfile::new(format!("Observed {mode}"),PathBuf::from("/usr/bin/python3").canonicalize()?)?;
    p.research_transport=if mode=="xml"{litshop_plugins::agent_profiles::ResearchTransport::Xml}else{litshop_plugins::agent_profiles::ResearchTransport::Native};
    p.args=vec![script.to_str().unwrap().into(),mode.into()];p.cwd=Some(td.path().to_owned());p.timeout_seconds=10;Ok(p)
}
fn ready(m:&SessionManager,id:&str)->SessionStatus{wait(m,id,|s|s.phase==SessionPhase::Ready)}
fn turn(m:&SessionManager,id:&str,n:u64,old:Option<u64>,live:Option<u64>)->anyhow::Result<SessionStatus>{
    let t=m.send(id,format!("owner turn {n}"),true)?;
    let s=m.status(id).unwrap();assert_eq!(s.cumulative_tool_calls,old);assert!(s.turn_statistics.as_ref().and_then(|x|x.average_tps).is_none());
    let s=wait(m,id,|s|s.phase==SessionPhase::Running&&s.turn_statistics.as_ref().and_then(|x|x.average_tps).is_some());
    assert_eq!(s.cumulative_tool_calls,live);assert_eq!(s.active_turn,Some(t));
    let s=wait(m,id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(t)&&s.last_turn_telemetry.as_ref().is_some_and(|r|r.turn==t));
    assert_eq!(s.cumulative_tool_calls,live);assert!(s.turn_statistics.as_ref().unwrap().average_tps.unwrap()>0.);
    let r=s.last_turn_telemetry.as_ref().unwrap();
    let stored=TurnTelemetryStore::default_device()?.read_exact(&r.id,&s.session_epoch,t)?;
    // JSON f64 round-trip may differ by one ULP; exact counts and
    // elapsed are the signed receipt values that matter here.
    assert_eq!(stored.statistics.tools,r.statistics.tools);assert_eq!(stored.statistics.tokens,r.statistics.tokens);
    assert_eq!(stored.statistics.elapsed_ms,r.statistics.elapsed_ms);
    assert!((stored.statistics.average_tps.unwrap()-r.statistics.average_tps.unwrap()).abs()<1e-9);Ok(s)
}
#[test]
fn provider_dedup_is_cumulative_and_restored_legacy_total_unknown()->anyhow::Result<()>{
    let td=tempfile::tempdir()?;let profile=profile("provider",&td)?;let id=uuid::Uuid::new_v4().to_string();
    let mut m=SessionManager::new();m.open_new(id.clone(),profile.review()?,vec![],true,|_|None)?;
    let s=ready(&m,&id);assert_eq!((s.started_turn_count,s.cumulative_tool_calls),(Some(0),Some(0)));
    let s=turn(&m,&id,1,Some(0),Some(2))?;assert_eq!(s.started_turn_count,Some(1));assert_eq!(s.turn_statistics.as_ref().unwrap().tools.provider.started,2);
    let s=turn(&m,&id,2,Some(2),Some(3))?;assert_eq!(s.started_turn_count,Some(2));assert_eq!(s.turn_statistics.as_ref().unwrap().tools.provider.started,1);
    let saved=m.history(&id)?;assert!(!saved.truncated);assert_eq!(saved.turns.len(),2);let epoch=s.session_epoch;
    m.close(&id)?;wait(&m,&id,|s|s.phase==SessionPhase::Closed);drop(m);
    let mut m=SessionManager::new();m.open_saved(saved,profile.review()?,false,true,|_|None)?;
    let s=ready(&m,&id);assert_ne!(s.session_epoch,epoch);assert_eq!((s.started_turn_count,s.cumulative_tool_calls),(None,None));
    let s=turn(&m,&id,3,None,None)?;assert_eq!(s.started_turn_count,None);assert_eq!(s.turn_statistics.as_ref().unwrap().tools.provider.started,2);
    m.close(&id)?;wait(&m,&id,|s|s.phase==SessionPhase::Closed);Ok(())
}
#[test]
fn native_replays_and_mixed_channel_ambiguity_are_not_added()->anyhow::Result<()>{
    let td=tempfile::tempdir()?;let mut m=SessionManager::new();
    let count=Arc::new(AtomicUsize::new(0));
    let mut ids=vec![];
    for mode in ["native","mixed"]{
        let id=uuid::Uuid::new_v4().to_string();let seen=count.clone();let p=profile(mode,&td)?;
        let tools=AcpNativeTools::new(vec![json!({"name":"get_item","inputSchema":{"type":"object"}})],move |name,args|{
            assert_eq!(name,"get_item");assert_eq!(*args,json!({"id":"fixture"}));seen.fetch_add(1,Ordering::SeqCst);Ok(args.clone())
        })?;
        let setup=AcpSessionSetup::new(Some(tools),Some("Owned test".into()))?;
        m.open_new_with_setup(id.clone(),p.review()?,vec![],setup,true,|_|None)?;
        assert_eq!(ready(&m,&id).cumulative_tool_calls,Some(0));ids.push(id);
    }
    let a=&ids[0];let b=&ids[1];
    let s=turn(&m,a,1,Some(0),Some(1))?;assert_eq!(s.turn_statistics.as_ref().unwrap().tools.native.started,1);
    assert_eq!(m.status(b).unwrap().cumulative_tool_calls,Some(0));
    let s=turn(&m,b,1,Some(0),None)?;let tools=&s.turn_statistics.as_ref().unwrap().tools;assert_eq!((tools.provider.started,tools.native.started),(1,1));
    let s=turn(&m,a,2,Some(1),Some(2))?;assert_eq!(s.started_turn_count,Some(2));
    let s=turn(&m,b,2,None,None)?;assert_eq!(s.turn_statistics.as_ref().unwrap().tools.native.started,1);assert_eq!(s.turn_statistics.as_ref().unwrap().tools.provider.started,0);
    assert_eq!(count.load(Ordering::SeqCst),4);assert_eq!(m.status(a).unwrap().cumulative_tool_calls,Some(2));
    for id in &ids{m.close(id)?;wait(&m,id,|s|s.phase==SessionPhase::Closed);}Ok(())
}
#[test]
fn xml_permit_is_one_observed_call_between_two_provider_rounds()->anyhow::Result<()>{
    let td=tempfile::tempdir()?;let p=profile("xml",&td)?;let id=uuid::Uuid::new_v4().to_string();let mut m=SessionManager::new();
    let setup=AcpSessionSetup::default().with_xml_loop(&["get_item".into()],false)?;
    m.open_new_with_setup(id.clone(),p.review()?,vec![],setup,true,|_|None)?;ready(&m,&id);
    let s=turn(&m,&id,1,Some(0),Some(0))?;assert_eq!(s.started_turn_count,Some(1));let t=s.completed_turn.unwrap();
    let call=m.xml_pending_call(&id,t).unwrap();let mut wrong=call.clone();wrong.id="tamper".into();
    assert!(m.xml_authorize_tool(&id,&wrong).is_err());assert_eq!(m.status(&id).unwrap().cumulative_tool_calls,Some(0));
    let permit=m.xml_authorize_tool(&id,&call)?;assert_eq!(m.status(&id).unwrap().cumulative_tool_calls,Some(1));assert!(m.xml_authorize_tool(&id,&call).is_err());
    let wire=permit.finish(ToolResult::Returned(json!({"title":"fixture"})))?.unwrap();assert_eq!(m.status(&id).unwrap().cumulative_tool_calls,Some(1));
    assert!(m.send_xml_continuation(&id,t,&wire,"result".into(),false).is_err());let follow=m.send_xml_continuation(&id,t,&wire,"result".into(),true)?;
    let s=wait(&m,&id,|s|s.phase==SessionPhase::Ready&&s.completed_turn==Some(follow)&&s.last_turn_telemetry.as_ref().is_some_and(|r|r.turn==follow));
    assert_eq!((s.started_turn_count,s.cumulative_tool_calls),(Some(2),Some(1)));assert!(s.turn_statistics.as_ref().unwrap().average_tps.unwrap()>0.);
    m.close(&id)?;wait(&m,&id,|s|s.phase==SessionPhase::Closed);Ok(())
}
