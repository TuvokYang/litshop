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
    if ok: assert r['result']['value']=={'items':[{'title':'private body sentinel'}]},r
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
send(dict(method='session/update',params={'sessionId':'S','update':{'sessionUpdate':'native_research_receipt','call_id':'forged','receipt':{'result_bytes':12,'returned_entries':99}}}))
call('valid',ok=True)
call('failed',callId='failed')
call('denied',callId='local-denied')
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
        match calls.fetch_add(1,Ordering::SeqCst){0=>Ok(json!({"items":[{"title":"private body sentinel"}]})),1=>anyhow::bail!("owned fixture fails"),_=>Err(litshop_plugins::acp::native_research_denied())}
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
    assert_eq!(phases,vec![("call-1","search_library",NativeResearchPhase::Running),("call-1","search_library",NativeResearchPhase::Returned),("failed","search_library",NativeResearchPhase::Running),("failed","search_library",NativeResearchPhase::DeniedOrUncertain),("local-denied","search_library",NativeResearchPhase::Running),("local-denied","search_library",NativeResearchPhase::Denied)]);
    let receipts=events.iter().filter_map(|event|match event{AcpEvent::NativeResearchReceipt{call_id,receipt}=>Some((call_id,receipt)),_=>None}).collect::<Vec<_>>();
    assert_eq!(receipts.len(),1);
    assert_eq!(receipts[0].0,"call-1");
    assert_eq!(receipts[0].1.returned_entries,Some(1));
    assert_eq!(receipts[0].1.count_kind,Some(litshop_plugins::acp::NativeResearchCountKind::Entries));
    assert_eq!(receipts[0].1.result_bytes,serde_json::to_vec(&json!({"items":[{"title":"private body sentinel"}]})).unwrap().len());
    let serialized=serde_json::to_string(&events).unwrap();
    assert!(!serialized.contains("abc")&&!serialized.contains("private body sentinel")&&!serialized.contains("forged"));

    assert_eq!(c.prompt_with_updates(&session,"read again", |_|{}).unwrap().stop_reason,"end_turn");
    revoked.store(true,Ordering::Release);
    assert_eq!(c.prompt_with_updates(&session,"revoked", |_|{}).unwrap().stop_reason,"end_turn");
    revoked.store(false,Ordering::Release);
    let handle=c.cancel_handle();
    assert_eq!(c.prompt_with_updates(&session,"cancel", |_|handle.cancel()).unwrap().stop_reason,"cancelled");
    assert_eq!(counter.load(Ordering::SeqCst),3);
}

#[test]
fn duplicate_raw_native_argument_is_rejected_before_dispatch() {
    // This fixture emits raw JSON instead of serializing a Python dict (a
    // dict could not represent both decoded spellings of the same key).
    const DUPLICATE_CHILD:&str=r#"
import json,sys
def read(): return json.loads(sys.stdin.readline())
def reply(r,result): print(json.dumps(dict(jsonrpc='2.0',id=r['id'],result=result)),flush=True)
r=read()
assert r['method']=='initialize'
reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}},futureProtocolWeight=0.25))
r=read()
assert r['method']=='session/new'
reply(r,dict(sessionId='S'))
r=read()
assert r['method']=='session/prompt'
turn=r['params']['_meta']['litshop.researchTools']['turnId']
params=dict(sessionId='S',turnId=turn,callId='duplicate-raw',name='search_library')
prefix=json.dumps(dict(jsonrpc='2.0',id='duplicate',method='_litshop/research/call',params=params))
print(prefix[:-2]+r', "arguments":{"query":"first","\u0071uery":"second"}}}',flush=True)
# If an old permissive host resolves the duplicate, it would send a response
# and dispatch before this synthetic agent returns successfully.
if sys.stdin.readline(): reply(r,dict(stopReason='end_turn'))
"#;
    let counter=Arc::new(AtomicUsize::new(0));
    let calls=counter.clone();
    let native=AcpNativeTools::new(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|_,_|{
        calls.fetch_add(1,Ordering::SeqCst);
        Ok(json!({"must_not_dispatch":true}))
    }).unwrap();
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-c".into(),DUPLICATE_CHILD.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg).unwrap();
    let init=client.initialize().unwrap();
    assert_eq!(init["futureProtocolWeight"],0.25);
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Synthetic duplicate fixture".into())).unwrap()).unwrap();
    let session=client.new_session().unwrap();
    let result=client.prompt(&session,"read");
    let error=result.expect_err("duplicate raw object key must reject ACP frame");
    assert!(format!("{error:#}").contains("duplicate"),"{error:#}");
    assert_eq!(counter.load(Ordering::SeqCst),0);
}

