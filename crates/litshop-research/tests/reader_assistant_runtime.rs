#![cfg(target_os = "linux")]
//! Actual ACP process, immutable original attachment, fresh cache-first lookup
//! and two physical requests in the same selected-document thread. No network,
//! external provider accounts, real document contents, or changed owner config.
use anyhow::{ensure, Context, Result};
use litshop_core::{Library, LibraryReader, reader_assistant::{ReaderAssistantAnchor, ReaderAssistantKind, ReaderAssistantMessage, ReaderAssistantRecord, ReaderAssistantRole, ReaderAssistantSource}};
use litshop_plugins::{agent_profiles::{AgentProfile, AgentRegistry, AgentRoleKind}, execution_result_guard::ResultGuard};
use litshop_research::reader_assistant_runtime::{ReaderAction, ReaderAssistantLaunch, ReaderAssistantRuntime, ReaderDisposition, ReaderPhase, ReaderPoll, ReaderRequestId, ReaderTerminal};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant}};
use uuid::Uuid;

const SELECTION: &str = "A selected reading passage.";
const PEER: &str = r#"#!/usr/bin/python3
import json,sys,pathlib,threading,time
with pathlib.Path(__file__).with_name('spawned').open('a') as f: f.write('spawn\n')
sid='reader-owned-fixture'; count=0; active=None; rehydrated=False
def send(o): print(json.dumps(o),flush=True)
def chunk(t): send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':t}}}})
def same_model_drift():
    base=pathlib.Path(__file__).parent
    deadline=time.monotonic()+10
    while not (base/'trigger-same-model-config-drift').exists() and time.monotonic()<deadline:time.sleep(.005)
    if not (base/'trigger-same-model-config-drift').exists():return
    opts=[{'id':'model','category':'model','name':'Model','type':'select','currentValue':'fixture-model','options':[{'value':'fixture-model','name':'Same fixture model'}]},
          {'id':'thinking','category':'thinking','name':'Thinking','type':'select','currentValue':'high','options':[{'value':'high','name':'High'}]}]
    send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'config_option_update','configOptions':opts}}})
    (base/'same-model-config-drift-flushed').write_text('actual configuration notification')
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
        data=json.loads(body)
        assert set(data) in ({'selection','reading_request'},{'selection','retained_dialogue','reading_request'})
        assert data['selection']=='A selected reading passage.'
        req=data['reading_request']; count+=1
        if 'retained_dialogue' in data:
            rehydrated=True
            assert count==1 and req=={'action':'discuss','question':'Continue saved dialogue'}
            assert data['retained_dialogue']==[{'role':'user','text':'Explain this passage'},{'role':'assistant','text':'Reader discussion turn 1.'},{'role':'user','text':'Continue discussing the passage'},{'role':'assistant','text':'Reader discussion turn 3.'}]
            chunk('Continued from exact saved history.'); result={'stopReason':'end_turn'}
        elif req.get('question')=='Continue newly opened dialogue':
            assert rehydrated and count==2 and 'retained_dialogue' not in data
            chunk('No repeated history.'); result={'stopReason':'end_turn'}
            threading.Thread(target=same_model_drift,daemon=True).start()
        elif req.get('question')=='Must not send after drift':
            (pathlib.Path(__file__).parent/'unexpected-post-drift-prompt').write_text('unexpected actual prompt')
            raise ValueError('configuration drift did not retire reader')
        elif req['action']=='summarize_selection':
            assert count==1 and req=={'action':'summarize_selection'} and 'retained_dialogue' not in data
            assert 'selection' in instruction and 'whole document' in instruction
            with pathlib.Path(__file__).with_name('summary-prompts').open('a') as f:f.write('summary\n')
            if pathlib.Path(__file__).with_name('slow-summary').exists():
                active=i;chunk('Partial summary only.');continue
            chunk('Summary of the selected passage.');result={'stopReason':'end_turn'}
        elif req['action']=='translate':
            assert count==1 and req=={'action':'translate','target_language':'zh-CN'}
            chunk('Translated selection.'); result={'stopReason':'end_turn'}
        elif req['question']=='Slow proof':
            assert count==2; active=i; chunk('Active reading proof '); continue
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
fn launch(registry:&Path, profile:&str, source:&ReaderAssistantSource, purpose:ReaderAssistantKind, model:Option<&str>)->Result<ReaderAssistantLaunch> {
    ReaderAssistantLaunch::prepare(registry,profile,source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:SELECTION.len() as u64},SELECTION.into(),purpose,model)
}
fn reap(runtime:&mut ReaderAssistantRuntime,id:Uuid)->Result<()>{
    let until=Instant::now()+Duration::from_secs(12);
    while !runtime.poll(id)?.worker_reaped{
        ensure!(Instant::now()<until,"Reader process did not reap");
        thread::sleep(Duration::from_millis(10));
    }
    assert!(runtime.reap_closed(id)?);Ok(())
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
    let mut profile=AgentProfile::new("private fixture translator".into(),executable)?;profile.timeout_seconds=10;
    profile.roles.set(AgentRoleKind::Assistant,false);
    let mut assistant=profile.fresh_copy("private fixture reading assistant".into())?;
    assistant.roles.set(AgentRoleKind::Translator,false);
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;registry.insert(assistant.clone())?;
    let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let translate=ReaderAssistantKind::Translation;let chat_kind=ReaderAssistantKind::Conversation;
    assert!(launch(&registry_path,&profile.id,&source,chat_kind,Some("fixture-model")).is_err());
    assert!(launch(&registry_path,&assistant.id,&source,translate,Some("fixture-model")).is_err());
    let review=launch(&registry_path,&profile.id,&source,translate,Some("fixture-model"))?;
    let expected_key=review.cache_key("zh-CN")?.context("Explicit model should allow cache lookup")?;
    // The legacy reader-eligible profile had no reader role fields.
    // Deserializing one doesn't change its revision or implicitly edit disk.
    let mut legacy_json=serde_json::to_value(&profile)?;
    legacy_json["roles"].as_object_mut().unwrap().remove("translator");
    legacy_json["roles"].as_object_mut().unwrap().remove("assistant");
    let legacy:AgentProfile=serde_json::from_value(legacy_json)?;
    assert_eq!(legacy.revision,profile.revision);
    assert!(legacy.allows_role(AgentRoleKind::Translator)&&legacy.allows_role(AgentRoleKind::Assistant));
    let unknown=launch(&registry_path,&profile.id,&source,translate,None)?;assert!(unknown.cache_key("zh-CN")?.is_none());
    let mut runtime=ReaderAssistantRuntime::new(ResultGuard::default())?;
    assert!(runtime.cached_translation(&review,"zh-CN",&reader,&||true)?.is_none());
    let live=Arc::new(AtomicBool::new(true));let b=live.clone();let validity:Arc<dyn Fn()->bool+Send+Sync>=Arc::new(move||b.load(Ordering::Acquire));
    let declined=launch(&registry_path,&profile.id,&source,translate,Some("fixture-model"))?;
    assert!(runtime.open(declined,false,validity.clone()).is_err());assert!(!root.path().join("spawned").exists());
    let id=runtime.open(review,true,validity.clone())?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let in_use=litshop_plugins::agent_settings_projection::PreparedRoleChange::prepare(&registry_path,&profile.id,profile.revision,AgentRoleKind::Translator,false)?;
    assert!(in_use.confirm(true).is_err()); // cannot silently change the reviewed active actor
    let request=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    assert_eq!(request.key(),&expected_key);
    assert!(!request.outgoing_prompt().contains(&source.unit_id)&&!request.outgoing_prompt().contains(&profile.id)&&!request.outgoing_prompt().contains(&original.relative_path));
    assert!(runtime.prepare_request(id,ReaderAction::Chat{question:"Wrong role".into()}).is_err());
    let rejected=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    assert!(runtime.submit(rejected,false).is_err());
    let stale=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    let translated=runtime.submit(request,true)?;let result=finish(&mut runtime,translated)?;
    assert_eq!(result.disposition,ReaderDisposition::Completed);assert!(result.cache_reusable);assert_eq!(result.key,expected_key);
    let record=ReaderAssistantRecord::new(result.key,result.selected_text,vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:result.answer.context("Actual answer unavailable")?,created_at_ms:result.finished_at_ms}])?;
    library.save_reader_assistant(&record,None,&||true)?;
    assert!(runtime.submit(stale,true).is_err());
    assert!(runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()}).is_err());
    // Translation completed without an explicit close call; worker teardown
    // is automatic and held lease is released only after actual reap.
    reap(&mut runtime,id)?;
    let lookup=launch(&registry_path,&profile.id,&source,translate,Some("fixture-model"))?;
    let cache=runtime.cached_translation(&lookup,"zh-CN",&reader,&||true)?.context("Saved reader cache missing")?;
    assert_eq!(cache.id,record.id);assert_eq!(cache.messages[0].text,"Translated selection.");
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\n");
    let launch_assistant=launch(&registry_path,&assistant.id,&source,chat_kind,Some("fixture-model"))?;
    assert!(launch_assistant.cache_key("zh-CN").is_err());
    let id=runtime.open(launch_assistant,true,validity.clone())?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    assert!(runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()}).is_err());
    let first=runtime.prepare_request(id,ReaderAction::Chat{question:"Explain this passage".into()})?;
    let first=runtime.submit(first,true)?;let first=finish(&mut runtime,first)?;
    assert_eq!(first.disposition,ReaderDisposition::Completed);assert_eq!(first.answer.as_deref(),Some("Reader discussion turn 1."));
    let mut chat=ReaderAssistantRecord::new(first.key,first.selected_text,vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:first.user_text,created_at_ms:first.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:first.answer.unwrap(),created_at_ms:first.finished_at_ms}])?;
    library.save_reader_assistant(&chat,None,&||true)?;
    let slow=runtime.prepare_request(id,ReaderAction::Chat{question:"Slow proof".into()})?;let slow=runtime.submit(slow,true)?;
    let mut observed=String::new();wait(&mut runtime,id,|p|{for chunk in &p.text_chunks{observed.push_str(chunk);}observed.contains("Active reading proof")})?;
    runtime.stop(id,slow)?;let stopped=finish(&mut runtime,slow)?;assert_eq!(stopped.disposition,ReaderDisposition::Cancelled);assert!(stopped.answer.is_none()&&!stopped.cache_reusable);
    let follow=runtime.prepare_request(id,ReaderAction::Chat{question:"Continue discussing the passage".into()})?;
    let follow=runtime.submit(follow,true)?;assert!(runtime.stop(id,slow).is_err());let follow=finish(&mut runtime,follow)?;
    assert_eq!(follow.disposition,ReaderDisposition::Completed);assert_eq!(follow.key,chat.key);assert_eq!(follow.answer.as_deref(),Some("Reader discussion turn 3."));
    chat.revision+=1;chat.messages.extend([ReaderAssistantMessage{role:ReaderAssistantRole::User,text:follow.user_text,created_at_ms:follow.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:follow.answer.unwrap(),created_at_ms:follow.finished_at_ms}]);
    library.save_reader_assistant(&chat,Some(1),&||true)?;assert_eq!(reader.load_reader_assistant(&unit,&chat.id)?.messages.len(),4);
    assert_eq!(library.load(&unit)?.attachments[0],original);assert_eq!(fs::read_to_string(&file)?,SELECTION);
    let ready=runtime.prepare_request(id,ReaderAction::Chat{question:"Must not send stale selection".into()})?;
    live.store(false,Ordering::Release);assert!(runtime.submit(ready,true).is_err());
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\nspawn\n");
    // Explicit fresh session with exact retained record and stable actual model.
    let guard=ResultGuard::default();let seed=reader.load_current_reader_conversation(&source,&chat.id,chat.revision)?;assert_eq!(seed,chat);
    assert!(reader.load_current_reader_conversation(&source,&chat.id,1).is_err());
    assert!(reader.load_current_reader_conversation(&source,&record.id,record.revision).is_err());
    assert!(launch(&registry_path,&assistant.id,&source,chat_kind,None)?.with_retained_conversation(&reader,&seed,&guard).is_err());
    assert!(launch(&registry_path,&assistant.id,&source,chat_kind,Some("other-model"))?.with_retained_conversation(&reader,&seed,&guard).is_err());
    let denied=launch(&registry_path,&assistant.id,&source,chat_kind,Some("fixture-model"))?.with_retained_conversation(&reader,&seed,&guard)?;
    live.store(true,Ordering::Release);assert!(runtime.open(denied,false,validity.clone()).is_err());
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\nspawn\n");
    let continuation=launch(&registry_path,&assistant.id,&source,chat_kind,Some("fixture-model"))?.with_retained_conversation(&reader,&seed,&guard)?;
    let resumed=runtime.open(continuation,true,validity.clone())?;assert_ne!(resumed,id);wait(&mut runtime,resumed,|p|p.phase==ReaderPhase::Ready)?;
    let denied=runtime.prepare_request(resumed,ReaderAction::Chat{question:"Continue saved dialogue".into()})?;
    assert!(denied.includes_retained_history());assert!(runtime.submit(denied,false).is_err());
    let reviewed=runtime.prepare_request(resumed,ReaderAction::Chat{question:"Continue saved dialogue".into()})?;
    assert_eq!(reviewed.key(),&chat.key);assert!(reviewed.includes_retained_history());
    let wire=reviewed.outgoing_prompt();assert!(wire.contains("Reader discussion turn 3.")&&!wire.contains(&unit)&&!wire.contains(&assistant.id)&&!wire.contains(&chat.id));
    // Only the disposable fixture source is changed and restored.
    let stored=library.root().join("units").join(&unit).join(&original.relative_path);
    let held=root.path().join("held-exact-fixture-original");fs::rename(&stored,&held)?;
    fs::write(&stored,"Synthetic changed bytes")?;let denied=runtime.submit(reviewed,true);
    fs::remove_file(&stored)?;fs::rename(&held,&stored)?;assert!(denied.is_err());
    let request=runtime.prepare_request(resumed,ReaderAction::Chat{question:"Continue saved dialogue".into()})?;
    let request=runtime.submit(request,true)?;let resumed_terminal=finish(&mut runtime,request)?;
    assert_eq!(resumed_terminal.disposition,ReaderDisposition::Completed);assert_eq!(resumed_terminal.key,chat.key);
    assert_eq!(resumed_terminal.answer.as_deref(),Some("Continued from exact saved history."));
    let revision=chat.revision;chat.append_messages(vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:resumed_terminal.user_text,created_at_ms:resumed_terminal.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:resumed_terminal.answer.unwrap(),created_at_ms:resumed_terminal.finished_at_ms}])?;
    library.save_reader_assistant(&chat,Some(revision),&||true)?;
    assert_eq!(&chat.messages[..seed.messages.len()],seed.messages.as_slice());assert_eq!(chat.messages.len(),6);
    assert!(reader.load_current_reader_conversation(&source,&chat.id,revision).is_err());
    let following=runtime.prepare_request(resumed,ReaderAction::Chat{question:"Continue newly opened dialogue".into()})?;
    assert!(!following.includes_retained_history()&&!following.outgoing_prompt().contains("retained_dialogue"));
    let request=runtime.submit(following,true)?;let followed=finish(&mut runtime,request)?;
    assert_eq!(followed.answer.as_deref(),Some("No repeated history."));
    assert_eq!(followed.key,chat.key);
    let revision=chat.revision;chat.append_messages(vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:followed.user_text,created_at_ms:followed.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:followed.answer.unwrap(),created_at_ms:followed.finished_at_ms}])?;
    library.save_reader_assistant(&chat,Some(revision),&||true)?;
    let before_drift=chat.clone();
    // Same reported model, but actual non-model config change after a
    // genuinely accepted later turn. Retire the actor; don't append or replay.
    fs::write(root.path().join("trigger-same-model-config-drift"),b"change only config")?;
    let deadline=Instant::now()+Duration::from_secs(5);
    while !root.path().join("same-model-config-drift-flushed").exists(){ensure!(Instant::now()<deadline,"Controlled peer did not flush config update");thread::sleep(Duration::from_millis(5));}
    wait(&mut runtime,resumed,|p|matches!(p.phase,ReaderPhase::Closing|ReaderPhase::Closed|ReaderPhase::Failed))?;
    assert!(runtime.prepare_request(resumed,ReaderAction::Chat{question:"Must not send after drift".into()}).is_err());
    assert!(!root.path().join("unexpected-post-drift-prompt").exists());
    reap(&mut runtime,resumed)?;
    assert_eq!(reader.load_reader_assistant(&unit,&chat.id)?,before_drift);
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\nspawn\nspawn\n");
    assert_eq!(library.load(&unit)?.attachments[0],original);
    Ok(())
}


