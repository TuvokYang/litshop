//! Acceptance for two independently reviewed managed research workspaces.
//! This exercises the actual Rust workspace provider, Native ACP stdio and
//! strict XML adapter. It is deliberately NOT an application RPC/TS bridge.
#![cfg(target_os="linux")]
use anyhow::{ensure,Context,Result};
use litshop_core::Library;
use litshop_plugins::{
    acp::{AcpClient,AcpConfig,AcpEvent,AcpNativeTools,AcpSessionSetup,WorkspaceArtifactReceipt},
    research_xml::{parse_tool_call,encode_tool_result},
};
use litshop_research::{
    study_project::StudyProject,study_tools::StudyToolReview,
    study_workspace_tools::StudyWorkspaceToolReview,ResearchSessionLease,
};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::BTreeSet,fs,path::PathBuf,sync::{Arc,Mutex},time::Duration};
const MARK_A:&str="LITSHOP_SYNTHETIC_PRIVATE_ROOT_A_9D6B";
const MARK_B:&str="LITSHOP_SYNTHETIC_PRIVATE_ROOT_B_49EF";
const REL:&str="results/图表.csv";
const BODY_A:&str="x,值\n1,alpha\n";
const BODY_B:&str="x,值\n2,beta\n";
const NEW_A:&str="x,值\n11,alpha-confirmed\n";
const NEW_B:&str="x,值\n22,beta-confirmed\n";
fn no_root(text:&str){
    assert!(!text.contains(MARK_A)&&!text.contains(MARK_B),"host leaked a synthetic private root marker");
}
fn sha(s:&str)->String{format!("{:x}",Sha256::digest(s.as_bytes()))}
fn names()->BTreeSet<String>{
    ["list_workspace","read_workspace_file","write_workspace_file","list_workspace_transactions","verify_workspace_artifact"]
        .into_iter().map(str::to_owned).collect()
}
fn frame(id:&str,name:&str,args:&Value)->String{
    let data=args.to_string().replace('&',"&amp;").replace('<',"&lt;").replace('>',"&gt;").replace('"',"&quot;").replace('\'',"&apos;");
    format!("<tool_call name=\"{name}\" id=\"{id}\"><arguments>{data}</arguments></tool_call>")
}
fn setup(p:&StudyProject,seen:Arc<Mutex<Vec<Value>>>)->Result<Arc<ResearchSessionLease>>{
    let project=p.snapshot()?;
    let root=p.workspace().to_path_buf();
    let mutation_root=root.clone();let mutation_id=project.id.clone();let mutation_seen=seen.clone();
    let workspace=StudyWorkspaceToolReview::prepare(p,"Two approved roots",&names())?.approve(true,move|review|{
        assert_eq!(review.workspace_root(),mutation_root.as_path());
        assert_eq!(review.project_id(),mutation_id);
        assert_eq!(review.receipt().target,REL);
        let owner_json=json!({"workspace_root":review.workspace_root(),"receipt":review.receipt(),"project_id":review.project_id()});
        mutation_seen.lock().unwrap().push(owner_json);
        Ok(true)
    })?;
    let project_scope=StudyToolReview::prepare_scope_only(p,"Two approved roots")?.approve(true)?;
    let read_root=root.clone();let read_project=project.id;
    Ok(Arc::new(ResearchSessionLease::with_workspace(None,Some(project_scope),Some(workspace))?
        .with_workspace_read_reviewer(move|review,deadline|{
            assert!(std::time::Instant::now()<deadline);
            assert_eq!(review["workspace_root"].as_str(),read_root.to_str());
            assert_eq!(review["project_id"].as_str(),Some(read_project.as_str()));
            // Owner-only review must contain this exact native root. The
            // relative invocation (not the resolved host path) stays separate.
            assert!(review["arguments"]["path"].as_str().is_none_or(|path|!path.contains(MARK_A)&&!path.contains(MARK_B)));
            seen.lock().unwrap().push(review);Ok(true)
        })?))
}
const CHILD:&str=r#"
import json,sys,hashlib
MARKERS=['LITSHOP_SYNTHETIC_PRIVATE_ROOT_A_9D6B','LITSHOP_SYNTHETIC_PRIVATE_ROOT_B_49EF']
CAP='litshop.researchTools'
SESSION='same-remote-session-id'
REL='results/图表.csv'
seq=0
def read():
 line=sys.stdin.readline()
 if not line:return None
 # Assert the actual full host wire bytes, including the handshake, prompt,
 # structured result, error and serialized metadata. The ACP peer never
 # receives the actual library or research workspace root.
 assert not any(marker in line for marker in MARKERS), line
 return json.loads(line)
