#![cfg(target_os="linux")]
use anyhow::Result;
use litshop_plugins::{acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup},execution_result_guard::ResultGuard};
use serde_json::json;
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Duration};

const SENTINEL:&str="synthetic-host-key-3c5f0192";
const NUMERIC_SENTINEL:&str="73926410582739"; // synthetic decimal, not a real credential
const NUMERIC_VALUE:u64=73926410582739;
const PEER:&str=r#"
import sys,json
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v):emit(dict(id=r['id'],result=v))
key='synthetic-host-key-3c5f0192'
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();assert key not in json.dumps(r);reply(r,dict(sessionId='S'))
r=read();wire=r['params']['prompt'][0]['text']
assert key not in wire and '******' in wire and 'secret:' in wire
assert '0123456789' not in wire and 'before ' in wire and ' after' in wire
turn=r['params']['_meta']['litshop.researchTools']['turnId']
def call(id,q):
 emit(dict(id=id,method='_litshop/research/call',params={'sessionId':'S','turnId':turn,'callId':id,'name':'search_library','arguments':{'query':q}}))
 response=read()
 assert 'error' in response and key not in json.dumps(response)
call('bad-input',key)
call('bad-output','safe')
for part in ['ordinary safe text ' * 8,key[:11],key[11:]]:
 emit(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':part}}}))
reply(r,dict(stopReason='end_turn'))
"#;

#[test]
fn real_acp_masks_prompt_denies_native_credentials_and_never_streams_split_secret()->Result<()> {
    let guard=ResultGuard::default();
    let project=uuid::Uuid::new_v4();
    let alias=format!("secret:{}",uuid::Uuid::new_v4());
    guard.replace_matcher_and_projector_with_bound(Arc::new(|bytes|bytes.windows(SENTINEL.len()).any(|b|b==SENTINEL.as_bytes())),
        Arc::new(move|text,scope|Some(text.replace(SENTINEL,&if scope==Some(project){format!("[******; {}]",alias)}else{"[credential withheld]".into()}))),SENTINEL.len());
    let calls=Arc::new(AtomicUsize::new(0));let n=calls.clone();
    let native=AcpNativeTools::new(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|_,_|{
        n.fetch_add(1,Ordering::SeqCst);Ok(json!({"secret_body":SENTINEL}))
    })?;
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),"-c".into(),PEER.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg)?;
    client.set_result_guard(guard);
    client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Research fixture".into()))?.for_project(&project.to_string(),1)?)?;
    let id=client.new_session()?;
    let mut events=vec![];
    let prompt=format!("before {} sk-proj-SyntheticCode0123456789Example after",SENTINEL);
    assert!(client.prompt_with_events(&id,&prompt,|e|events.push(e)).is_err());
    assert_eq!(calls.load(Ordering::SeqCst),1);
    let events=serde_json::to_string(&events)?;
    assert!(events.contains("ordinary safe text")&&!events.contains(SENTINEL)&&!events.contains("synthetic-h")&&!events.contains("ost-key-3c5f0192"));
    Ok(())
}

#[test]
fn actual_native_known_numeric_scalar_denied_before_dispatch_and_result_wire()->Result<()> {
    const SCRIPT:&str=r#"
import json,sys
number=73926410582739
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v):emit(dict(id=r['id'],result=v))
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();reply(r,dict(sessionId='S'))
r=read();turn=r['params']['_meta']['litshop.researchTools']['turnId']
def call(id,args):
 emit(dict(id=id,method='_litshop/research/call',params={'sessionId':'S','turnId':turn,'callId':id,'name':'search_library','arguments':args}))
 response=read()
 assert str(number) not in json.dumps(response)
 return response
