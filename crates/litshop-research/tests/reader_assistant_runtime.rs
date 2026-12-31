#![cfg(target_os = "linux")]
//! Actual ACP process, immutable original attachment, fresh cache-first lookup
//! and two physical requests in the same selected-document thread. No network,
//! external provider accounts, real document contents, or changed owner config.
use anyhow::{ensure, Context, Result};
use litshop_core::{Library, LibraryReader, reader_assistant::{ReaderAssistantAnchor, ReaderAssistantMessage, ReaderAssistantRecord, ReaderAssistantRole, ReaderAssistantSource}};
use litshop_plugins::{agent_profiles::{AgentProfile, AgentRegistry}, execution_result_guard::ResultGuard};
use litshop_research::reader_assistant_runtime::{ReaderAction, ReaderAssistantLaunch, ReaderAssistantRuntime, ReaderDisposition, ReaderPhase, ReaderPoll, ReaderRequestId, ReaderTerminal};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant}};
use uuid::Uuid;

const SELECTION: &str = "A selected reading passage.";
const PEER: &str = r#"#!/usr/bin/python3
import json,sys,pathlib
with pathlib.Path(__file__).with_name('spawned').open('a') as f: f.write('spawn\n')
sid='reader-owned-fixture'; count=0; active=None
def send(o): print(json.dumps(o),flush=True)
def chunk(t): send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':t}}}})
for line in sys.stdin:
    r=json.loads(line); method=r.get('method'); p=r.get('params',{}); i=r.get('id')
    if method=='initialize':
        result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
    elif method=='session/new':
        assert not p.get('mcpServers') and '_meta' not in p
        result={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}}
    elif method=='session/prompt':
        assert '_meta' not in p and len(p['prompt'])==1
        wire=p['prompt'][0]['text']; instruction,body=wire.split('\n',1)
        assert 'quoted data' in instruction and 'Do not call tools' in instruction
        data=json.loads(body); assert set(data)=={'selection','reading_request'}
        assert data['selection']=='A selected reading passage.'
        req=data['reading_request']; count+=1
        if req['action']=='translate':
            assert count==1 and req=={'action':'translate','target_language':'zh-CN'}
            chunk('Translated selection.'); result={'stopReason':'end_turn'}
        elif req['question']=='Slow proof':
            assert count==3; active=i; chunk('Active reading proof '); continue
        else:
            assert req['question'] in ('Explain this passage','Continue discussing the passage')
            chunk('Reader discussion turn '+str(count)+'.'); result={'stopReason':'end_turn'}
    elif method=='session/cancel':
        assert active is not None; send({'jsonrpc':'2.0','id':active,'result':{'stopReason':'cancelled'}}); active=None; continue
    elif method=='session/close': result={}
    else: raise ValueError(method)
    if i is not None: send({'jsonrpc':'2.0','id':i,'result':result})
