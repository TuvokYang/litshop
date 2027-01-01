#![cfg(all(feature="test-agent", target_os="linux"))]
//! Actual subprocess witness for explicit native ACP research setup and direct calls.
use litshop_plugins::{acp::{AcpNativeTools,AcpSessionSetup},acp_sessions::{SessionManager,SessionPhase},agent_profiles::AgentProfile};
use std::{fs,path::PathBuf,thread,time::{Duration,Instant},sync::{Arc,atomic::{AtomicUsize,Ordering}}};
use serde_json::json;

const FIXTURE:&str=r#"
import json,sys
mode=sys.argv[1]
prompts=0
last_turn=None
session="owned-"+mode
ext="litshop.researchTools"
def native_request(method, id, params, allowed):
    print(json.dumps({"jsonrpc":"2.0","id":id,"method":"_litshop/research/"+method,"params":params}),flush=True)
    reply=json.loads(sys.stdin.readline())
    assert reply["id"]==id
    if allowed: return reply["result"]
    assert "error" in reply
for line in sys.stdin:
    v=json.loads(line); m=v.get("method"); p=v.get("params",{}); i=v.get("id")
    if m=="initialize":
        a={"sessionCapabilities":{}}
        if mode=="native":
            a["sessionCapabilities"]["systemPrompt"]={}
            a["_meta"]={ext:{"version":1}}
        r={"protocolVersion":1,"agentCapabilities":a,"authMethods":[]}
    elif m=="session/new":
        if mode=="native":
            assert p["_meta"][ext]=={"version":1,"tools":[{"name":"get_item","inputSchema":{"type":"object"}}]}
            native_request("call",701,{"sessionId":session,"turnId":"unapproved","callId":"early","name":"get_item","arguments":{}},False)
            assert p["systemPrompt"]=={"mode":"append","content":[{"type":"text","text":"explicit-host-fixture"}]}
        else:
            assert "_meta" not in p and "systemPrompt" not in p
        r={"sessionId":session}
    elif m=="session/prompt":
        wire=p["prompt"][0]["text"]
        prompts+=1
        expected="first user text" if prompts==1 else "second user text"
        if mode=="fallback" and prompts==1:
            assert json.loads(wire)=={"litshop_host_instructions":"explicit-host-fixture","explicit_user_request":expected}
            print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"user_message_chunk","content":{"type":"text","text":wire}}}}),flush=True)
        else:
            assert wire==expected
        if mode=="native":
            turn=p["_meta"][ext]["turnId"]
            assert isinstance(turn,str) and turn and turn!=last_turn
            if last_turn is not None:
                native_request("call",706,{"sessionId":session,"turnId":last_turn,"callId":"stale","name":"get_item","arguments":{}},False)
            last_turn=turn
            tools=native_request("list",702,{"sessionId":session,"turnId":turn},True)
            assert tools["tools"][0]["name"]=="get_item"
            native_request("call",703,{"sessionId":"wrong","turnId":turn,"callId":"wrong","name":"get_item","arguments":{}},False)
            result=native_request("call",704,{"sessionId":session,"turnId":turn,"callId":"good"+str(prompts),"name":"get_item","arguments":{"id":"fixture-item"}},True)
            assert result=={"value":{"id":"fixture-item"}}
            native_request("call",705,{"sessionId":session,"turnId":turn,"callId":"good"+str(prompts),"name":"get_item","arguments":{}},False)
        print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"synthetic result"}}}}),flush=True)
        r={"stopReason":"end_turn"}
    elif m=="session/close":
        r={}
    else:
        raise ValueError("unexpected method")
    if i is not None: print(json.dumps({"jsonrpc":"2.0","id":i,"result":r}),flush=True)