assert 'error' in call('bad-input',{'nested':[{'count':number}]})
assert 'error' in call('bad-result',{'query':'numeric result'})
x=call('ordinary',{'query':'ordinary'})
assert x['result']['value']=={'count':42,'ratio':3.25,'flags':[True,False,None]}
emit(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'SCALAR_GUARD_OK'}}}))
reply(r,dict(stopReason='end_turn'))
"#;
    let guard=ResultGuard::default();
    guard.replace_matcher(Arc::new(|bytes|bytes.windows(NUMERIC_SENTINEL.len()).any(|b|b==NUMERIC_SENTINEL.as_bytes())));
    let calls=Arc::new(AtomicUsize::new(0));let n=calls.clone();
    let native=AcpNativeTools::new(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|_,args|{
        n.fetch_add(1,Ordering::SeqCst);
        if args["query"]=="ordinary"{Ok(json!({"count":42,"ratio":3.25,"flags":[true,false,null]}))}
        else{Ok(json!({"nested":[{"count":NUMERIC_VALUE}]}))}
    })?;
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),"-c".into(),SCRIPT.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg)?;client.set_result_guard(guard);client.initialize()?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Research fixture".into()))?)?;
    let id=client.new_session()?;let mut events=vec![];
    assert_eq!(client.prompt_with_events(&id,"Inspect ordinary measurements",|e|events.push(e))?.text,"SCALAR_GUARD_OK");
    assert_eq!(calls.load(Ordering::SeqCst),2);
    assert!(!serde_json::to_string(&events)?.contains(NUMERIC_SENTINEL));Ok(())
}

#[test]
#[ignore="requires isolated XDG_CONFIG_HOME for the real transcript journal"]
fn real_xml_result_is_withheld_before_review_or_continuation_and_prompt_history_is_masked()->Result<()>{
    xml_guarded_result_fixture(json!({"title":SENTINEL}),SENTINEL)
}
#[test]
#[ignore="requires isolated XDG_CONFIG_HOME for the real transcript journal"]
fn actual_xml_known_numeric_scalar_result_withheld_before_continuation()->Result<()> {
    xml_guarded_result_fixture(json!({"nested":[{"count":NUMERIC_VALUE}]}),NUMERIC_SENTINEL)
}
fn xml_guarded_result_fixture(result:serde_json::Value,forbidden:&'static str)->Result<()> {
    use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase},agent_profiles::AgentProfile,agent_loop::ToolResult};
    let td=tempfile::tempdir()?;
    let script=td.path().join("peer.py");let marker=td.path().join("peer-stage");
    std::fs::write(&script,r#"
import json,sys,pathlib
stage=pathlib.Path(sys.argv[1])
stage.write_text('started')
for line in sys.stdin:
 r=json.loads(line); method=r.get('method')
 if method=='initialize':stage.write_text('initialize');result={'protocolVersion':1,'agentCapabilities':{}}
 elif method=='session/new':stage.write_text('session/new');result={'sessionId':'xml-fixture'}
 elif method=='session/prompt':
  stage.write_text('prompt-received')
  wire=r['params']['prompt'][0]['text']
  assert '0123456789' not in wire and '******' in wire
  stage.write_text('prompt-projected')
  text='<tool_call name="get_item" id="read-1"><arguments>{&quot;id&quot;:&quot;fixture&quot;}</arguments></tool_call>'
  print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'xml-fixture','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':text}}}}),flush=True)
  result={'stopReason':'end_turn'}
 else:result={}
 if 'id' in r:print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}),flush=True)