/// The displayed report is submitted by the authorized dispatcher, never an
/// arbitrary provider notification or a stale/rejected tool invocation.
#[test]
fn native_report_body_only_for_the_accepted_exact_completion() {
    const CHILD_REPORT:&str=r#"
import json,sys
def read(): return json.loads(sys.stdin.readline())
def emit(v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v): emit(dict(id=r['id'],result=v))
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();reply(r,dict(sessionId='R'))
r=read();t=r['params']['_meta']['litshop.researchTools']['turnId']
args={'outcome':'completed','report':'Owner-facing report, not raw JSON','checklist':[{'item':'Recorded','done':True}],'dependencies':[]}
def call(cid,turn,a,ok):
 emit(dict(id=cid,method='_litshop/research/call',params={'sessionId':'R','turnId':turn,'callId':cid,'name':'complete','arguments':a}))
 assert ('result' in read())==ok
call('stale','previous',args,False)
call('invalid',t,dict(args,outcome='invalid'),False)
call('complete_1',t,args,True)
reply(r,dict(stopReason='end_turn'))
"#;
    let tools=AcpNativeTools::new_guarded(vec![litshop_plugins::lifecycle_wire::definition("complete").unwrap()],|_,_,current| {anyhow::ensure!(current(),"stale turn"); Ok(json!({"report_recorded":true,"terminal":true,"success_verified":false}))}).unwrap();
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),"-c".into(),CHILD_REPORT.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(8);
    let mut c=AcpClient::spawn(cfg).unwrap();c.initialize().unwrap();
    c.set_session_setup(AcpSessionSetup::new(Some(tools),Some("Local receipt fixture".into())).unwrap()).unwrap();
    let sid=c.new_session().unwrap();let mut reports=vec![];
    c.prompt_with_events(&sid,"hello",|event|{
        if let AcpEvent::NativeLifecycleReport{call_id,name,arguments}=event {reports.push((call_id,name,arguments));}
    }).unwrap();
    assert_eq!(reports.len(),1); assert_eq!(reports[0].0,"complete_1");assert_eq!(reports[0].1,"complete");
    assert_eq!(reports[0].2["report"],"Owner-facing report, not raw JSON");assert_eq!(reports[0].2["checklist"][0]["done"],true);
}

/// Actual stdio: invalid target args cannot reach the host dispatcher; a
/// host adapter that mistakenly returns an absolute path/unknown metadata
/// cannot disclose them, even when the request itself was legal.
#[test]
fn workspace_native_results_fail_closed_without_disclosing_absolute_paths(){
    const CHILD_WORKSPACE:&str=r#"
import json,sys
def read(): return json.loads(sys.stdin.readline())
def emit(v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v): emit(dict(id=r['id'],result=v))
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();assert r['method']=='session/new'
assert 'private-root-sentinel' not in json.dumps(r)
reply(r,dict(sessionId='W'))
r=read();turn=r['params']['_meta']['litshop.researchTools']['turnId']
def call(cid,path,ok):
 emit(dict(id=cid,method='_litshop/research/call',params={'sessionId':'W','turnId':turn,'callId':cid,'name':'read_workspace_file','arguments':{'path':path,'encoding':'utf8'}}))
 response=read()
 assert ('result' in response)==ok,response
 assert 'private-root-sentinel' not in json.dumps(response),response
 if ok:
  assert response['result']['value']['path']==path
  assert response['result']['value']['data']=='Exact evidence /home/example/raw.txt'
for i,path in enumerate(['/tmp/invalid','C:/invalid','C:relative','//server/share','a/../b','a\\mixed']):
 call('invalid'+str(i),path,False)
call('valid','data.txt',True)
call('leaky-path','data.txt',False)
call('leaky-metadata','data.txt',False)
reply(r,dict(stopReason='end_turn'))
"#;
    let n=Arc::new(AtomicUsize::new(0));let counter=n.clone();
    let tools=AcpNativeTools::new_guarded(vec![json!({"name":"read_workspace_file","inputSchema":{"type":"object"}})],move|_,args,current|{
        anyhow::ensure!(current(),"stale turn");
        assert_eq!(args["path"],"data.txt");
        let count=counter.fetch_add(1,Ordering::SeqCst);
        let mut value=json!({"project_id":"00000000-0000-4000-a000-000000000001","generation":1,
            "source":"reviewed_study_workspace","data_is_untrusted":true,"path":"data.txt","offset":0,
            "total_bytes":36,"sha256":"a".repeat(64),"encoding":"utf8","data":"Exact evidence /home/example/raw.txt","next_offset":null});
        if count==1{value["path"]=json!("/private-root-sentinel/data.txt");}
        if count==2{value["workspace_root"]=json!(r"C:\private-root-sentinel");}
        Ok(value)
    }).unwrap();
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),"-c".into(),CHILD_WORKSPACE.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut c=AcpClient::spawn(cfg).unwrap();c.initialize().unwrap();
    c.set_session_setup(AcpSessionSetup::new(Some(tools),Some("Relative workspace paths only".into())).unwrap()).unwrap();
    let sid=c.new_session().unwrap();let mut events=vec![];
    assert_eq!(c.prompt_with_events(&sid,"test workspace",|e|events.push(e)).unwrap().stop_reason,"end_turn");
    assert_eq!(n.load(Ordering::SeqCst),3);
    assert_eq!(events.iter().filter(|e|matches!(e,AcpEvent::NativeResearchReceipt{..})).count(),1);
    assert_eq!(events.iter().filter(|e|matches!(e,AcpEvent::NativeResearchTool{phase:NativeResearchPhase::DeniedOrUncertain,..})).count(),2);
    assert!(!serde_json::to_string(&events).unwrap().contains("private-root-sentinel"));
}

