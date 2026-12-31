//! Actual local ACP initialize/attach and tool-call transport selection.
//! No production provider, credential, network or user's device registry.
#![cfg(target_os="linux")]
use anyhow::{ensure,Context,Result};
use litshop_plugins::{acp::{AcpConnectFailure,AcpNativeTools,AcpSessionSetup},acp_sessions::{SessionManager,SessionPhase,SessionStatus},
    agent_loop::{TerminalReason,ToolResult},agent_profiles::{AgentProfile,AgentRegistry,ResearchTransport,default_registry_path},
    transport_probe::EffectiveToolMode};
use serde_json::json;
use std::{fs,path::{Path,PathBuf},process::Command,sync::{Arc,atomic::{AtomicUsize,Ordering}},thread,time::{Duration,Instant}};

const PEER:&str=r#"
import json,sys,pathlib
root=pathlib.Path(sys.argv[1]);mode=(root/'mode').read_text().strip();ext='litshop.researchTools';session='observed-fixture'
def mark(name):
 with (root/name).open('a') as f:f.write(mode+'\n')
def emit(value): print(json.dumps(dict(jsonrpc='2.0',**value)),flush=True)
for line in sys.stdin:
 q=json.loads(line);p=q.get('params',{});m=q['method'];i=q.get('id')
 if m=='initialize':
  mark('initialize')
  caps={'sessionCapabilities':{'systemPrompt':{}}} if mode=='native' else {'_meta':{'antigravity':{'systemPrompt':{'append':True}}}}
  if mode=='native':caps['_meta']={ext:{'version':1}}
  r={'protocolVersion':1,'agentCapabilities':caps,'authMethods':[{'id':'fixture-login','name':'Controlled login'}] if mode=='auth' else []}
 elif m=='session/new':
  mark('session-new');assert not p.get('mcpServers')
  if mode=='auth':
   emit(dict(id=i,error={'code':-32000,'message':'authentication required'}));continue
  if ext in p.get('_meta',{}):
   assert mode=='native' and {t['name'] for t in p['_meta'][ext]['tools']}=={'get_item'}
   mark('native-selected')
  elif p.get('_meta',{}).get('antigravity',{}).get('systemPrompt',{}).get('append'):
   assert mode=='xml';mark('xml-selected')
  r={'sessionId':session}
 elif m=='authenticate':mark('unexpected-auth');raise AssertionError('Owner refused login')
 elif m=='session/prompt':
  if mode=='native':
   turn=p['_meta'][ext]['turnId'];emit(dict(id='tool-1',method='_litshop/research/call',params={'sessionId':session,'turnId':turn,'callId':'actual-one','name':'get_item','arguments':{'id':'fixture'}}));
   reply=json.loads(sys.stdin.readline());assert reply['result']['value']=={'fixture':'native'};out='Native tool receipt'
  else:
   text=p['prompt'][-1]['text']
   if text.startswith('<tool_result '):assert 'xml' in text;out='XML tool receipt'
   else:out='<tool_call name="get_item" id="xml-one"><arguments>{&quot;id&quot;:&quot;fixture&quot;}</arguments></tool_call>'
  emit(dict(method='session/update',params={'sessionId':session,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':out}}}));r={'stopReason':'end_turn'}
 elif m=='session/close':r={}
 else:raise ValueError(m)
 if i is not None:emit(dict(id=i,result=r))
"#;
fn wait(m:&SessionManager,id:&str,check:impl Fn(&SessionStatus)->bool)->Result<SessionStatus>{
    let end=Instant::now()+Duration::from_secs(15);
    loop{let s=m.status(id).context("Session unavailable")?;if check(&s){return Ok(s)}
        ensure!(Instant::now()<end,"Controlled session deadline: {:?}",s.phase);thread::sleep(Duration::from_millis(10));}
}
fn close(m:&mut SessionManager,id:&str)->Result<()>{
    let epoch=m.status(id).context("Session unavailable")?.session_epoch;
    m.request_owned_worker_close(id)?;let end=Instant::now()+Duration::from_secs(15);
    while !m.worker_reaped(id,&epoch){ensure!(Instant::now()<end,"Controlled worker not reaped");thread::sleep(Duration::from_millis(10));}
    m.forget_closed(id)
}
fn count(root:&Path,name:&str)->usize{fs::read_to_string(root.join(name)).map(|s|s.lines().count()).unwrap_or(0)}
fn native_setup(calls:Arc<AtomicUsize>)->Result<AcpSessionSetup>{
    let def=json!({"name":"get_item","description":"Synthetic read only","inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false}});
    AcpSessionSetup::new(Some(AcpNativeTools::new_guarded(vec![def],move|name,args,guard|{
        ensure!(name=="get_item"&&args["id"]=="fixture"&&guard(),"Wrong actual native call");
        calls.fetch_add(1,Ordering::SeqCst);Ok(json!({"fixture":"native"}))
    })?),Some("Reviewed native fixture".into()))
}
#[test]
fn actual_both_transport_freezes_initialize_and_never_falls_back_or_authenticates()->Result<()>{
    let dir=tempfile::tempdir()?;let root=dir.path().canonicalize()?.join(format!("litshop-transport-{}",uuid::Uuid::new_v4()));
    for part in ["config/litshop","home","cache","data","tmp"]{fs::create_dir_all(root.join(part))?;}
    let result=Command::new(std::env::current_exe()?)
        .args(["--exact","isolated_transport_worker","--ignored","--nocapture"]).env_clear().env("PATH","/usr/bin:/bin")
        .env("HOME",root.join("home")).env("XDG_CONFIG_HOME",root.join("config")).env("XDG_CACHE_HOME",root.join("cache"))
        .env("XDG_DATA_HOME",root.join("data")).env("TMPDIR",root.join("tmp")).env("LITSHOP_TRANSPORT_TEST_ROOT",&root).output()?;
    let stdout=String::from_utf8_lossy(&result.stdout);
    ensure!(result.status.success()&&stdout.contains("test isolated_transport_worker ... ok"),"Controlled transport fixture failed:\n{}\n{}",stdout,String::from_utf8_lossy(&result.stderr));Ok(())
}
#[test]
#[ignore="Requires canonical fresh isolated fixture root; wrapper above"]
fn isolated_transport_worker()->Result<()>{
    let root=PathBuf::from(std::env::var_os("LITSHOP_TRANSPORT_TEST_ROOT").context("Isolated fixture root required")?);
    let suffix=root.file_name().and_then(|n|n.to_str()).and_then(|n|n.strip_prefix("litshop-transport-")).context("Invalid fixture root")?;
    ensure!(uuid::Uuid::parse_str(suffix)?.get_version_num()==4&&root.canonicalize()?==root&&!root.join("peer.py").exists(),"Refusing nonfresh fixture");
    let script=root.join("peer.py");fs::write(&script,PEER)?;fs::write(root.join("mode"),"native")?;
    let mut p=AgentProfile::new("Controlled Both".into(),Path::new("/usr/bin/python3").canonicalize()?)?;
    p.args=vec![script.to_str().unwrap().into(),root.to_str().unwrap().into()];p.timeout_seconds=10;
    let registry=default_registry_path()?;let mut saved=AgentRegistry::load(&registry)?;saved.insert(p.clone())?;saved.save(&registry)?;
    let mut m=SessionManager::new();let calls=Arc::new(AtomicUsize::new(0));
    let initial=p.review()?;assert!(initial.effective_tool_transport().is_err());
    assert!(m.open_new_with_setup("unprobed".into(),initial.clone(),vec![],native_setup(calls.clone())?,true,|_|None).is_err());
    assert_eq!(count(&root,"initialize"),0);
    m.open_new("probe".into(),initial,vec![],true,|_|None)?;
    let s=wait(&m,"probe",|s|matches!(s.phase,SessionPhase::Ready|SessionPhase::Failed))?;
    assert_eq!(s.phase,SessionPhase::Ready);assert!(s.transport_observation.unwrap().native_v1);close(&mut m,"probe")?;
    let frozen=p.review()?;assert_eq!(frozen.effective_tool_transport()?.mode(),EffectiveToolMode::Native);
    m.open_new_with_setup("native".into(),frozen.clone(),vec![],native_setup(calls.clone())?,true,|_|None)?;
    assert_eq!(wait(&m,"native",|s|matches!(s.phase,SessionPhase::Ready|SessionPhase::Failed))?.phase,SessionPhase::Ready);
    let turn=m.send("native","Owner native test".into(),true)?;
    assert_eq!(wait(&m,"native",|s|s.completed_turn==Some(turn)||s.phase==SessionPhase::Failed)?.phase,SessionPhase::Ready);
    assert_eq!(calls.load(Ordering::SeqCst),1);close(&mut m,"native")?;
    // A synthetic external runtime datum changes capability without changing
    // the reviewed executable/profile. The exact reviewed Native choice
    // must fail at fresh initialize, before any session/new or retry.
    fs::write(root.join("mode"),"xml")?;let attached=count(&root,"session-new");let inits=count(&root,"initialize");
    m.open_new_with_setup("changed".into(),frozen.clone(),vec![],native_setup(calls.clone())?,true,|_|None)?;
    let changed=wait(&m,"changed",|s|s.phase==SessionPhase::Failed)?;
    assert_eq!(changed.connection_failure,Some(AcpConnectFailure::ToolTransportChanged));assert_eq!(count(&root,"session-new"),attached);assert_eq!(count(&root,"initialize"),inits+1);
    assert!(!changed.transport_observation.unwrap().native_v1);close(&mut m,"changed")?;
    assert_eq!(frozen.effective_tool_transport()?.mode(),EffectiveToolMode::Native);
    let new=p.review()?;assert!(new.effective_tool_transport()?.uses_xml());
    let setup=AcpSessionSetup::new(None,Some("Reviewed XML fixture".into()))?.with_xml_loop(&["get_item".into()],false)?;
    m.open_new_with_setup("xml".into(),new,vec![],setup,true,|_|None)?;
    assert_eq!(wait(&m,"xml",|s|matches!(s.phase,SessionPhase::Ready|SessionPhase::Failed))?.phase,SessionPhase::Ready);
    let turn=m.send("xml","Owner XML test".into(),true)?;wait(&m,"xml",|s|s.completed_turn==Some(turn)||s.phase==SessionPhase::Failed)?;
    let call=m.xml_pending_call("xml",turn).context("Actual XML call unavailable")?;
    let receipt=m.xml_authorize_tool("xml",&call)?.finish(ToolResult::Returned(json!({"fixture":"xml"})))?.context("XML result continuation missing")?;
    let finished=m.send_xml_continuation("xml",turn,&receipt,"Reviewed fixture result".into(),true)?;
    wait(&m,"xml",|s|s.completed_turn==Some(finished)||s.phase==SessionPhase::Failed)?;
    assert_eq!(m.logical_terminal("xml").unwrap().reason,TerminalReason::Completed);close(&mut m,"xml")?;
    assert_eq!(count(&root,"native-selected"),1);assert_eq!(count(&root,"xml-selected"),1);
    // Initialize still yields truthful XML-compatible observation when the
    // actual provider refuses session creation without an owner login.
    fs::write(root.join("mode"),"auth")?;
    m.open_new("auth-refused".into(),p.review()?,vec![],true,|_|None)?;
    let refused=wait(&m,"auth-refused",|s|s.phase==SessionPhase::Failed)?;
    assert!(matches!(refused.connection_failure,Some(AcpConnectFailure::AuthenticationRequired|AcpConnectFailure::AuthenticationDeclined|AcpConnectFailure::AuthenticationUnavailable)));
    assert!(!refused.transport_observation.unwrap().native_v1);assert_eq!(count(&root,"unexpected-auth"),0);close(&mut m,"auth-refused")?;
    p.revision=2;p.research_transport=ResearchTransport::Both;saved.update(p.clone(),1)?;saved.save(&registry)?;
    assert!(p.review()?.effective_tool_transport().is_err(),"Edited profile must not inherit prior observation");
    Ok(())
}