#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME/TMPDIR and controlled local ACP peer"]
fn actual_reviewed_reader_history_queued_idle_config_drift_never_delivers()->Result<()>{
    use litshop_plugins::{acp::{AcpClient,AcpSessionSetup},acp_sessions::{SessionManager,SessionPhase,ReviewedReaderHistoryGuard}};
    const BODY:&str="EXACT_REVIEWED_HISTORY_IDLE_DRIFT_FIXTURE";
    let root=tempfile::tempdir_in(std::env::current_dir()?)?;
    let peer=root.path().join("drift-peer");
    let script=r#"#!/usr/bin/python3
import json,sys,pathlib,threading,time
base=pathlib.Path(__file__).parent
sid='reader-config-drift'
def send(v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def option(model):return {'id':'model','name':'Model','category':'model','type':'select','currentValue':model,'options':[{'value':'original-model','name':'Original'},{'value':'changed-model','name':'Changed'}]}
def drift():
 deadline=time.monotonic()+10
 while not (base/'admit-queued').exists() and time.monotonic()<deadline:time.sleep(.005)
 if not (base/'admit-queued').exists():return
 send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'config_option_update','configOptions':[option('changed-model')]}}})
 (base/'idle-update-flushed').write_text('actual model notification')
for line in sys.stdin:
 v=json.loads(line);m=v['method'];i=v.get('id')
 if m=='initialize':r={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
 elif m=='session/new':
  r={'sessionId':sid,'configOptions':[option('original-model')]};threading.Thread(target=drift,daemon=True).start()
 elif m=='session/prompt':
  (base/'history-crossed-wire').write_text('unexpected history send');r={'stopReason':'end_turn'}
 elif m=='session/close':r={}
 else:raise ValueError(m)
 if i is not None:send({'id':i,'result':r})
"#;
    fs::write(&peer,script)?;fs::set_permissions(&peer,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Synthetic idle config drift".into(),peer)?;profile.timeout_seconds=10;
    {let local=Uuid::new_v4().to_string();let mut direct=AcpClient::spawn_reviewed(&profile.review()?,true)?;direct.initialize()?;
        direct.set_session_setup(AcpSessionSetup::new(None,None)?.with_session_authority_guard(||true).for_reviewed_reader_history(&local)?)?;
        assert!(direct.load_session("old-remote",|_|{}).unwrap_err().to_string().contains("new session, not load"));
        assert!(direct.resume_session("old-remote").unwrap_err().to_string().contains("new session, not resume"));}
    let guard=ResultGuard::default();let once=Arc::new(AtomicBool::new(false));let exposed=once.clone();let base=root.path().to_owned();
    // Fixture-only synchronization: the first body projection occurs under
    // the actual admission lock after preflight. A real controlled peer then
    // flushes an actual idle model notification before releasing that lock.
    guard.replace_matcher(Arc::new(move|bytes|{
        if bytes==BODY.as_bytes()&&!exposed.swap(true,Ordering::AcqRel){
            if fs::write(base.join("admit-queued"),b"queued").is_err(){return true;}
            let until=Instant::now()+Duration::from_secs(5);
            while !base.join("idle-update-flushed").exists()&&Instant::now()<until{thread::sleep(Duration::from_millis(5));}
            if !base.join("idle-update-flushed").exists(){return true;}
            thread::sleep(Duration::from_millis(200));
        }false
    }));
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    let id=Uuid::new_v4().to_string();let setup=AcpSessionSetup::new(None,None)?.with_session_authority_guard(||true).for_reviewed_reader_history(&id)?;
    manager.open_new_with_setup(id.clone(),profile.review()?,vec![],setup,true,|_|None)?;
    let deadline=Instant::now()+Duration::from_secs(10);
    let ready=loop{let status=manager.status(&id).context("Reader actor disappeared")?;if status.phase==SessionPhase::Ready{break status;}
        ensure!(Instant::now()<deadline&&status.phase!=SessionPhase::Failed,"Fixture opening failed");thread::sleep(Duration::from_millis(5));};
    assert_eq!(ready.negotiated.as_ref().and_then(|c|c.reviewed_reader_model()),Some("original-model"));
    assert!(manager.send_visible(&id,"Must not bypass exact history".into(),"Not approved".into(),true).is_err());
    let release=ReviewedReaderHistoryGuard::new(ready.config_revision,"original-model".into(),Arc::new(||true))?;
    assert_eq!(manager.send_exact_reader_history_guarded(&id,&ready.session_epoch,BODY.into(),"Reviewed fixture question".into(),true,release)?,1);
    assert!(once.load(Ordering::Acquire));assert!(root.path().join("idle-update-flushed").exists());
    let deadline=Instant::now()+Duration::from_secs(10);
    let final_status=loop{let status=manager.status(&id).context("Reader actor disappeared")?;if status.phase==SessionPhase::Failed{break status;}
        ensure!(Instant::now()<deadline,"Queued changed-model history was not denied");thread::sleep(Duration::from_millis(5));};
    assert!(final_status.config_revision>ready.config_revision);
    assert_eq!(final_status.negotiated.as_ref().and_then(|c|c.reviewed_reader_model()),Some("changed-model"));
    assert!(!root.path().join("history-crossed-wire").exists());
    assert!(manager.last_turn(&id).is_none());
    // Inspect the exact physical epoch/turn archive, not only live memory.
    // Existing isolated fixture config may have no transcript store at all.
    if let Some(store)=litshop_plugins::turn_transcript::TurnTranscriptStore::device_existing()?{
        let missing=store.read(&ready.session_epoch,1).err().context("Unexpected durable rejected history transcript")?;
        assert!(missing.downcast_ref::<std::io::Error>().is_some_and(|e|e.kind()==std::io::ErrorKind::NotFound),"Expected exact transcript absence, not corruption: {missing:#}");
        assert!(!store.list_recent(128)?.iter().any(|row|row.local_id==id&&row.session_epoch==ready.session_epoch&&row.turn==1));
    }
    manager.close(&id)?;let deadline=Instant::now()+Duration::from_secs(10);
    while !manager.worker_reaped(&id,&ready.session_epoch){ensure!(Instant::now()<deadline,"Reader worker not reaped");thread::sleep(Duration::from_millis(5));}
    Ok(())
}

#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME/TMPDIR and controlled local ACP peer"]
fn actual_reader_budget_and_archive_capacity_deny_before_prompt_and_allow_shorter_question()->Result<()>{
    use litshop_plugins::agent_runtime_options::{ContextBudget,ContextBudgetExceeded};
    use litshop_research::reader_assistant_runtime::ReaderArchiveCapacityExceeded;
    let root=tempfile::tempdir()?;
    let mut library=Library::open(root.path().join("library"))?;
    let unit=library.create("Reader budget fixture")?;
    let file=root.path().join("fixture.md");fs::write(&file,SELECTION)?;library.add_attachment(&unit,&file)?;
    let original=library.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:original.id.clone(),attachment_version:original.version,delta_id:None,sha256:original.sha256.clone()};
    let reader=LibraryReader::open(library.root())?;
    let exe=root.path().join("budget-reader-peer");
    let script=r#"#!/usr/bin/python3
import json,sys,pathlib
base=pathlib.Path(__file__).parent; sid='reader-budget'; count=0
def send(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def update(v):send(dict(method='session/update',params=dict(sessionId=sid,update=v)))
for line in sys.stdin:
 v=json.loads(line);m=v['method'];i=v.get('id');p=v.get('params',{})
 if m=='initialize':r={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
 elif m=='session/new':r={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}}
 elif m=='session/prompt':
  req=json.loads(p['prompt'][0]['text'].split('\n',1)[1])['reading_request'];count+=1
  with (base/'actual-prompts').open('a') as f:f.write(req['question']+'\n')
  assert req['question'] in ('Initial question','Short')
  update(dict(sessionUpdate='agent_message_chunk',content=dict(type='text',text='Actual bounded answer.')))
  update(dict(sessionUpdate='usage_update',used=2000,size=4096))
  r={'stopReason':'end_turn'}
 elif m=='session/close':r={}
 else:raise ValueError(m)
 if i is not None:send(dict(id=i,result=r))
"#;
    fs::write(&exe,script)?;fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Private fixture budget reader".into(),exe)?;
    profile.timeout_seconds=10;profile.context_budget=ContextBudget::parse("4096")?;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;
    let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let mut runtime=ReaderAssistantRuntime::new(ResultGuard::default())?;
    let id=runtime.open(launch(&registry_path,&profile.id,&source,ReaderAssistantKind::Conversation,Some("fixture-model"))?,true,Arc::new(||true))?;
    let ready=wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    assert_eq!(ready.budget.context,None);assert_eq!(ready.budget.host_limit,Some(4096));
    let request=runtime.prepare_archived_request(id,ReaderAction::Chat{question:"Initial question".into()},&reader,None)?;
    let request=runtime.submit(request,true)?;let first=finish(&mut runtime,request)?;
    assert_eq!(first.disposition,ReaderDisposition::Completed);
    let budget=wait(&mut runtime,id,|p|p.budget.context==Some((2000,4096)))?.budget;
    assert_eq!(budget.host_limit,Some(4096));
    let record=ReaderAssistantRecord::new(first.key,first.selected_text,vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:first.user_text,created_at_ms:first.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:first.answer.context("Actual answer missing")?,created_at_ms:first.finished_at_ms}])?;
    library.save_reader_assistant(&record,None,&||true)?;
    let before=fs::read_to_string(root.path().join("actual-prompts"))?;assert_eq!(before,"Initial question\n");
    let err=runtime.prepare_archived_request(id,ReaderAction::Chat{question:"q".repeat(5000)},&reader,Some(&record)).err().context("Expected definite context denial")?;
    let denied=err.downcast_ref::<ContextBudgetExceeded>().context("Expected typed context denial")?;
    assert_eq!(denied.reported_used,Some(2000));assert_eq!(denied.effective_limit,4096);
    assert_eq!(reader.load_reader_assistant(&unit,&record.id)?,record);
    assert_eq!(fs::read_to_string(root.path().join("actual-prompts"))?,before);
    // Synthetic older history fixture deliberately occupies almost the
    // entire local archival transcript allowance. It is saved through the
    // actual sole writer, not a mocked provider or fake catalog.
    let mut near=record.clone();let target=7*256*1024-64;
    let mut remaining=target-near.messages.iter().map(|m|m.text.len()).sum::<usize>();
    let mut padding=Vec::new();
    while remaining>1{
        let size=(remaining-1).min(256*1024);
        padding.push(ReaderAssistantMessage{role:ReaderAssistantRole::User,text:"q".into(),created_at_ms:first.finished_at_ms});
        padding.push(ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"a".repeat(size),created_at_ms:first.finished_at_ms});
        remaining-=size+1;
    }
    near.append_messages(padding)?;library.save_reader_assistant(&near,Some(record.revision),&||true)?;
    let err=runtime.prepare_archived_request(id,ReaderAction::Chat{question:"q".repeat(128)},&reader,Some(&near)).err().context("Expected archive capacity denial")?;
    assert!(err.downcast_ref::<ReaderArchiveCapacityExceeded>().is_some());
    assert_eq!(reader.load_reader_assistant(&unit,&near.id)?,near);
    assert_eq!(fs::read_to_string(root.path().join("actual-prompts"))?,before);
    // Recheck exact current persisted revision even after a successful
    // review. A changed archive invalidates that review before provider IO.
    let stale=runtime.prepare_archived_request(id,ReaderAction::Chat{question:"Short".into()},&reader,Some(&near))?;
    let mut current=near.clone();current.append_messages(vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:"q".into(),created_at_ms:first.finished_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"a".into(),created_at_ms:first.finished_at_ms}])?;
    library.save_reader_assistant(&current,Some(near.revision),&||true)?;
    assert!(runtime.submit(stale,true).is_err());
    assert_eq!(fs::read_to_string(root.path().join("actual-prompts"))?,before);
    let shorter=runtime.prepare_archived_request(id,ReaderAction::Chat{question:"Short".into()},&reader,Some(&current))?;
    let request=runtime.submit(shorter,true)?;let terminal=finish(&mut runtime,request)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    let old=current.clone();current.append_messages(vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:terminal.user_text,created_at_ms:terminal.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:terminal.answer.context("Actual bounded reply missing")?,created_at_ms:terminal.finished_at_ms}])?;
    library.save_reader_assistant(&current,Some(old.revision),&||true)?;
    assert!(current.messages.starts_with(&old.messages));assert_eq!(reader.load_reader_assistant(&unit,&current.id)?,current);
    assert_eq!(fs::read_to_string(root.path().join("actual-prompts"))?,"Initial question\nShort\n");
    assert_eq!(library.load(&unit)?.attachments[0],original);assert_eq!(fs::read_to_string(&file)?,SELECTION);
    runtime.close(id)?;reap(&mut runtime,id)?;Ok(())
}