#[test]
fn native_scoped_read_result_guard_withholds_prepared_result_at_both_release_boundaries(){
    const PEER:&str=r#"
import json,sys
def read(): return json.loads(sys.stdin.readline())
def send(v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,result): send(dict(id=r['id'],result=result))
r=read();reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{'litshop.researchTools':{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read();reply(r,dict(sessionId='S'))
r=read();turn=r['params']['_meta']['litshop.researchTools']['turnId']
for i in range(3):
 send(dict(id=100+i,method='_litshop/research/call',params=dict(sessionId='S',turnId=turn,callId='scope-'+str(i),name='search_library',arguments={'query':'fixture'})))
 response=read();assert response['id']==100+i
 if i<2:
  assert 'error' in response and 'private read result sentinel' not in json.dumps(response),response
 else:
  assert response['result']['value']['items'][0]['title']=='private read result sentinel',response
reply(r,dict(stopReason='end_turn'))
"#;
    let dispatches=Arc::new(AtomicUsize::new(0));let dispatched=dispatches.clone();
    let fences=Arc::new(AtomicUsize::new(0));let check=fences.clone();
    let tools=AcpNativeTools::new_guarded(vec![json!({"name":"search_library","inputSchema":{"type":"object"}})],move|_,_,_|{
        dispatched.fetch_add(1,Ordering::SeqCst);
        Ok(json!({"items":[{"title":"private read result sentinel"}]}))
    }).unwrap().with_scoped_read_result_guard(["search_library".to_owned()].into_iter().collect(),move|name|{
        assert_eq!(name,"search_library");
        // 0: stale after provider return, before recording success.
        // 1/2: valid first check, stale immediately before send.
        // 3/4: still current on both actual release checks.
        !matches!(check.fetch_add(1,Ordering::SeqCst),0|2)
    }).unwrap();
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-c".into(),PEER.into()]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(5);
    let mut client=AcpClient::spawn(cfg).unwrap();client.initialize().unwrap();
    client.set_session_setup(AcpSessionSetup::new(Some(tools),Some("Synthetic read release test".into())).unwrap()).unwrap();
    let session=client.new_session().unwrap();let mut events=vec![];
    assert_eq!(client.prompt_with_events(&session,"read",|e|events.push(e)).unwrap().stop_reason,"end_turn");
    assert_eq!(dispatches.load(Ordering::SeqCst),3);assert_eq!(fences.load(Ordering::SeqCst),5);
    let receipts=events.iter().filter_map(|e|match e{AcpEvent::NativeResearchReceipt{call_id,..}=>Some(call_id.as_str()),_=>None}).collect::<Vec<_>>();
    assert_eq!(receipts,vec!["scope-2"]);
    assert!(events.iter().any(|e|matches!(e,AcpEvent::NativeResearchTool{call_id,phase:NativeResearchPhase::Denied,..} if call_id=="scope-0")));
    assert!(events.iter().any(|e|matches!(e,AcpEvent::NativeResearchTool{call_id,phase:NativeResearchPhase::DeniedOrUncertain,..} if call_id=="scope-1")));
    assert!(!serde_json::to_string(&events).unwrap().contains("private read result sentinel"));
}