"#;
fn wait(manager:&SessionManager,id:&str,phase:SessionPhase){
    let until=Instant::now()+Duration::from_secs(20);
    loop{
        let s=manager.status(id).unwrap();
        if s.phase==phase{return;}
        assert!(!matches!(s.phase,SessionPhase::Failed|SessionPhase::Closed),"unexpected terminal phase: {:?}",s);
        assert!(Instant::now()<until,"session timeout");
        thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn actual_setup_and_first_turn_compatibility_only_once()->anyhow::Result<()>{
    let python=PathBuf::from("/usr/bin/python3").canonicalize()?;
    let td=tempfile::tempdir()?;
    let script=td.path().join("owned_agent.py");
    fs::write(&script,FIXTURE)?;
    let mut manager=SessionManager::new();
    let calls=Arc::new(AtomicUsize::new(0));
    for mode in ["native","fallback"]{
        let mut profile=AgentProfile::new(format!("Owned {mode}"),python.clone())?;
        profile.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Native;
        profile.args=vec![script.to_str().unwrap().to_owned(),mode.into()];
        profile.timeout_seconds=10;
        let observed=calls.clone();
        let native=if mode=="native"{Some(AcpNativeTools::new(vec![json!({"name":"get_item","inputSchema":{"type":"object"}})],move|name,args|{
            assert_eq!(name,"get_item");assert_eq!(args,&json!({"id":"fixture-item"}));
            observed.fetch_add(1,Ordering::SeqCst);Ok(args.clone())
        })?)}else{None};
        let setup=AcpSessionSetup::new(native,Some("explicit-host-fixture".into()))?;
        manager.open_new_with_setup(mode.into(),profile.review()?,vec![],setup,true,|_|None)?;
        wait(&manager,mode,SessionPhase::Ready);
        assert!(manager.send(mode,"denied".into(),false).is_err());
        if mode=="fallback"{
            assert!(manager.send(mode,"x".repeat(512*1024),true).is_err());
            assert_eq!(manager.status(mode).unwrap().phase,SessionPhase::Ready);
        }
        for user in ["first user text","second user text"]{
            manager.send(mode,user.into(),true)?;
            wait(&manager,mode,SessionPhase::Ready);
            let last=manager.last_turn(mode).unwrap();
            assert_eq!(last.user_text,user);
            assert_eq!(last.result.text,"synthetic result");
        }
        let saved=serde_json::to_string(&manager.history(mode)?)?;
        assert!(!saved.contains("explicit-host-fixture")&&!saved.contains("fixture-item"));
        let updates=format!("{:?}",manager.drain_updates(mode)?);
        assert!(!updates.contains("explicit-host-fixture")&&!updates.contains("fixture-item"));
        manager.close(mode)?;
        wait(&manager,mode,SessionPhase::Closed);
    }
    assert_eq!(calls.load(Ordering::SeqCst),2);
    Ok(())
}

#[test]
fn independent_session_rejects_scheduler_ceiling_before_process_launch()->anyhow::Result<()>{
    let dir=tempfile::tempdir()?;
    let marker=dir.path().join("launched");
    let script=dir.path().join("must_not_launch.py");
    fs::write(&script,"import pathlib,sys\npathlib.Path(sys.argv[1]).write_text('launched')\n")?;
    let mut profile=AgentProfile::new("Independent chat".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;
    profile.args=vec![script.to_str().unwrap().to_owned(),marker.to_str().unwrap().to_owned()];
    let mut manager=SessionManager::new();
    for name in ["list_study_tasks","delegate_study_task","read_coordinator_progress","task_descriptor"] {
        let tools=AcpNativeTools::new_guarded(vec![json!({"name":name,"inputSchema":{"type":"object"}})],|_,_,_|panic!("scheduler dispatcher invoked in an independent chat"))?;
        let bad=AcpSessionSetup::new(Some(tools),None)?;
        let err=manager.open_new_with_setup(uuid::Uuid::new_v4().to_string(),profile.review()?,vec![],bad,true,|_|None)
            .expect_err("research-only native catalog must be rejected before launching");
        assert!(err.to_string().contains("Independent conversation"));
    }
    let bad=AcpSessionSetup::default().with_xml_loop(&["list_study_tasks".into(),"phase_report".into()],false)?;
    let err=manager.open_new_with_setup(uuid::Uuid::new_v4().to_string(),profile.review()?,vec![],bad,true,|_|None)
        .expect_err("research-only XML catalog must be rejected before launching");
    assert!(err.to_string().contains("Independent conversation"));
    assert!(!marker.exists());
    Ok(())
}

#[test]
fn main_xml_graph_rejects_generic_project_and_wrong_local_owner_before_launch()->anyhow::Result<()>{
    let dir=tempfile::tempdir()?;
    let marker=dir.path().join("launched");
    let script=dir.path().join("must_not_launch_xml.py");
    // The witness exists solely to catch an incorrect process launch.
    fs::write(&script,"import pathlib,sys\npathlib.Path(sys.argv[1]).write_text('launched')\n")?;
    let mut profile=AgentProfile::new("Controlled XML Coordinator witness".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;
    profile.args=vec![script.to_str().unwrap().into(),marker.to_str().unwrap().into()];
    profile.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Xml;
    let project=uuid::Uuid::new_v4().to_string();
    let coordinator=uuid::Uuid::new_v4().to_string();
    let other=uuid::Uuid::new_v4().to_string();
    let names=vec!["load".into(),"inspect_prompt_graph".into(),"propose_prompt_graph".into()];
    let mut manager=SessionManager::new();
    let generic=AcpSessionSetup::default().for_project(&project,1)?.with_xml_loop(&names,false)?;
    let error=manager.open_new_with_setup(coordinator.clone(),profile.review()?,vec![],generic,true,|_|None)
        .expect_err("Generic project XML catalogue is not a main Coordinator launch");
    assert!(error.to_string().contains("Main XML workflow requires exact reviewed local Coordinator binding"));
    let exact=AcpSessionSetup::default().for_project(&project,1)?.with_xml_loop(&names,false)?.with_xml_main_coordinator(&coordinator)?;
    let error=manager.open_new_with_setup(other,profile.review()?,vec![],exact,true,|_|None)
        .expect_err("Mismatched local main Coordinator ID must not launch");
    assert!(error.to_string().contains("XML main Coordinator requires exact"));
    assert!(!marker.exists());
    Ok(())
}