"#;
fn wait(runtime:&mut ReaderAssistantRuntime, id:Uuid, mut done:impl FnMut(&ReaderPoll)->bool) -> Result<ReaderPoll> {
    let deadline=Instant::now()+Duration::from_secs(12);
    loop {
        let poll=runtime.poll(id)?;
        if done(&poll) { return Ok(poll) }
        ensure!(Instant::now()<deadline && !matches!(poll.phase,ReaderPhase::Failed|ReaderPhase::Closed),"Reading fixture did not reach expected state");
        thread::sleep(Duration::from_millis(10));
    }
}
fn finish(runtime:&mut ReaderAssistantRuntime, request:ReaderRequestId)->Result<ReaderTerminal> {
    let value=wait(runtime,request.session,|p|p.terminal.is_some())?.terminal.context("Missing real terminal")?;
    assert_eq!(value.request,request); Ok(value)
}
fn launch(registry:&Path, profile:&str, source:&ReaderAssistantSource, model:Option<&str>)->Result<ReaderAssistantLaunch> {
    ReaderAssistantLaunch::prepare(registry,profile,source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:SELECTION.len() as u64},SELECTION.into(),model)
}
#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME and TMPDIR on canonical local filesystem"]
fn actual_reading_assistant_translation_cache_conversation_and_cancel()->Result<()> {
    let root=tempfile::tempdir()?;
    let mut library=Library::open(root.path().join("library"))?;
    let unit=library.create("Synthetic reading unit")?;
    let file=root.path().join("fixture.md");fs::write(&file,SELECTION)?;library.add_attachment(&unit,&file)?;
    let original=library.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:original.id.clone(),attachment_version:original.version,delta_id:None,sha256:original.sha256.clone()};
    let reader=LibraryReader::open(library.root())?;
    let executable=root.path().join("reader-peer");fs::write(&executable,PEER)?;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("private fixture profile".into(),executable)?;profile.timeout_seconds=10;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let review=launch(&registry_path,&profile.id,&source,Some("fixture-model"))?;
    let expected_key=review.cache_key("zh-CN")?.context("Explicit model should allow cache lookup")?;
    let unknown=launch(&registry_path,&profile.id,&source,None)?;assert!(unknown.cache_key("zh-CN")?.is_none());
    let mut runtime=ReaderAssistantRuntime::new(ResultGuard::default())?;
    assert!(runtime.cached_translation(&review,"zh-CN",&reader,&||true)?.is_none());
    let live=Arc::new(AtomicBool::new(true));let b=live.clone();let validity:Arc<dyn Fn()->bool+Send+Sync>=Arc::new(move||b.load(Ordering::Acquire));
    let declined=launch(&registry_path,&profile.id,&source,Some("fixture-model"))?;
    assert!(runtime.open(declined,false,validity.clone()).is_err());assert!(!root.path().join("spawned").exists());
    let id=runtime.open(review,true,validity.clone())?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let request=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    assert_eq!(request.key(),&expected_key);
    assert!(!request.outgoing_prompt().contains(&source.unit_id)&&!request.outgoing_prompt().contains(&profile.id)&&!request.outgoing_prompt().contains(&original.relative_path));
    let rejected=runtime.prepare_request(id,ReaderAction::Chat{question:"Declined question".into()})?;
    assert!(runtime.submit(rejected,false).is_err());
    let stale=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    let translated=runtime.submit(request,true)?;let result=finish(&mut runtime,translated)?;
    assert_eq!(result.disposition,ReaderDisposition::Completed);assert!(result.cache_reusable);assert_eq!(result.key,expected_key);
    let record=ReaderAssistantRecord::new(result.key,result.selected_text,vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:result.answer.context("Actual answer unavailable")?,created_at_ms:result.finished_at_ms}])?;
    library.save_reader_assistant(&record,None,&||true)?;
    assert!(runtime.submit(stale,true).is_err());
    let lookup=launch(&registry_path,&profile.id,&source,Some("fixture-model"))?;
    let cache=runtime.cached_translation(&lookup,"zh-CN",&reader,&||true)?.context("Saved reader cache missing")?;
    assert_eq!(cache.id,record.id);assert_eq!(cache.messages[0].text,"Translated selection.");
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\n");
    let first=runtime.prepare_request(id,ReaderAction::Chat{question:"Explain this passage".into()})?;
    let first=runtime.submit(first,true)?;let first=finish(&mut runtime,first)?;
    assert_eq!(first.disposition,ReaderDisposition::Completed);assert_eq!(first.answer.as_deref(),Some("Reader discussion turn 2."));
    let mut chat=ReaderAssistantRecord::new(first.key,first.selected_text,vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:first.user_text,created_at_ms:first.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:first.answer.unwrap(),created_at_ms:first.finished_at_ms}])?;
    library.save_reader_assistant(&chat,None,&||true)?;
    let slow=runtime.prepare_request(id,ReaderAction::Chat{question:"Slow proof".into()})?;let slow=runtime.submit(slow,true)?;
    let mut observed=String::new();wait(&mut runtime,id,|p|{for chunk in &p.text_chunks{observed.push_str(chunk);}observed.contains("Active reading proof")})?;
    runtime.stop(id,slow)?;let stopped=finish(&mut runtime,slow)?;assert_eq!(stopped.disposition,ReaderDisposition::Cancelled);assert!(stopped.answer.is_none()&&!stopped.cache_reusable);
    let follow=runtime.prepare_request(id,ReaderAction::Chat{question:"Continue discussing the passage".into()})?;
    let follow=runtime.submit(follow,true)?;assert!(runtime.stop(id,slow).is_err());let follow=finish(&mut runtime,follow)?;
    assert_eq!(follow.disposition,ReaderDisposition::Completed);assert_eq!(follow.key,chat.key);assert_eq!(follow.answer.as_deref(),Some("Reader discussion turn 4."));
    chat.revision+=1;chat.messages.extend([ReaderAssistantMessage{role:ReaderAssistantRole::User,text:follow.user_text,created_at_ms:follow.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:follow.answer.unwrap(),created_at_ms:follow.finished_at_ms}]);
    library.save_reader_assistant(&chat,Some(1),&||true)?;assert_eq!(reader.load_reader_assistant(&unit,&chat.id)?.messages.len(),4);
    assert_eq!(library.load(&unit)?.attachments[0],original);assert_eq!(fs::read_to_string(&file)?,SELECTION);
    let ready=runtime.prepare_request(id,ReaderAction::Chat{question:"Must not send stale selection".into()})?;
    live.store(false,Ordering::Release);assert!(runtime.submit(ready,true).is_err());
    runtime.close(id)?;let until=Instant::now()+Duration::from_secs(12);while !runtime.poll(id)?.worker_reaped{ensure!(Instant::now()<until,"Reader process did not reap");thread::sleep(Duration::from_millis(10));}assert!(runtime.reap_closed(id)?);
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\n");
    Ok(())
}
