#![cfg(target_os="linux")]
use anyhow::Result;
use litshop_plugins::{acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup},execution_result_guard::ResultGuard};
use serde_json::json;
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Duration};

const SENTINEL:&str="synthetic-host-key-3c5f0192";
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
for part in [key[:11],key[11:]]:
 emit(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':part}}}))
reply(r,dict(stopReason='end_turn'))
"#;

#[test]
fn real_acp_masks_prompt_denies_native_credentials_and_never_streams_split_secret()->Result<()> {
    let guard=ResultGuard::default();
    let project=uuid::Uuid::new_v4();
    let alias=format!("secret:{}",uuid::Uuid::new_v4());
    guard.replace_matcher_and_projector(Arc::new(|bytes|bytes.windows(SENTINEL.len()).any(|b|b==SENTINEL.as_bytes())),
        Arc::new(move|text,scope|Some(text.replace(SENTINEL,&if scope==Some(project){format!("[******; {}]",alias)}else{"[credential withheld]".into()}))));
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
    assert!(!events.contains(SENTINEL)&&!events.contains("synthetic-h")&&!events.contains("ost-key-3c5f0192"));
    Ok(())
}

#[test]
fn real_xml_result_is_withheld_before_review_or_continuation_and_prompt_history_is_masked()->Result<()>{
    use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase},agent_profiles::AgentProfile,agent_loop::ToolResult};
    let td=tempfile::tempdir()?;
    let script=td.path().join("peer.py");
    std::fs::write(&script,r#"
import json,sys
for line in sys.stdin:
 r=json.loads(line); method=r.get('method')
 if method=='initialize':result={'protocolVersion':1,'agentCapabilities':{}}
 elif method=='session/new':result={'sessionId':'xml-fixture'}
 elif method=='session/prompt':
  wire=r['params']['prompt'][0]['text']
  assert '0123456789' not in wire and '******' in wire
  text='<tool_call name="get_item" id="read-1"><arguments>{&quot;id&quot;:&quot;fixture&quot;}</arguments></tool_call>'
  print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'xml-fixture','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':text}}}}),flush=True)
  result={'stopReason':'end_turn'}
 else:result={}
 if 'id' in r:print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':result}),flush=True)
"#)?;
    let mut profile=AgentProfile::new("Credential XML fixture".into(),"/usr/bin/python3".into())?;
    profile.args=vec!["-B".into(),script.to_string_lossy().into_owned()];
    profile.timeout_seconds=5;
    let guard=ResultGuard::default();
    guard.replace_matcher(Arc::new(|bytes|bytes.windows(SENTINEL.len()).any(|b|b==SENTINEL.as_bytes())));
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    let id=uuid::Uuid::new_v4().to_string();
    let setup=AcpSessionSetup::default().with_xml_loop(&["get_item".into()],false)?;
    manager.open_new_with_setup(id.clone(),profile.review()?,vec![],setup,true,|_|None)?;
    let wait=|turn:Option<u64>|->Result<()>{
        let until=std::time::Instant::now()+Duration::from_secs(10);
        loop{
            let s=manager.status(&id).unwrap();
            if s.phase==SessionPhase::Ready&&turn.is_none_or(|t|s.completed_turn==Some(t)){return Ok(())}
            anyhow::ensure!(s.phase!=SessionPhase::Failed&&std::time::Instant::now()<until,"fixture session failed");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(None)?;
    let turn=manager.send(&id,"please mask sk-proj-SyntheticCode0123456789Example".into(),true)?;
    wait(Some(turn))?;
    let call=manager.xml_pending_call(&id,turn).expect("reviewable safe XML call");
    let effect=manager.xml_authorize_tool(&id,&call)?;
    assert!(effect.finish(ToolResult::Returned(json!({"title":SENTINEL}))).is_err());
    let saved=serde_json::to_string(&manager.history(&id)?)?;
    assert!(!saved.contains(SENTINEL)&&!saved.contains("0123456789")&&saved.contains("******"));
    assert!(manager.send_xml_continuation(&id,turn,"invented","result".into(),true).is_err());
    manager.close(&id)?;
    Ok(())
}