#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME/TMPDIR and controlled local ACP peer"]
fn actual_reader_selection_summary_one_shot_cache_and_cancel()->Result<()>{
    let root=tempfile::tempdir()?;
    let mut library=Library::open(root.path().join("library"))?;
    let unit=library.create("Selection summary fixture")?;
    let file=root.path().join("fixture.md");fs::write(&file,SELECTION)?;library.add_attachment(&unit,&file)?;
    let original=library.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:original.id.clone(),attachment_version:original.version,delta_id:None,sha256:original.sha256.clone()};
    let reader=LibraryReader::open(library.root())?;
    let exe=root.path().join("summary-reader-peer");fs::write(&exe,PEER)?;fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Private fixture selection summary".into(),exe)?;
    profile.timeout_seconds=10;profile.roles.set(AgentRoleKind::Translator,false);
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;
    let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let mut runtime=ReaderAssistantRuntime::new(ResultGuard::default())?;
    let make=||launch(&registry_path,&profile.id,&source,ReaderAssistantKind::Summary,Some("fixture-model"));
    let reviewed=make()?;let key=reviewed.summary_cache_key()?.context("Explicit summary model")?;
    assert_eq!(key.kind,ReaderAssistantKind::Summary);assert!(key.target_language.is_none());
    assert!(runtime.cached_summary(&reviewed,&reader,&||true)?.is_none());
    assert!(!root.path().join("spawned").exists());
    assert!(runtime.open(make()?,false,Arc::new(||true)).is_err());
    let id=runtime.open(reviewed,true,Arc::new(||true))?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    assert!(runtime.prepare_request(id,ReaderAction::Chat{question:"Do not mix roles".into()}).is_err());
    let review=runtime.prepare_archived_request(id,ReaderAction::Summarize,&reader,None)?;
    assert_eq!(review.key(),&key);assert!(review.outgoing_prompt().contains("whole document"));
    assert!(!review.outgoing_prompt().contains(&source.unit_id)&&!review.outgoing_prompt().contains(&original.relative_path));
    let declined=runtime.prepare_archived_request(id,ReaderAction::Summarize,&reader,None)?;
    assert!(runtime.submit(declined,false).is_err());
    let request=runtime.submit(review,true)?;let result=finish(&mut runtime,request)?;
    assert_eq!(result.disposition,ReaderDisposition::Completed);assert!(result.cache_reusable);
    assert_eq!(result.answer.as_deref(),Some("Summary of the selected passage."));
    let record=ReaderAssistantRecord::new(result.key,result.selected_text,vec![ReaderAssistantMessage{
        role:ReaderAssistantRole::Assistant,text:result.answer.context("Missing actual summary")?,created_at_ms:result.finished_at_ms}])?;
    library.save_reader_assistant(&record,None,&||true)?;assert!(runtime.prepare_request(id,ReaderAction::Summarize).is_err());reap(&mut runtime,id)?;
    assert_eq!(runtime.cached_summary(&make()?,&reader,&||true)?,Some(record.clone()));
    assert!(reader.cached_reader_translation(&key)?.is_none());
    let unknown=launch(&registry_path,&profile.id,&source,ReaderAssistantKind::Summary,None)?;
    assert!(runtime.cached_summary(&unknown,&reader,&||true)?.is_none());
    let other=launch(&registry_path,&profile.id,&source,ReaderAssistantKind::Summary,Some("another-model"))?;
    assert!(runtime.cached_summary(&other,&reader,&||true)?.is_none());
    assert_eq!(fs::read_to_string(root.path().join("spawned"))?,"spawn\n");
    assert_eq!(reader.list_reader_assistant(&source)?.len(),1);
    // A second actual, explicitly approved fresh selection summary is
    // interrupted by the owner; partial provider text is never a candidate.
    fs::write(root.path().join("slow-summary"),b"fixture")?;
    let id=runtime.open(make()?,true,Arc::new(||true))?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let review=runtime.prepare_archived_request(id,ReaderAction::Summarize,&reader,None)?;
    let request=runtime.submit(review,true)?;
    wait(&mut runtime,id,|p|p.text_chunks.iter().any(|t|t.contains("Partial summary")))?;
    runtime.stop(id,request)?;let cancelled=finish(&mut runtime,request)?;
    assert_eq!(cancelled.disposition,ReaderDisposition::Cancelled);assert!(cancelled.answer.is_none()&&!cancelled.cache_reusable);
    reap(&mut runtime,id)?;
    let sent=fs::read_to_string(root.path().join("summary-prompts"))?;assert_eq!(sent,"summary\nsummary\n");
    let live=Arc::new(AtomicBool::new(true));let guard=live.clone();
    let id=runtime.open(make()?,true,Arc::new(move||guard.load(Ordering::Acquire)))?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let stale=runtime.prepare_archived_request(id,ReaderAction::Summarize,&reader,None)?;
    live.store(false,Ordering::Release);assert!(runtime.submit(stale,true).is_err());
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert_eq!(fs::read_to_string(root.path().join("summary-prompts"))?,sent);
    assert_eq!(reader.list_reader_assistant(&source)?.len(),1);assert_eq!(reader.load_reader_assistant(&unit,&record.id)?,record);
    assert_eq!(library.load(&unit)?.attachments[0],original);assert_eq!(fs::read_to_string(&file)?,SELECTION);Ok(())
}