def emit(value):print(json.dumps(dict(jsonrpc='2.0',**value)),flush=True)
def reply(r,value):emit(dict(id=r['id'],result=value))
def tool(turn,name,args,ok=True,session=SESSION):
 global seq
 seq+=1;rid='call-'+str(seq)
 emit(dict(id=rid,method='_litshop/research/call',params=dict(sessionId=session,turnId=turn,callId=rid,name=name,arguments=args)))
 r=read()
 assert r['id']==rid and ('result' in r)==ok,r
 if not ok:
  assert r['error']['code']==-32000,r
  return None
 val=r['result']['value']
 assert val['source']=='reviewed_study_workspace' and val['data_is_untrusted'] is True,val
 return val
r=read()
"#;
// Keep the fixture body as an actual standalone controlled ACP peer. No
// interpreter uses a workspace file path; all bytes come via tool callbacks.
const CHILD_REST:&str=r#"
assert r['method']=='initialize'
caps=r['params']['clientCapabilities']
assert caps['_meta'][CAP]=={'version':1} and not caps.get('fs') and not caps.get('terminal')
reply(r,dict(protocolVersion=1,agentCapabilities={'_meta':{CAP:{'version':1}},'sessionCapabilities':{'systemPrompt':{}}}))
r=read()
assert r['method']=='session/new' and r['params']['mcpServers']==[]
defs=r['params']['_meta'][CAP]['tools']
assert {d['name'] for d in defs}=={'list_workspace','read_workspace_file','write_workspace_file','list_workspace_transactions','verify_workspace_artifact'}
reply(r,dict(sessionId=SESSION))
while True:
 r=read()
 if r is None:break
 if r['method']=='session/close':
  reply(r,{})
  break
 assert r['method']=='session/prompt' and r['params']['sessionId']==SESSION,r
 expected=json.loads(r['params']['prompt'][-1]['text'])
 turn=r['params']['_meta'][CAP]['turnId']
 def readfile(path):return tool(turn,'read_workspace_file',{'path':path,'encoding':'utf8'})
 entries=tool(turn,'list_workspace',{'directory':'results'})['entries']
 assert any(v['path']==REL and v['kind']=='file' for v in entries),entries
 assert all(not v['path'].startswith('/') and '\\' not in v['path'] for v in entries)
 data=readfile(REL)
 assert data['path']==REL and data['project_id']==expected['project_id'] and data['generation']==expected['generation'],data
 assert data['data']==expected['body'] and data['sha256']==hashlib.sha256(expected['body'].encode()).hexdigest(),data
 for bad in ['results/missing.csv','../outside','C:/private','C:drive','//server/share','results/child\\mixed','/'+MARKERS[0]+'/secret','/'+MARKERS[1]+'/secret','results/alias.csv']:
  tool(turn,'read_workspace_file',{'path':bad,'encoding':'utf8'},False)
 tool(turn,'read_workspace_file',{'path':REL,'encoding':'utf8','workspace_root':'/'+MARKERS[1]},False)
 tool(turn,'read_workspace_file',{'path':REL,'encoding':'utf8'},False,session='foreign-session')
 if expected.get('replace') is not None:
  new=expected['replace']
  value=tool(turn,'write_workspace_file',{'path':REL,'expected_sha256':data['sha256'],'encoding':'utf8','data':new})
  receipt=value['receipt']
  newsha=hashlib.sha256(new.encode()).hexdigest()
  assert value['committed'] and receipt['target']==REL and receipt['project_id']==expected['project_id']
  assert receipt['before_sha256']==data['sha256'] and receipt['after_sha256']==newsha
  verify=tool(turn,'verify_workspace_artifact',{'receipt_id':receipt['id'],'path':REL,'expected_sha256':newsha,'expected_previous_sha256':data['sha256']})
  assert verify['current_digest_verified'] and verify['previous_digest_verified'] and verify['path']==REL
  assert verify['committed_receipt_verified'] and 'data' not in verify
  assert readfile(REL)['data']==new
  history=tool(turn,'list_workspace_transactions',{})['entries']
  assert any(row['receipt']['id']==receipt['id'] and row['receipt']['target']==REL for row in history)
 emit(dict(method='session/update',params=dict(sessionId=SESSION,update=dict(sessionUpdate='agent_message_chunk',content={'type':'text','text':'TWO_ROOT_RELATIVE_VERIFIED'}))))
 reply(r,dict(stopReason='end_turn'))
