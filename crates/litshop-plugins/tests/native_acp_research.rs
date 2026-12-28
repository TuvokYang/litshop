#![cfg(unix)]
use litshop_plugins::acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup,AcpEvent,NativeResearchPhase};
use serde_json::json;
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::Duration};

const CHILD:&str=r#"
import json,sys
def read(): return json.loads(sys.stdin.readline())
def send(v): print(json.dumps(dict(jsonrpc="2.0",**v)),flush=True)
def reply(r,result): send(dict(id=r['id'],result=result))
turn='outside'
def call(id,session='S',name='search_library',callId='call-1',ok=False,turnId=None):
    send(dict(id=id,method='_litshop/research/call',params=dict(sessionId=session,turnId=turnId or turn,callId=callId,name=name,arguments={"query":"abc"})))
    r=read()
    assert r['id']==id,r
    assert ('result' in r)==ok,r
    if ok: assert r['result']['value']=={'test':True},r
r=read()
assert r['method']=='initialize',r
assert r['params']['clientCapabilities']['_meta']['litshop.researchTools']=={'version':1},r
reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read()
assert r['method']=='session/new' and r['params']['mcpServers']==[],r
assert r['params']['_meta']['litshop.researchTools']['tools'][0]['name']=='search_library',r
assert r['params']['systemPrompt']['mode']=='append',r
call('outside',callId='outside')
reply(r,dict(sessionId='S'))
r=read()
assert r['method']=='session/prompt',r
turn=r['params']['_meta']['litshop.researchTools']['turnId']
send(dict(method='_litshop/research/call',params=dict(sessionId='S',turnId=turn,callId='notify',name='search_library',arguments={})))
call('foreign',session='foreign',callId='foreign')
call('unknown',name='invented',callId='unknown')
send(dict(id='list',method='_litshop/research/list',params={'sessionId':'S','turnId':turn}))
assert read()['result']['tools'][0]['name']=='search_library'
send(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'native_research_tool','call_id':'forged','name':'search_library','phase':'returned'}}))
call('valid',ok=True)
call('failed',callId='failed')
call('duplicate')
reply(r,dict(stopReason='end_turn'))
r=read()
old_turn=turn
turn=r['params']['_meta']['litshop.researchTools']['turnId']
assert turn!=old_turn
call('delayed',callId='fresh-delayed',turnId=old_turn)
call('replay')
reply(r,dict(stopReason='end_turn'))
r=read()
turn=r['params']['_meta']['litshop.researchTools']['turnId']
call('revoked',callId='revoked')
reply(r,dict(stopReason='end_turn'))
r=read()
turn=r['params']['_meta']['litshop.researchTools']['turnId']
send(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'cancel me'}}}))
cancel=read()
assert cancel['method']=='session/cancel',cancel
call('cancelled',callId='new-cancelled')
reply(r,dict(stopReason='cancelled'))
"#;
#[test]
fn actual_stdio_dispatch_only_during_authorized_prompt_and_no_notification_or_replay() {
    let counter=Arc::new(AtomicUsize::new(0));
    let calls=counter.clone();
    let tools=AcpNativeTools::new(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|name,args|{
        assert_eq!(name,"search_library");assert_eq!(args,&json!({"query":"abc"}));
        if calls.fetch_add(1,Ordering::SeqCst)==0 {Ok(json!({"test":true}))} else {anyhow::bail!("owned fixture fails")}
    }).unwrap();
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-c".into(),CHILD.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut c=AcpClient::spawn(cfg).unwrap();
    c.initialize().unwrap();
    let revoked=Arc::new(AtomicBool::new(false));
    let guard=revoked.clone();
    c.set_session_setup(AcpSessionSetup::new(Some(tools),Some("Trusted research instructions".into())).unwrap()
        .with_authority_guard(move|| !guard.load(Ordering::Acquire))).unwrap();
    let session=c.new_session().unwrap();
    let mut events=vec![];
    assert_eq!(c.prompt_with_events(&session,"read", |event|events.push(event)).unwrap().stop_reason,"end_turn");
    let phases=events.iter().filter_map(|event|match event{AcpEvent::NativeResearchTool{call_id,name,phase}=>Some((call_id.as_str(),name.as_str(),*phase)),_=>None}).collect::<Vec<_>>();
    assert_eq!(phases,vec![("call-1","search_library",NativeResearchPhase::Running),("call-1","search_library",NativeResearchPhase::Returned),("failed","search_library",NativeResearchPhase::Running),("failed","search_library",NativeResearchPhase::DeniedOrUncertain)]);
    assert!(!serde_json::to_string(&events).unwrap().contains("abc"));
    assert_eq!(c.prompt_with_updates(&session,"read again", |_|{}).unwrap().stop_reason,"end_turn");
    revoked.store(true,Ordering::Release);
    assert_eq!(c.prompt_with_updates(&session,"revoked", |_|{}).unwrap().stop_reason,"end_turn");
    revoked.store(false,Ordering::Release);
    let handle=c.cancel_handle();
    assert_eq!(c.prompt_with_updates(&session,"cancel", |_|handle.cancel()).unwrap().stop_reason,"cancelled");
    assert_eq!(counter.load(Ordering::SeqCst),2);
}