"#)?;
    let mut profile=AgentProfile::new("Credential XML fixture".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;
    profile.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Xml;
    profile.args=vec![script.to_string_lossy().into_owned(),marker.to_string_lossy().into_owned()];
    profile.cwd=Some(td.path().to_owned());profile.timeout_seconds=10;
    let guard=ResultGuard::default();
    guard.replace_matcher(Arc::new(move|bytes|bytes.windows(forbidden.len()).any(|b|b==forbidden.as_bytes())));
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    let id=uuid::Uuid::new_v4().to_string();
    let setup=AcpSessionSetup::default().with_xml_loop(&["get_item".into()],false)?;
    manager.open_new_with_setup(id.clone(),profile.review()?,vec![],setup,true,|_|None)?;
    let wait=|turn:Option<u64>|->Result<()>{
        let until=std::time::Instant::now()+Duration::from_secs(10);
        loop{
            let s=manager.status(&id).unwrap();
            if s.phase==SessionPhase::Ready&&turn.is_none_or(|t|s.completed_turn==Some(t)){return Ok(())}
            anyhow::ensure!(s.phase!=SessionPhase::Failed&&std::time::Instant::now()<until,"fixture session failed at {:?}, turn {:?}, failure {:?}, archive_failed={}, peer_stage={}",s.phase,turn,s.connection_failure,s.transcript_persist_failed,std::fs::read_to_string(&marker).unwrap_or_else(|_|"not started".into()));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(None)?;
    let turn=manager.send(&id,"please mask sk-proj-SyntheticCode0123456789Example".into(),true)?;
    wait(Some(turn))?;
    let call=manager.xml_pending_call(&id,turn).expect("reviewable safe XML call");
    let effect=manager.xml_authorize_tool(&id,&call)?;
    assert!(effect.finish(ToolResult::Returned(result)).is_err());
    let saved=serde_json::to_string(&manager.history(&id)?)?;
    assert!(!saved.contains(forbidden)&&!saved.contains("0123456789")&&saved.contains("******"));
    assert!(manager.send_xml_continuation(&id,turn,"invented","result".into(),true).is_err());
    manager.close(&id)?;
    Ok(())
}

#[test]
fn actual_scoped_native_denials_emit_only_typed_attempt_security_signals()->Result<()>{
    use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase},agent_profiles::AgentProfile,
        execution_security_signal::{AlertCategory,SecurityAlertScope,SecurityAlertChannel,SecurityAlertSignal}};
    use std::{sync::Mutex,collections::BTreeSet,time::Instant};
    let td=tempfile::tempdir()?;
    let script=td.path().join("alert_peer.py");
    std::fs::write(&script,r#"
import sys,json
def read():return json.loads(sys.stdin.readline())
def emit(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v):emit(dict(id=r['id'],result=v))
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();reply(r,dict(sessionId='S'))
r=read()
turn=r['params']['_meta']['litshop.researchTools']['turnId']
def denied(id,name,args):
 emit(dict(id=id,method='_litshop/research/call',params={'sessionId':'S','turnId':turn,'callId':id,'name':name,'arguments':args}))
 response=read()
 assert 'error' in response and 'synthetic-host-key-3c5f0192' not in json.dumps(response)
denied('network','search_public_literature',{'query':'example'})
denied('path','search_library',{'query':'~/.ssh/id_rsa'})
denied('result','search_library',{'query':'ordinary'})
emit(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'done'}}}))
reply(r,dict(stopReason='end_turn'))
"#)?;
    let mut profile=AgentProfile::new("Security signal fixture".into(),"/usr/bin/python3".into())?;
    profile.research_transport=litshop_plugins::agent_profiles::ResearchTransport::Native;
    profile.args=vec!["-B".into(),script.to_string_lossy().into_owned()];
    profile.timeout_seconds=5;
    let project=uuid::Uuid::new_v4().to_string();let task=uuid::Uuid::new_v4().to_string();let run=uuid::Uuid::new_v4().to_string();
    let scope=SecurityAlertScope::new(&project,2,&task,&run)?;
    let signals=Arc::new(Mutex::new(Vec::<SecurityAlertSignal>::new()));let sink=signals.clone();
    let channel=SecurityAlertChannel::new(scope.clone(),move|signal|sink.lock().unwrap().push(signal));
    let guard=ResultGuard::default();
    guard.replace_matcher(Arc::new(|bytes|bytes.windows(SENTINEL.len()).any(|b|b==SENTINEL.as_bytes())));
    // A manager-wide guard has no project attempt observation authority.
    assert!(guard.check_bytes(SENTINEL.as_bytes()).is_err());assert!(signals.lock().unwrap().is_empty());
    let calls=Arc::new(AtomicUsize::new(0));let n=calls.clone();
    let native=AcpNativeTools::new(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|_,_|{
        n.fetch_add(1,Ordering::SeqCst);Ok(json!({"title":SENTINEL}))
    })?;
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    // Mismatched local launch must never attach this channel.
    let bad=AcpSessionSetup::default().with_security_alerts(channel.clone())?;
    assert!(manager.open_new_with_setup(uuid::Uuid::new_v4().to_string(),profile.review()?,vec![],bad,true,|_|None).is_err());
    let setup=AcpSessionSetup::new(Some(native),Some("Research fixture".into()))?.with_security_alerts(channel)?;
    manager.open_new_with_setup(run.clone(),profile.review()?,vec![],setup,true,|_|None)?;
    let wait=|turn:Option<u64>|->Result<()>{
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{
            let status=manager.status(&run).unwrap();
            if status.phase==SessionPhase::Ready&&turn.is_none_or(|t|status.completed_turn==Some(t)){return Ok(());}
            anyhow::ensure!(status.phase!=SessionPhase::Failed&&Instant::now()<deadline,"Fixture session failed");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(None)?;
    let turn=manager.send(&run,"Inspect reviewed literature".into(),true)?;
    // Withholding a returned host value can leave the logical attempt
    // uncertain. The security signal must survive the failure as well as a
    // normal provider end-turn; the test must not require false success.
    let deadline=Instant::now()+Duration::from_secs(10);
    loop{
        let status=manager.status(&run).unwrap();
        let observed=signals.lock().unwrap().iter().map(|s|s.category()).collect::<BTreeSet<_>>();
        if observed.len()>=3&&(status.completed_turn==Some(turn)||matches!(status.phase,SessionPhase::Failed|SessionPhase::Closed)){break;}
        anyhow::ensure!(Instant::now()<deadline,"Scoped security observations were not completed");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(calls.load(Ordering::SeqCst),1);
    {
        let signals=signals.lock().unwrap();
        assert!(!signals.is_empty()&&signals.iter().all(|s|s.scope()==&scope));
        assert_eq!(signals.iter().map(|s|s.category()).collect::<BTreeSet<_>>(),
            BTreeSet::from([AlertCategory::NetworkRequested,AlertCategory::SensitiveLocator,AlertCategory::CredentialResult]));
        let json=serde_json::to_string(&*signals)?;
        assert!(!json.contains(SENTINEL)&&!json.contains(".ssh")&&!json.contains("id_rsa")&&!json.contains("search_public_literature"));
    }
    let _=manager.close(&run);
    Ok(())
}

#[test]
fn baseline_text_is_live_before_provider_terminal_and_split_prefix_is_not_emitted()->Result<()>{
    // First peer sends a safe fragment then waits specifically for the
    // callback's cancellation. A whole-turn buffer would miss this proof
    // before the timeout path. No actual credentials or external network.
    const NORMAL:&str=r#"
import json,sys,time
def read():return json.loads(sys.stdin.readline())
def reply(r,v):print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=v)),flush=True)
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={}))
r=read();reply(r,dict(sessionId='stream-peer'))
r=read()
print(json.dumps(dict(jsonrpc='2.0',method='session/update',params={'sessionId':'stream-peer','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'live safe fragment '}}})),flush=True)
cancel=read();assert cancel['method']=='session/cancel'
reply(r,dict(stopReason='cancelled'))
"#;
    let mut cfg=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),"-c".into(),NORMAL.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg)?;client.initialize()?;let id=client.new_session()?;
    let handle=client.cancel_handle();let before=std::time::Instant::now();let mut observed=false;
    let out=client.prompt_with_updates(&id,"normal",|text|{if text.contains("live safe fragment"){observed=true;handle.cancel();}})?;
    assert!(observed&&before.elapsed()<Duration::from_secs(4)&&out.stop_reason=="cancelled");
    const SPLIT:&str=r#"
import json,sys
def read():return json.loads(sys.stdin.readline())
def reply(r,v):print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=v)),flush=True)
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={}))
r=read();reply(r,dict(sessionId='stream-peer'))
r=read()
for part in ['safe prefix ','sk-proj-Synt','heticCode0123456789Example ']:
 print(json.dumps(dict(jsonrpc='2.0',method='session/update',params={'sessionId':'stream-peer','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':part}}})),flush=True)
reply(r,dict(stopReason='end_turn'))
"#;
    let mut cfg=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),"-c".into(),SPLIT.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg)?;client.initialize()?;let id=client.new_session()?;
    let mut visible=String::new();
    assert!(client.prompt_with_updates(&id,"normal",|text|visible.push_str(text)).is_err());
    assert_eq!(visible,"safe prefix ");
    Ok(())
}