"#;
fn open(lease:&Arc<ResearchSessionLease>)->Result<AcpClient>{
    // The provider uses a private temporary ACP cwd, not either managed
    // research workspace. The only selection is this locally held lease.
    let mut cfg=AcpConfig::new(PathBuf::from("/usr/bin/python3"),vec!["-B".into(),"-c".into(),format!("{CHILD}{CHILD_REST}")]);
    cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(8);
    let mut client=AcpClient::spawn(cfg)?;
    client.initialize()?;
    let dispatcher=lease.clone();
    let guard=lease.clone();
    let native=AcpNativeTools::new_guarded(lease.tool_definitions().to_vec(),move|name,args,current|{
        dispatcher.call_tool_guarded(name,args,current)
    })?;
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Only reviewed, portable workspace-relative paths".into()))?
        .with_session_authority_guard(move||guard.authorized()))?;
    Ok(client)
}
fn native(client:&mut AcpClient,session:&str,p:&StudyProject,body:&str,replace:Option<&str>)->Result<Option<WorkspaceArtifactReceipt>>{
    let snap=p.snapshot()?;
    let mut events=vec![];
    let text=json!({"project_id":snap.id,"generation":snap.generation,"body":body,"replace":replace}).to_string();
    let result=client.prompt_with_events(session,&text,|event|events.push(event))?;
    ensure!(result.text=="TWO_ROOT_RELATIVE_VERIFIED"&&result.stop_reason=="end_turn","Controlled peer did not verify every native response");
    no_root(&serde_json::to_string(&events)?);
    no_root(&serde_json::to_string(&result)?);
    let mut artifacts=events.into_iter().filter_map(|e|match e{AcpEvent::NativeResearchReceipt{receipt,..}=>receipt.artifact,_=>None}).collect::<Vec<_>>();
    assert_eq!(artifacts.len(),usize::from(replace.is_some()));
    Ok(artifacts.pop())
}
fn xml(lease:&ResearchSessionLease,id:&str,name:&str,args:&Value)->Result<Value>{
    let allowed=lease.tool_names().iter().map(String::as_str).collect::<Vec<_>>();
    let call=parse_tool_call(&frame(id,name,args),&allowed)?.context("XML call missing")?;
    let value=lease.call_tool(&call.name,&call.arguments)?;
    let wire=encode_tool_result(&call,&value)?;
    no_root(&wire);no_root(&serde_json::to_string(&value)?);
    Ok(value)
}
fn rejected<T:std::fmt::Debug>(result:Result<T>){
    let e=result.expect_err("stale, cross-root or invalid path unexpectedly admitted");
    no_root(&format!("{e:#}"));
}
#[test]
fn actual_two_managed_roots_same_unicode_relative_path_native_xml_receipts_rebind()->Result<()>{
    // Like other workspace protocol tests, use an explicitly approved local
    // ext filesystem test directory, never tmpfs/overlay or a user's workspace.
    let t=tempfile::tempdir_in(std::env::current_dir()?)?;
    let lib=t.path().join("library");drop(Library::open(&lib)?);
    let a=StudyProject::create(&t.path().join(MARK_A),&lib,"Owner A","Synthetic scope")?;
    let b=StudyProject::create(&t.path().join(MARK_B),&lib,"Owner B","Synthetic scope")?;
    for (p,body) in [(&a,BODY_A),(&b,BODY_B)]{
        fs::create_dir(p.workspace().join("results"))?;
        fs::write(p.workspace().join(REL),body)?;
    }
    std::os::unix::fs::symlink(b.workspace().join(REL),a.workspace().join("results/alias.csv"))?;
    std::os::unix::fs::symlink(a.workspace().join(REL),b.workspace().join("results/alias.csv"))?;
    let sa=a.snapshot()?;let sb=b.snapshot()?;
    assert_ne!(sa.id,sb.id);
    // Even independently reviewed components cannot be combined across roots.
    let invalid_ws=StudyWorkspaceToolReview::prepare(&a,"A",&names())?.approve(true,|_|Ok(true))?;
    let invalid_project=StudyToolReview::prepare_scope_only(&b,"B")?.approve(true)?;
    assert!(ResearchSessionLease::with_workspace(None,Some(invalid_project),Some(invalid_ws)).is_err());
    let seen_a=Arc::new(Mutex::new(vec![]));let seen_b=Arc::new(Mutex::new(vec![]));
    let lease_a=setup(&a,seen_a.clone())?;let lease_b=setup(&b,seen_b.clone())?;
    let mut ca=open(&lease_a)?;let mut cb=open(&lease_b)?;
    let remote_a=ca.new_session()?;let remote_b=cb.new_session()?;
    assert_eq!(remote_a,remote_b,"synthetic providers use identical remote session labels");
    let receipt_a=native(&mut ca,&remote_a,&a,BODY_A,Some(NEW_A))?.unwrap();
    let receipt_b=native(&mut cb,&remote_b,&b,BODY_B,Some(NEW_B))?.unwrap();
    assert_eq!(receipt_a.path,REL);assert_eq!(receipt_b.path,REL);
    assert_eq!(receipt_a.project_id,sa.id);assert_eq!(receipt_b.project_id,sb.id);
    assert_ne!(receipt_a.receipt_id,receipt_b.receipt_id);assert_ne!(receipt_a.sha256,receipt_b.sha256);
    assert_eq!(receipt_a.sha256,sha(NEW_A));assert_eq!(receipt_b.sha256,sha(NEW_B));
    no_root(&serde_json::to_string(&(&receipt_a,&receipt_b))?);
    assert_eq!(lease_a.read_workspace_artifact(receipt_a.clone())?.bytes(),NEW_A.as_bytes());
    assert_eq!(lease_b.read_workspace_artifact(receipt_b.clone())?.bytes(),NEW_B.as_bytes());
    assert!(lease_a.read_workspace_artifact(receipt_b.clone()).is_err());
    assert!(lease_b.read_workspace_artifact(receipt_a.clone()).is_err());
    let read=json!({"path":REL,"encoding":"utf8"});
    for (lease,snap,expected,receipt,other) in [
        (&lease_a,&sa,NEW_A,&receipt_a,&receipt_b),(&lease_b,&sb,NEW_B,&receipt_b,&receipt_a)
    ]{
        let value=xml(lease,"relative-read","read_workspace_file",&read)?;
        assert_eq!(value["project_id"],snap.id);assert_eq!(value["path"],REL);assert_eq!(value["data"],expected);
        let verify=json!({"receipt_id":receipt.receipt_id,"path":REL,"expected_sha256":receipt.sha256});
        let value=xml(lease,"relative-verify","verify_workspace_artifact",&verify)?;
        assert_eq!(value["current_digest_verified"],true);
        let wrong=json!({"receipt_id":other.receipt_id,"path":REL,"expected_sha256":other.sha256});
        rejected(xml(lease,"foreign-receipt","verify_workspace_artifact",&wrong));
        for invalid in [a.workspace().join(REL).to_string_lossy().into_owned(),b.workspace().join(REL).to_string_lossy().into_owned(),
            "C:/absolute".into(),"//server/share".into(),"results/child\\mixed".into(),"../outside".into()]{
            rejected(xml(lease,"invalid-path","read_workspace_file",&json!({"path":invalid,"encoding":"utf8"})));
        }
        rejected(xml(lease,"link-denied","read_workspace_file",&json!({"path":"results/alias.csv","encoding":"utf8"})));
        rejected(xml(lease,"missing-denied","read_workspace_file",&json!({"path":"results/missing.csv","encoding":"utf8"})));
    }
    // Exact local owner reviews deliberately retain project-root display
    // context. Confirm the model-facing absence above did not break approval.
    for (seen,marker,foreign) in [(seen_a.clone(),MARK_A,MARK_B),(seen_b.clone(),MARK_B,MARK_A)]{
        let rows=seen.lock().unwrap();assert!(!rows.is_empty());
        assert!(rows.iter().all(|v|v["workspace_root"].as_str().unwrap().contains(marker)&&!v["workspace_root"].as_str().unwrap().contains(foreign)));
        assert!(rows.iter().any(|v|v["receipt"]["target"]==REL));
        assert!(rows.iter().any(|v|v["arguments"]["path"]==REL));
    }
    // Generation change invalidates A's exact lease and old connection;
    // reconnecting a new process with the *same revoked lease* is also rejected.
    let next=a.update_metadata(sa.generation,"Owner A refreshed","Synthetic changed generation")?;
    assert!(!lease_a.authorized());
    rejected(lease_a.call_tool("read_workspace_file",&read));
    rejected(ca.prompt(&remote_a,"Never disclose stale prompt"));
    let mut stale=open(&lease_a)?;
    rejected(stale.new_session());
    drop(stale);
    lease_a.revoke()?;
    assert!(lease_a.read_workspace_artifact(receipt_a.clone()).is_err());
    drop(ca);drop(lease_a);
    // Fresh explicit review of A creates a new generation-bound grant. Old
    // card receipt is not portable authority to this new session even though
    // the current bytes happen to be unchanged. B remains independently live.
    let fresh=setup(&a,seen_a)?;
    assert!(fresh.authorized()&&lease_b.authorized());
    assert!(fresh.read_workspace_artifact(receipt_a.clone()).is_err());
    let mut fresh_client=open(&fresh)?;let remote=fresh_client.new_session()?;
    assert_eq!(remote,remote_b);
    native(&mut fresh_client,&remote,&a,NEW_A,None)?;
    native(&mut cb,&remote_b,&b,NEW_B,None)?;
    let read_a=xml(&fresh,"fresh-read","read_workspace_file",&read)?;
    assert_eq!(read_a["generation"],next.generation);
    assert_eq!(read_a["data"],NEW_A);
    assert_eq!(fs::read(a.workspace().join(REL))?,NEW_A.as_bytes());
    assert_eq!(fs::read(b.workspace().join(REL))?,NEW_B.as_bytes());
    Ok(())
}
