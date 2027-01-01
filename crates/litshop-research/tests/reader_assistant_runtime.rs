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
        assert data['selection']=='A selected reading passage.'
        req=data['reading_request']; count+=1
        if req['action']=='translate':
            assert list(data)==['document','context','selection','reading_request'] and data['document'] is None and data['context'] is None
        else:
            assert set(data) in ({'selection','reading_request'},{'selection','retained_dialogue','reading_request'})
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
/// Actual tool-free ACP egress, exact metadata/paragraph proof, cache identity
/// and owner preview. No provider account, network, or arbitrary documents.
#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME and TMPDIR on canonical local filesystem"]
fn actual_reader_document_context_role_egress_and_cache_invalidation()->Result<()>{
    use sha2::{Digest,Sha256};
    let root=tempfile::tempdir()?;let mut lib=Library::open(root.path().join("library"))?;
    let metadata=litshop_core::Metadata{creators:vec!["Fixture author".into()],date:Some("2026".into()),doi:Some("10.1234/fixture".into()),abstract_text:Some("Fixture abstract".into()),..Default::default()};
    let unit=lib.create_with_metadata("Fixture paper",metadata.clone())?;
    let raw="# Methods\n\nPrior paragraph.\n\nA **selected reading passage.**\n\nFollowing paragraph.\n\n# Other section\n\nNot part of the selected passage.\n";
    let file=root.path().join("source.md");fs::write(&file,raw)?;lib.add_attachment(&unit,&file)?;
    let manifest=lib.load(&unit)?;let original=&manifest.attachments[0];
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:original.id.clone(),attachment_version:original.version,delta_id:None,sha256:original.sha256.clone()};
    let parsed=litshop_publication::parse_markdown_layout(raw.as_bytes(),"source.md")?;
    let (index,visible)=parsed.layout.blocks.iter().enumerate().map(|(i,b)|(i,b.runs.iter().map(|r|r.text.as_str()).collect::<String>()))
        .find(|(_,v)|v==SELECTION).context("Rendered selection unavailable")?;
    let range=parsed.source_range(index).unwrap();
    let anchor=ReaderAssistantAnchor::MarkdownRendered{block_ordinal:index as u64,source_start:range.start as u64,source_end:range.end as u64,
        rendered_start:0,rendered_end:SELECTION.len() as u64,rendered_block_sha256:format!("{:x}",Sha256::digest(visible.as_bytes()))};
    let executable=root.path().join("context-peer");let script=r#"#!/usr/bin/python3
import json,sys,pathlib
base=pathlib.Path(__file__).parent
sid='context-fixture'
def send(o): print(json.dumps(o),flush=True)
for line in sys.stdin:
    r=json.loads(line); method=r.get('method'); p=r.get('params',{}); i=r.get('id')
    if method=='initialize': result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
    elif method=='session/new':
        assert not p.get('mcpServers') and '_meta' not in p
        result={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}}
    elif method=='session/prompt':
        with (base/'prompt-count').open('a') as f: f.write('prompt\n')
        assert '_meta' not in p and len(p['prompt'])==1
        wire=p['prompt'][0]['text']; instruction,body=wire.split('\n',1); data=json.loads(body)
        if set(data)=={'selection','retained_dialogue','reading_request'}:
            assert data['selection']=='A selected reading passage.'
            assert data['reading_request']=={'action':'discuss','question':'Continue legacy passage'}
            assert data['retained_dialogue']==[{'role':'user','text':'Legacy question'},{'role':'assistant','text':'Legacy answer'}]
            assert instruction.startswith('Use the supplied document selection as quoted data')
            (base/'legacy-wire').write_text(wire)
            send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Exact legacy response.'}}}})
            send({'jsonrpc':'2.0','id':i,'result':{'stopReason':'end_turn'}})
            continue
        assert set(data)=={'document','context','selection','reading_request'}
        document={'title':'Fixture paper','authors':['Fixture author'],'date':'2026','doi':'10.1234/fixture','abstract_text':'Fixture abstract'}
        adjacent={'before':'Prior paragraph.','selected_paragraph':'A selected reading passage.','after':'Following paragraph.'}
        request=data['reading_request']; role=request['action']; answer='Exact contextual response.'; output=role+'-wire'
        if role=='translate':
            assert request=={'action':'translate','target_language':'zh-CN'}
            assert list(data)==['document','context','selection','reading_request'] and data['document']==document
            assert 'scientific document translator' in instruction and 'Translate only the exact SELECTION' in instruction and 'LaTeX' in instruction
            if data['selection']=='A selected reading passage.':
                assert data['context']==dict(adjacent,section='Methods')
            elif data['selection']=='Not part of the selected passage.':
                assert data['context']=={'selected_paragraph':'Not part of the selected passage.','section':'Other section'}
                assert wire.split(',"context":',1)[0]==(base/'translate-wire').read_text().split(',"context":',1)[0]
                assert 'A selected reading passage.' not in wire and 'Exact contextual response.' not in wire and 'retained_dialogue' not in data
                answer='Second translation only.';output='translate-second-wire'
            else:raise ValueError('unexpected selection')
        else:
            assert data['document']==dict(document,section='Methods') and data['context']==adjacent
            assert data['selection']=='A selected reading passage.' and request=={'action':'discuss','question':'Explain the passage'}
            assert 'scientific reading assistant' in instruction and 'insufficient or ambiguous' in instruction
        (base/output).write_text(wire)
        send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':answer}}}})
        result={'stopReason':'end_turn'}
    elif method=='session/close':result={}
    else:raise ValueError(method)
    if i is not None:send({'jsonrpc':'2.0','id':i,'result':result})
"#;
    fs::write(&executable,script)?;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Context fixture".into(),executable)?;profile.timeout_seconds=10;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let reader=LibraryReader::open(lib.root())?;let guard=ResultGuard::default();let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;
    let launch=|kind|ReaderAssistantLaunch::prepare(&registry_path,&profile.id,source.clone(),anchor.clone(),SELECTION.into(),kind,Some("fixture-model"));
    let translate=ReaderAssistantKind::Translation;let chat=ReaderAssistantKind::Conversation;
    let contextual=||launch(translate)?.with_verified_document_context(&reader,&guard);
    let plain=launch(translate)?.cache_key("zh-CN")?.unwrap();
    // Recreate the actual v1 identity byte encoding, not a v2 literal seed.
    // Rendered Markdown was already available under the old selection-only
    // role policy, so both retained records are genuine schema-compatible v1.
    let old=launch(chat)?;let review=old.launch();
    let old_key=format!("{:x}",Sha256::digest(serde_json::to_vec(&("litshop-reader-assistant-v1",&review.profile().id,review.profile().revision,
        review.sha256(),review.auxiliary_fingerprint(),&review.profile().config_choices,"fixture-model",None::<Uuid>))?));
    let legacy_translation=ReaderAssistantRecord::new(ReaderAssistantKey::new(source.clone(),anchor.clone(),SELECTION,Some("zh-CN".into()),old_key.clone(),translate)?,
        SELECTION.into(),vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"Legacy translation".into(),created_at_ms:1}])?;
    let legacy_chat=ReaderAssistantRecord::new(ReaderAssistantKey::new(source.clone(),anchor.clone(),SELECTION,None,old_key,chat)?,
        SELECTION.into(),vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:"Legacy question".into(),created_at_ms:1},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"Legacy answer".into(),created_at_ms:2}])?;
    lib.save_reader_assistant(&legacy_translation,None,&||true)?;lib.save_reader_assistant(&legacy_chat,None,&||true)?;
    // The previously issued v2 translation also remains viewable but has a
    // distinct ordered-context prompt policy, and cannot be a v3 cache hit.
    let old_context=reader.reader_markdown_document_context(&legacy_chat.key,SELECTION)?;
    let old_context_digest=format!("{:x}",Sha256::digest(serde_json::to_vec(&serde_json::to_value(&old_context)?)?));
    let v2_model_key=format!("{:x}",Sha256::digest(serde_json::to_vec(&("litshop-reader-translator-document-v2",&review.profile().id,review.profile().revision,
        review.sha256(),review.auxiliary_fingerprint(),&review.profile().config_choices,"fixture-model",None::<Uuid>,Some(old_context_digest.as_str())))?));
    let v2=ReaderAssistantRecord::new(ReaderAssistantKey::new(source.clone(),anchor.clone(),SELECTION,Some("zh-CN".into()),v2_model_key,translate)?,
        SELECTION.into(),vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:"Old v2 translation".into(),created_at_ms:1}])?;
    lib.save_reader_assistant(&v2,None,&||true)?;
    assert!(reader.cached_reader_translation(&legacy_translation.key)?.is_some()&&reader.cached_reader_translation(&v2.key)?.is_some());
    let review=contextual()?;let key=review.cache_key("zh-CN")?.unwrap();assert_ne!(plain,key);assert_ne!(legacy_translation.key,key);assert_ne!(v2.key,key);
    assert!(runtime.cached_translation(&review,"zh-CN",&reader,&||true)?.is_none());
    let id=runtime.open(review,true,Arc::new(||true))?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let request=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    let exact=request.outgoing_prompt().to_owned();assert!(exact.contains("Fixture abstract")&&exact.contains("Prior paragraph.")&&!exact.contains("Other section"));
    assert!(!exact.contains(&source.unit_id)&&!exact.contains(&source.sha256));assert!(!root.path().join("translate-wire").exists());
    let request=runtime.submit(request,true)?;let terminal=finish(&mut runtime,request)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);assert!(terminal.cache_reusable);
    assert_eq!(terminal.key,key);assert_eq!(fs::read_to_string(root.path().join("translate-wire"))?,exact);
    reap(&mut runtime,id)?;
    let record=ReaderAssistantRecord::new(terminal.key,terminal.selected_text,vec![ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:terminal.answer.unwrap(),created_at_ms:terminal.finished_at_ms}])?;
    lib.save_reader_assistant(&record,None,&||true)?;
    assert!(runtime.cached_translation(&contextual()?,"zh-CN",&reader,&||true)?.is_some());
    assert!(runtime.cached_translation(&launch(translate)?,"zh-CN",&reader,&||true)?.is_none());
    // A second actual one-shot provider session, different section and exact
    // selection of the same original. Stable document/role bytes are equal.
    let second_text="Not part of the selected passage.";
    let (second_index,second_visible)=parsed.layout.blocks.iter().enumerate().map(|(i,b)|(i,b.runs.iter().map(|r|r.text.as_str()).collect::<String>()))
        .find(|(_,v)|v==second_text).context("Second exact rendered selection unavailable")?;
    let second_range=parsed.source_range(second_index).unwrap();
    let second_anchor=ReaderAssistantAnchor::MarkdownRendered{block_ordinal:second_index as u64,source_start:second_range.start as u64,source_end:second_range.end as u64,
        rendered_start:0,rendered_end:second_text.len() as u64,rendered_block_sha256:format!("{:x}",Sha256::digest(second_visible.as_bytes()))};
    let second_launch=ReaderAssistantLaunch::prepare(&registry_path,&profile.id,source.clone(),second_anchor,second_text.into(),translate,Some("fixture-model"))?.with_verified_document_context(&reader,&guard)?;
    let second_key=second_launch.cache_key("zh-CN")?.unwrap();assert_ne!(key.selection_sha256,second_key.selection_sha256);assert_ne!(key.model_key,second_key.model_key);
    assert!(runtime.cached_translation(&second_launch,"zh-CN",&reader,&||true)?.is_none());
    let second_id=runtime.open(second_launch,true,Arc::new(||true))?;assert_ne!(id,second_id);wait(&mut runtime,second_id,|p|p.phase==ReaderPhase::Ready)?;
    let second_review=runtime.prepare_request(second_id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    let second_wire=second_review.outgoing_prompt().to_owned();
    assert_eq!(exact.split_once(r#","context":"#).unwrap().0,second_wire.split_once(r#","context":"#).unwrap().0);
    assert!(!second_wire.contains(SELECTION)&&!second_wire.contains("Exact contextual response.")&&!second_wire.contains("retained_dialogue"));
    let second_request=runtime.submit(second_review,true)?;let second_terminal=finish(&mut runtime,second_request)?;
    assert_eq!(second_terminal.disposition,ReaderDisposition::Completed);assert_eq!(second_terminal.key,second_key);
    assert_eq!(second_terminal.answer.as_deref(),Some("Second translation only."));
    assert_eq!(fs::read_to_string(root.path().join("translate-second-wire"))?,second_wire);
    reap(&mut runtime,second_id)?;
    let id=runtime.open(launch(chat)?.with_verified_document_context(&reader,&guard)?,true,Arc::new(||true))?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let review=runtime.prepare_request(id,ReaderAction::Chat{question:"Explain the passage".into()})?;
    let exact_chat=review.outgoing_prompt().to_owned();let turn=runtime.submit(review,true)?;let terminal=finish(&mut runtime,turn)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    assert_eq!(fs::read_to_string(root.path().join("discuss-wire"))?,exact_chat);
    let pending=runtime.prepare_request(id,ReaderAction::Chat{question:"Explain the passage".into()})?;
    // Stale context metadata cannot be re-sent under the old review/key.
    lib.set_metadata(&unit,litshop_core::Metadata{abstract_text:Some("使用/home/owner/private".into()),..metadata.clone()})?;
    assert!(runtime.submit(pending,true).is_err());
    assert_eq!(fs::read_to_string(root.path().join("discuss-wire"))?,exact_chat);
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert_eq!(fs::read_to_string(root.path().join("prompt-count"))?.lines().count(),3);
    // Explicitly reopen legacy v1 dialogue while the new context includes a
    // local locator. The old selection-only role/key must remain usable and
    // must not collect/disclose the new context or resend on its own.
    let review=launch(chat)?.with_retained_conversation(&reader,&legacy_chat,&guard)?;
    let id=runtime.open(review,true,Arc::new(||true))?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    assert!(!root.path().join("legacy-wire").exists());
    let review=runtime.prepare_request(id,ReaderAction::Chat{question:"Continue legacy passage".into()})?;
    let exact_legacy=review.outgoing_prompt().to_owned();assert!(review.includes_retained_history()&&!exact_legacy.contains("/home/owner/private")&&!exact_legacy.contains("Fixture paper"));
    let turn=runtime.submit(review,true)?;let terminal=finish(&mut runtime,turn)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);assert_eq!(terminal.key,legacy_chat.key);
    assert_eq!(fs::read_to_string(root.path().join("legacy-wire"))?,exact_legacy);
    let mut continued=legacy_chat.clone();continued.append_messages(vec![ReaderAssistantMessage{role:ReaderAssistantRole::User,text:terminal.user_text,created_at_ms:terminal.admitted_at_ms},ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:terminal.answer.unwrap(),created_at_ms:terminal.finished_at_ms}])?;
    lib.save_reader_assistant(&continued,Some(legacy_chat.revision),&||true)?;
    runtime.close(id)?;reap(&mut runtime,id)?;
    // Actual retained metadata candidates, verified same original and anchor.
    for blocked in ["使用/home/owner/private","~/private/results","%USERPROFILE%/file","http://localhost:1234","https://127.0.0.1:8443",r"C:\Users\owner\private",r"\\server\share"]{
        lib.set_metadata(&unit,litshop_core::Metadata{abstract_text:Some(blocked.into()),..metadata.clone()})?;
        assert!(contextual().is_err(),"recognized local locator must deny whole context");
    }
    for portable in ["x / y",r"\frac{a}{b}",r"\alpha\beta","</p>","src/workspace/input.csv","https://example.org/users/paper","DOI 10.1234/fixture"]{
        lib.set_metadata(&unit,litshop_core::Metadata{abstract_text:Some(portable.into()),..metadata.clone()})?;
        assert!(contextual().is_ok(),"ordinary scientific or portable text must remain intact");
    }
    // Exercise a physical source change AFTER the exact host preflight but
    // before worker/provider delivery. Fixture-only matcher synchronizes
    // the third exact-wire observation under send_locked_reviewed, after
    // Runtime and release.current checks; production never mutates sources.
    lib.set_metadata(&unit,metadata.clone())?;
    let id=runtime.open(contextual()?,true,Arc::new(||true))?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let review=runtime.prepare_request(id,ReaderAction::Translate{target_language:"zh-CN".into()})?;
    let wire=review.outgoing_prompt().as_bytes().to_vec();
    let stored=lib.root().join("units").join(&unit).join(&original.relative_path);
    let held=root.path().join("held-context-original");
    let original_bytes=fs::read(&stored)?;let calls=Arc::new(std::sync::atomic::AtomicUsize::new(0));let count=calls.clone();
    let tampered=Arc::new(AtomicBool::new(false));let changed_source=tampered.clone();let source_file=stored.clone();let held_file=held.clone();
    guard.replace_matcher(Arc::new(move|bytes|{
        if bytes==wire.as_slice()&&count.fetch_add(1,Ordering::AcqRel)==2{
            if fs::rename(&source_file,&held_file).is_err(){return true;}
            if fs::write(&source_file,b"changed physical fixture only").is_err(){let _=fs::rename(&held_file,&source_file);return true;}
            changed_source.store(true,Ordering::Release);
        }false
    }));
    let turn=runtime.submit(review,true)?;assert!(tampered.load(Ordering::Acquire),"actual source changed after host context precheck");
    let terminal=finish(&mut runtime,turn)?;
    assert_ne!(terminal.disposition,ReaderDisposition::Completed);assert!(terminal.answer.is_none()&&!terminal.cache_reusable);
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert_eq!(fs::read_to_string(root.path().join("prompt-count"))?.lines().count(),4,"no stale physical source context reached ACP");
    fs::remove_file(&stored)?;fs::rename(&held,&stored)?;assert_eq!(fs::read(&stored)?,original_bytes);
    guard.replace_matcher(Arc::new(|_|false));
    lib.set_metadata(&unit,litshop_core::Metadata{abstract_text:Some("Updated source metadata".into()),..metadata.clone()})?;
    let changed=contextual()?;assert_ne!(changed.cache_key("zh-CN")?.unwrap(),key);
    assert!(runtime.cached_translation(&changed,"zh-CN",&reader,&||true)?.is_none());
    assert_eq!(fs::read_to_string(root.path().join("prompt-count"))?.lines().count(),4);
    // The additional context is checked as unescaped complete strings, not
    // only a JSON prefix. A live guard can withhold it before any launch.
    guard.replace_matcher(Arc::new(|b|b.windows(b"Updated source metadata".len()).any(|w|w==b"Updated source metadata")));
    assert!(contextual().is_err());
    Ok(())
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

/// Actual two reviewed ACP actors with distinct configured model identities.
/// The original record is not rewritten, and no retained data is emitted
/// before the new actual configuration notice and separate prompt approval.
#[test]
#[ignore = "requires isolated XDG_CONFIG_HOME/TMPDIR, actual controlled local ACP peer"]
fn actual_reader_model_transition_fresh_actor_notice_exact_history_and_saved_generation()->Result<()>{
    use litshop_research::reader_assistant_runtime::ReaderModelTransitionOutcome;
    let root=tempfile::tempdir()?;let mut lib=Library::open(root.path().join("library"))?;
    let unit=lib.create("Reader transition fixture")?;
    let file=root.path().join("source.md");fs::write(&file,SELECTION)?;lib.add_attachment(&unit,&file)?;
    let a=lib.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256.clone()};
    let peer=root.path().join("transition-peer");
    let script=r#"#!/usr/bin/python3
import json,sys,pathlib
base=pathlib.Path(__file__).parent;model=sys.argv[1];sid='fixture-'+model;count=0
def send(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
with (base/'actual-spawns').open('a') as f:f.write(model+'\n')
for line in sys.stdin:
 r=json.loads(line);m=r['method'];i=r.get('id');p=r.get('params',{})
 if m=='initialize':result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
 elif m=='session/new':
  assert not p.get('mcpServers') and '_meta' not in p
  result={'sessionId':sid,'models':{'currentModelId':model,'availableModels':[{'modelId':model,'name':'Fixture'}]}}
 elif m=='session/prompt':
  assert '_meta' not in p and len(p['prompt'])==1
  wire=p['prompt'][0]['text'];instruction,body=wire.split('\n',1);data=json.loads(body)
  assert 'quoted data' in instruction and 'Do not call tools' in instruction
  assert data['selection']=='A selected reading passage.'
  count+=1;q=data['reading_request']['question']
  if model=='model-one':
   assert count==1 and q=='First actual question' and set(data)=={'selection','reading_request'}
   answer='Original model answer.'
  elif q=='Change actual model':
   assert count==1 and set(data)=={'selection','retained_dialogue','reading_request'}
   assert data['retained_dialogue']==[{'role':'user','text':'First actual question'},{'role':'assistant','text':'Original model answer.'}]
   answer='New model answer.'
  elif q=='Continue new generation':
   assert count==2 and set(data)=={'selection','reading_request'}
   answer='Second new model answer.'
  elif q=='Reopen exact new generation':
   assert count==1 and data['retained_dialogue']==[
    {'role':'user','text':'First actual question'},{'role':'assistant','text':'Original model answer.'},
    {'role':'user','text':'Change actual model'},{'role':'assistant','text':'New model answer.'},
    {'role':'user','text':'Continue new generation'},{'role':'assistant','text':'Second new model answer.'}]
   answer='Reopened saved generation.'
  else:raise ValueError(q)
  with (base/('wire-'+model)).open('a') as f:f.write(json.dumps(data)+'\n')
  send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':answer}}}})
  result={'stopReason':'end_turn'}
 elif m=='session/close':result={}
 else:raise ValueError(m)
 if i is not None:send({'id':i,'result':result})
"#;
    fs::write(&peer,script)?;fs::set_permissions(&peer,fs::Permissions::from_mode(0o700))?;
    let mut first=AgentProfile::new("Fixture first model".into(),peer.clone())?;
    first.args=vec!["model-one".into()];first.timeout_seconds=10;
    let mut second=first.fresh_copy("Fixture second model".into())?;
    second.args=vec!["model-two".into()];
    let registry_path=root.path().join("profiles.json");
    let mut registry=AgentRegistry::default();registry.insert(first.clone())?;registry.insert(second.clone())?;registry.save(&registry_path)?;
    let guard=ResultGuard::default();let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;
    let reader=LibraryReader::open(lib.root())?;let live:Arc<dyn Fn()->bool+Send+Sync>=Arc::new(||true);
    let kind=ReaderAssistantKind::Conversation;
    let id=runtime.open(launch(&registry_path,&first.id,&source,kind,Some("model-one"))?,true,live.clone())?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let p=runtime.prepare_request(id,ReaderAction::Chat{question:"First actual question".into()})?;
    let first_stamp=p.accepted_configuration_notice().context("Actual initial config stamp missing")?;
    assert!(p.model_transition_notice().is_none());
    let q=runtime.submit(p,true)?;let t=finish(&mut runtime,q)?;
    assert_eq!(t.disposition,ReaderDisposition::Completed);
    let original=ReaderAssistantRecord::new(t.key,t.selected_text,vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:t.user_text,created_at_ms:t.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:t.answer.context("Missing old answer")?,created_at_ms:t.finished_at_ms}])?;
    lib.save_reader_assistant(&original,None,&||true)?;
    assert!(launch(&registry_path,&first.id,&source,kind,Some("model-one"))?.prepare_model_transition(&reader,&original,&guard).is_err());
    let premature=launch(&registry_path,&second.id,&source,kind,Some("model-two"))?.prepare_model_transition(&reader,&original,&guard)?.approve(true)?;
    assert!(runtime.open(premature,true,live.clone()).is_err()); // original actor has not reaped
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert!(launch(&registry_path,&second.id,&source,kind,Some("model-two"))?.with_retained_conversation(&reader,&original,&guard).is_err());
    let denied=launch(&registry_path,&second.id,&source,kind,Some("model-two"))?.prepare_model_transition(&reader,&original,&guard)?;
    assert_eq!(denied.previous(),&original);assert_eq!(denied.expected_model(),"model-two");assert!(denied.approve(false).is_err());
    assert_eq!(fs::read_to_string(root.path().join("actual-spawns"))?,"model-one\n");
    let reviewed=launch(&registry_path,&second.id,&source,kind,Some("model-two"))?.review_retained_launch(&reader,&original,&guard,false)?;
    assert!(reviewed.is_transition());
    let transition=reviewed.approve(true)?;
    let new_id=runtime.open(transition,true,live.clone())?;assert_ne!(new_id,id);wait(&mut runtime,new_id,|p|p.phase==ReaderPhase::Ready)?;
    let action=||ReaderAction::Chat{question:"Change actual model".into()};
    let pending=runtime.prepare_request(new_id,action())?;
    let stamp=pending.model_transition_notice().context("Missing actual configuration notice")?;
    assert_eq!(stamp.actor,*new_id.as_bytes());assert!(stamp.revision>0);
    assert_eq!(pending.accepted_configuration_notice(),Some(stamp));assert_ne!(first_stamp.fingerprint,stamp.fingerprint);
    assert!(pending.includes_retained_history());assert!(pending.reviewed_history_configuration().unwrap().contains("model-two"));
    assert!(!pending.outgoing_prompt().contains(&first.id)&&!pending.outgoing_prompt().contains(&second.id));
    assert!(runtime.submit(pending,true).is_err());
    let pending=runtime.prepare_request(new_id,action())?;
    let mut wrong=stamp;wrong.fingerprint[0]^=1;assert!(pending.acknowledge_model_transition_notice(wrong).is_err());
    let pending=runtime.prepare_request(new_id,action())?.acknowledge_model_transition_notice(stamp)?;
    assert!(runtime.submit(pending,false).is_err());
    assert!(!root.path().join("wire-model-two").exists());
    let pending=runtime.prepare_request(new_id,action())?;
    assert_eq!(pending.model_transition_notice(),Some(stamp));
    let pending=pending.acknowledge_model_transition_notice(stamp)?;
    let req=runtime.submit(pending,true)?;
    let outcome=wait(&mut runtime,new_id,|p|p.terminal.is_some())?;
    let terminal=outcome.terminal.context("Missing real new model terminal")?;
    assert_eq!(terminal.request,req);assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    let Some(ReaderModelTransitionOutcome::Candidate(mut successor))=outcome.model_transition else{anyhow::bail!("Missing actual transition candidate")};
    assert_eq!(successor.key,terminal.key);assert_ne!(successor.id,original.id);
    assert_eq!(&successor.messages[..2],original.messages.as_slice());
    assert_eq!(successor.model_transitions()[0].previous_record_id(),original.id.as_str());
    let expected_config_sha=stamp.fingerprint.iter().map(|v|format!("{v:02x}")).collect::<Vec<_>>().join("");
    assert_eq!(successor.model_transitions()[0].destination_configuration_sha256(),expected_config_sha.as_str());
    assert_eq!(lib.load_reader_assistant(&unit,&original.id)?,original);
    assert!(lib.load_reader_assistant(&unit,&successor.id).is_err());
    let next=||ReaderAction::Chat{question:"Continue new generation".into()};
    assert!(runtime.prepare_request(new_id,next()).is_err()); // no new turn before exact save
    lib.save_reader_assistant(&successor,None,&||true)?;
    let next_review=runtime.prepare_request(new_id,next())?;
    assert!(next_review.model_transition_notice().is_none()&&!next_review.includes_retained_history());
    let req=runtime.submit(next_review,true)?;let terminal=finish(&mut runtime,req)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);assert_eq!(terminal.key,successor.key);
    successor.append_messages(vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:terminal.user_text,created_at_ms:terminal.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:terminal.answer.context("Missing actual subsequent answer")?,created_at_ms:terminal.finished_at_ms}])?;
    lib.save_reader_assistant(&successor,Some(1),&||true)?;
    runtime.close(new_id)?;reap(&mut runtime,new_id)?;
    let reviewed=launch(&registry_path,&second.id,&source,kind,Some("model-two"))?.review_retained_launch(&reader,&successor,&guard,false)?;
    assert!(!reviewed.is_transition());
    let reopened=reviewed.approve(true)?;
    let id=runtime.open(reopened,true,live)?;wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let p=runtime.prepare_request(id,ReaderAction::Chat{question:"Reopen exact new generation".into()})?;
    assert!(p.model_transition_notice().is_none()&&p.includes_retained_history());assert_eq!(p.key(),&successor.key);
    let reopened_stamp=p.accepted_configuration_notice().context("Actual reopened config stamp missing")?;
    assert_eq!(reopened_stamp.fingerprint,stamp.fingerprint);assert_ne!(reopened_stamp.actor,stamp.actor);
    let req=runtime.submit(p,true)?;let terminal=finish(&mut runtime,req)?;
    assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    runtime.close(id)?;reap(&mut runtime,id)?;
    assert_eq!(fs::read_to_string(root.path().join("actual-spawns"))?,"model-one\nmodel-two\nmodel-two\n");
    assert_eq!(fs::read_to_string(root.path().join("wire-model-two"))?.lines().count(),3);
    assert_eq!(lib.load_reader_assistant(&unit,&original.id)?,original);
    Ok(())
}



/// Actual trusted PDFium plus a local tool-free ACP peer. The physical source
/// deliberately exceeds 10 MiB, yet only exact text and bounded metadata cross
/// the wire. Missing/small reported capacity and stale source never send.
#[test]
#[ignore="requires pinned LIT_PDFIUM_PATH and isolated HOME/XDG_CONFIG_HOME/TMPDIR"]
fn actual_full_pdf_text_requires_reported_capacity_and_fresh_owner_review()->Result<()>{
    use litshop_core::reader_assistant::ReaderAssistantRect;
    use litshop_research::reader_assistant_runtime::ReaderModelTransitionOutcome;
    fn pdf()->Vec<u8>{
        let stream=|s:&str|format!("<< /Length {} >>\nstream\n{}\nendstream",s.len(),s);
        let objects=vec![
            "<< /Type /Catalog /Pages 2 0 R /PageLabels << /Nums [0 << /S /r >>] >> >>".to_owned(),
            "<< /Type /Pages /Count 2 /Kids [3 0 R 4 0 R] >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 100] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            stream("BT /F1 12 Tf 20 60 Td (A selected reading passage.) Tj ET\n"),
            stream("BT /F1 12 Tf 20 60 Td (Exact second page.) Tj ET\n"),
            stream(&" ".repeat(10*1024*1024)),
        ];
        let mut bytes=b"%PDF-1.4\n".to_vec();let mut offsets=Vec::new();
        for (i,o) in objects.iter().enumerate(){offsets.push(bytes.len());bytes.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,o).as_bytes());}
        let xref=bytes.len();bytes.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).as_bytes());
        for offset in offsets{bytes.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
        bytes.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).as_bytes());bytes
    }
    let root=tempfile::tempdir()?;let mut lib=Library::open(root.path().join("library"))?;
    let unit=lib.create_with_metadata("Full PDF fixture",litshop_core::Metadata{creators:vec!["Fixture author".into()],..Default::default()})?;
    let file=root.path().join("source.pdf");let bytes=pdf();assert!(bytes.len()>10*1024*1024);fs::write(&file,&bytes)?;lib.add_attachment(&unit,&file)?;
    let a=lib.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256.clone()};
    let anchor=ReaderAssistantAnchor::Pdf{page:1,rects:vec![ReaderAssistantRect{x:50_000,y:200_000,width:700_000,height:200_000}]};
    let executable=root.path().join("full-pdf-peer");let script=r#"#!/usr/bin/python3
import json,sys,pathlib,threading,time
base=pathlib.Path(__file__).parent
model=sys.argv[1] if len(sys.argv)>1 else 'fixture-model';sid='full-pdf-'+model; count=0
def send(o): print(json.dumps(dict(jsonrpc='2.0',**o)),flush=True)
def report():
 # The new actor must emit its own telemetry only after its physical
 # session/new has been observed Ready. Old generation gate files persist.
 if model=='fixture-model-v2':
  deadline=time.monotonic()+15
  while not (base/'generation-v2-ready').exists() and time.monotonic()<deadline:time.sleep(.005)
  if not (base/'generation-v2-ready').exists():return
  send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'usage_update','used':0,'size':120000}}})
  return
 for flag,size,used in [('small-context',32,0),('large-context',120000,0),('after-first-save',120000,1200),('after-second-turn',120000,2400)]:
  deadline=time.monotonic()+15
  while not (base/flag).exists() and time.monotonic()<deadline: time.sleep(.005)
  if not (base/flag).exists(): return
  send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'usage_update','used':used,'size':size}}})
for line in sys.stdin:
 r=json.loads(line);m=r['method'];p=r.get('params',{});i=r.get('id')
 if m=='initialize':result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
 elif m=='session/new':
  assert not p.get('mcpServers') and '_meta' not in p
  result={'sessionId':sid,'models':{'currentModelId':model,'availableModels':[{'modelId':model,'name':'Fixture'}]}}
  threading.Thread(target=report,daemon=True).start()
 elif m=='session/prompt':
  assert '_meta' not in p and len(p['prompt'])==1 and p['prompt'][0]['type']=='text'
  instruction,body=p['prompt'][0]['text'].split('\n',1);data=json.loads(body)
  expected={'document','pdf_text','selection','reading_request'}
  if model=='fixture-model-v2':
   expected.add('retained_dialogue')
   assert count==0 and data['retained_dialogue']==[{'role':'user','text':'Explain this PDF'},{'role':'assistant','text':'Exact full text response.'}]
   assert data['reading_request']=={'action':'discuss','question':'New model reviews full PDF'}
  assert set(data)==expected
  assert 'whole-file upload' in instruction and data['document']['title']=='Full PDF fixture'
  assert data['selection']=='A selected reading passage.'
  pages=data['pdf_text']['pages'];assert len(pages)==2 and [v['page'] for v in pages]==[1,2]
  assert pages[0]['label']=='i' and 'A selected reading passage.' in pages[0]['text'] and 'Exact second page.' in pages[1]['text']
  assert data['pdf_text']['pages_without_native_text']==0
  with (base/'actual-wire').open('a') as f: f.write(json.dumps(data)+'\n')
  count+=1
  if count==3:
   (base/'held-wire-reached').write_text('actual third prompt received')
   deadline=time.monotonic()+10
   while not (base/'release-held-terminal').exists() and time.monotonic()<deadline:time.sleep(.005)
   assert (base/'release-held-terminal').exists()
  send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Exact full text response.'}}}})
  result={'stopReason':'end_turn'}
 elif m=='session/close':result={}
 else:raise ValueError(m)
 if i is not None:send({'id':i,'result':result})
"#;
    fs::write(&executable,script)?;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Full PDF fixture".into(),executable)?;profile.timeout_seconds=15;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=root.path().join("profiles.json");registry.save(&registry_path)?;
    let reader=LibraryReader::open(lib.root())?;let guard=ResultGuard::default();
    let new=|kind|ReaderAssistantLaunch::prepare(&registry_path,&profile.id,source.clone(),anchor.clone(),SELECTION.into(),kind,Some("fixture-model"));
    assert!(new(ReaderAssistantKind::Translation)?.with_verified_full_pdf_context(&reader,&guard,&||true).is_err());
    let launch=new(ReaderAssistantKind::Conversation)?.with_verified_full_pdf_context(&reader,&guard,&||true)?;
    assert_eq!(launch.full_pdf_review_summary(),Some((a.size,2,0,true)));
    let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;let session=runtime.open(launch,true,Arc::new(||true))?;
    wait(&mut runtime,session,|p|p.phase==ReaderPhase::Ready)?;
    let action=||ReaderAction::Chat{question:"Explain this PDF".into()};
    assert!(runtime.prepare_request(session,action()).is_err());assert!(!root.path().join("actual-wire").exists());
    fs::write(root.path().join("small-context"),b"report small window")?;
    let deadline=Instant::now()+Duration::from_secs(10);
    loop{
        match runtime.prepare_request(session,action()){
            Err(e) if e.to_string().contains("exceeds the actual reported context")=>break,
            Err(_)=>{},Ok(_)=>anyhow::bail!("Tiny context allowed whole PDF"),
        }
        ensure!(Instant::now()<deadline,"Actual small context report not observed");thread::sleep(Duration::from_millis(10));
    }
    assert!(!root.path().join("actual-wire").exists());
    fs::write(root.path().join("large-context"),b"report exact larger window")?;
    let prepare=|runtime:&ReaderAssistantRuntime|->Result<_>{
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{if let Ok(review)=runtime.prepare_request(session,action()){return Ok(review);}
            ensure!(Instant::now()<deadline,"Full PDF prompt was not prepared with actual capacity");thread::sleep(Duration::from_millis(10));}
    };
    let denied=prepare(&runtime)?;assert!(runtime.submit(denied,false).is_err());
    let stale=prepare(&runtime)?;let stored=lib.root().join("units").join(&unit).join(&a.relative_path);
    let mut changed=bytes.clone();let last=changed.len()-1;changed[last]=b' ';fs::write(&stored,&changed)?;
    assert!(runtime.submit(stale,true).is_err());fs::write(&stored,&bytes)?;assert!(!root.path().join("actual-wire").exists());
    let review=prepare(&runtime)?;let first_key=review.key().clone();
    let capacity=review.reviewed_history_configuration().context("Exact reported context review missing")?;
    assert!(capacity.contains("pending_utf8_bytes_estimate"));
    assert!(review.outgoing_prompt().contains("Exact second page.")&&!review.outgoing_prompt().contains(&unit));
    let request=runtime.submit(review,true)?;let first=finish(&mut runtime,request)?;
    assert_eq!(first.disposition,ReaderDisposition::Completed);
    assert!(first.save_authority.requires_full_pdf_proof());
    let first_proof=first.save_authority.clone();
    let record=ReaderAssistantRecord::new(first.key.clone(),first.selected_text,vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:first.user_text,created_at_ms:first.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:first.answer.context("No full PDF answer")?,created_at_ms:first.finished_at_ms}])?;
    let library_root=lib.root().to_owned();
    lib.save_reader_assistant(&record,None,&||first_proof.check(&library_root,&record.key,&guard,&||true).is_ok())?;
    // Initial occupancy is historical now; no fresh report for the first
    // completed turn has arrived. Autosave alone is not context telemetry.
    assert!(runtime.prepare_request(session,action()).is_err());
    fs::write(root.path().join("after-first-save"),b"report current completed turn")?;
    let next=prepare(&runtime)?;assert_eq!(next.key(),&first_key);
    let request=runtime.submit(next,true)?;let second=finish(&mut runtime,request)?;
    assert_eq!(second.disposition,ReaderDisposition::Completed);
    assert!(second.save_authority.requires_full_pdf_proof());
    let second_proof=second.save_authority.clone();let mut unsaved=record.clone();
    unsaved.append_messages(vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:second.user_text,created_at_ms:second.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:second.answer.context("Expected actual response")?,created_at_ms:second.finished_at_ms}])?;
    let authority_revision=lib.load(&unit)?.revision;
    // Post-terminal same-size source tamper before sole-writer save: the
    // previously valid candidate cannot become a new record revision.
    fs::write(&stored,&changed)?;
    assert!(second_proof.check(&library_root,&unsaved.key,&guard,&||true).is_err());
    assert!(lib.save_reader_assistant(&unsaved,Some(record.revision),&||second_proof.check(&library_root,&unsaved.key,&guard,&||true).is_ok()).is_err());
    assert_eq!(lib.load(&unit)?.revision,authority_revision);
    assert_eq!(reader.load_reader_assistant(&unit,&record.id)?,record);
    fs::write(&stored,&bytes)?;
    // Real provider gets the third independently reviewed request, then
    // withholds its genuine terminal until the exact physical PDF differs.
    fs::write(root.path().join("after-second-turn"),b"fresh actual context")?;
    let third=prepare(&runtime)?;let request=runtime.submit(third,true)?;
    let deadline=Instant::now()+Duration::from_secs(10);
    while !root.path().join("held-wire-reached").exists(){
        ensure!(Instant::now()<deadline,"Actual third wire not received");thread::sleep(Duration::from_millis(5));
    }
    fs::write(&stored,&changed)?;fs::write(root.path().join("release-held-terminal"),b"owner fixture releases actual terminal")?;
    let third=finish(&mut runtime,request)?;
    assert_eq!(third.disposition,ReaderDisposition::Completed);
    assert_eq!(third.answer.as_deref(),Some("Exact full text response."));
    assert!(!third.save_authority.permits_save(),"Observed actual reply cannot be attached to tampered source");
    assert!(third.save_authority.check(&library_root,&third.key,&guard,&||true).is_err());
    assert_eq!(lib.load(&unit)?.revision,authority_revision);
    assert_eq!(reader.load_reader_assistant(&unit,&record.id)?,record);
    fs::write(&stored,&bytes)?;
    let actual=fs::read_to_string(root.path().join("actual-wire"))?;
    assert_eq!(actual.lines().count(),3);assert_eq!(fs::read(&stored)?,bytes);
    // The refused-save actor is already closing; wait for real teardown.
    reap(&mut runtime,session)?;

    // CROSS-FEATURE: exact retained generation plus explicitly selected
    // full native PDF text on a fresh, different actual model. Its first
    // completed transition candidate MUST carry and use the same full-PDF
    // save authority, not fall through to an ordinary unlinked record.
    let mut changed_profile=profile.fresh_copy("Full PDF changed model fixture".into())?;
    changed_profile.args=vec!["fixture-model-v2".into()];
    registry.insert(changed_profile.clone())?;registry.save(&registry_path)?;
    let launch=ReaderAssistantLaunch::prepare(&registry_path,&changed_profile.id,source.clone(),anchor.clone(),
        SELECTION.into(),ReaderAssistantKind::Conversation,Some("fixture-model-v2"))?
        .with_verified_full_pdf_context(&reader,&guard,&||true)?;
    let reviewed=launch.review_retained_launch(&reader,&record,&guard,false)?;
    assert!(reviewed.is_transition());assert_eq!(reviewed.full_pdf_review_summary(),Some((a.size,2,0,true)));
    let new_session=runtime.open(reviewed.approve(true)?,true,Arc::new(||true))?;
    wait(&mut runtime,new_session,|p|p.phase==ReaderPhase::Ready)?;
    fs::write(root.path().join("generation-v2-ready"),b"actual new model session qualified for its own context report")?;
    let next_action=||ReaderAction::Chat{question:"New model reviews full PDF".into()};
    let prepare_new=|runtime:&ReaderAssistantRuntime|->Result<_>{
        let deadline=Instant::now()+Duration::from_secs(10);
        loop{if let Ok(review)=runtime.prepare_request(new_session,next_action()){return Ok(review);}
            ensure!(Instant::now()<deadline,"Actual changed configuration/full PDF review unavailable");thread::sleep(Duration::from_millis(10));}
    };
    let before_notice=prepare_new(&runtime)?;
    assert!(before_notice.includes_retained_history()&&before_notice.includes_full_pdf_context());
    assert!(runtime.submit(before_notice,true).is_err());
    assert_eq!(fs::read_to_string(root.path().join("actual-wire"))?.lines().count(),3);
    let review=prepare_new(&runtime)?;
    let stamp=review.model_transition_notice().context("Actual changed PDF model notice missing")?;
    assert!(review.outgoing_prompt().contains("Exact second page.")&&!review.outgoing_prompt().contains(&unit));
    let req=runtime.submit(review.acknowledge_model_transition_notice(stamp)?,true)?;
    let polled=wait(&mut runtime,new_session,|p|p.terminal.is_some())?;
    let terminal=polled.terminal.context("Actual changed PDF terminal missing")?;
    assert_eq!(terminal.request,req);assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    assert!(terminal.save_authority.requires_full_pdf_proof()&&terminal.save_authority.permits_save());
    let Some(ReaderModelTransitionOutcome::Candidate(successor))=polled.model_transition else{anyhow::bail!("Missing exact changed PDF generation")};
    assert_eq!(successor.key,terminal.key);assert_eq!(&successor.messages[..record.messages.len()],record.messages.as_slice());
    assert_eq!(successor.model_transitions().last().unwrap().previous_record_id(),record.id.as_str());
    let proof=terminal.save_authority;
    let before=lib.load(&unit)?.revision;
    assert!(proof.check(&library_root,&record.key,&guard,&||true).is_err());
    assert!(lib.save_reader_assistant(&successor,None,&||proof.check(&library_root,&record.key,&guard,&||true).is_ok()).is_err());
    assert_eq!(lib.load(&unit)?.revision,before);
    assert!(reader.load_reader_assistant(&unit,&successor.id).is_err());
    // Wrong-key denial did not consume/extend the actual local save witness.
    // Existing sole writer checks the correct proof at all staging fences.
    lib.save_reader_assistant(&successor,None,&||proof.check(&library_root,&successor.key,&guard,&||true).is_ok())?;
    assert_eq!(reader.load_reader_assistant(&unit,&record.id)?,record);
    assert_eq!(reader.load_reader_assistant(&unit,&successor.id)?,successor);
    assert_eq!(fs::read_to_string(root.path().join("actual-wire"))?.lines().count(),4);
    runtime.close(new_session)?;reap(&mut runtime,new_session)?;Ok(())
}


#[test]
#[ignore="requires isolated XDG_CONFIG_HOME/TMPDIR and local controlled ACP peer"]
fn actual_full_pdf_capacity_drift_before_worker_claim_never_crosses_wire()->Result<()>{
    use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::{SessionManager,SessionPhase,ReviewedReaderHistoryGuard}};
    const BODY:&str="EXACT_FULL_PDF_CONTEXT_CAPACITY_FIXTURE";
    let root=tempfile::tempdir_in(std::env::current_dir()?)?;
    let peer=root.path().join("capacity-peer");
    let script=r#"#!/usr/bin/python3
import json,sys,pathlib,threading,time
base=pathlib.Path(__file__).parent
sid='capacity-fixture'
def send(v): print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def usage(used):send({'method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'usage_update','used':used,'size':1000}}})
def report():
 deadline=time.monotonic()+10
 while not (base/'report-initial').exists() and time.monotonic()<deadline:time.sleep(.005)
 if not (base/'report-initial').exists():return
 usage(0)
 while not (base/'admit-queued').exists() and time.monotonic()<deadline:time.sleep(.005)
 if not (base/'admit-queued').exists():return
 usage(999)
 (base/'capacity-drift-flushed').write_text('actual capacity update')
for line in sys.stdin:
 v=json.loads(line);m=v['method'];i=v.get('id')
 if m=='initialize':r={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
 elif m=='session/new':
  r={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}};threading.Thread(target=report,daemon=True).start()
 elif m=='session/prompt':
  (base/'unexpected-wire').write_text('unexpected full document send');r={'stopReason':'end_turn'}
 elif m=='session/close':r={}
 else:raise ValueError(m)
 if i is not None:send({'id':i,'result':r})
"#;
    fs::write(&peer,script)?;fs::set_permissions(&peer,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Synthetic capacity drift".into(),peer)?;profile.timeout_seconds=10;
    let guard=ResultGuard::default();let once=Arc::new(AtomicBool::new(false));let exposed=once.clone();let base=root.path().to_owned();
    // Same actual admission barrier as the historical config-drift fixture:
    // the indivisible admission lock holds while a real ACP idle notification
    // is flushed. The worker must reject stale capacity before provider claim.
    guard.replace_matcher(Arc::new(move|bytes|{
        if bytes==BODY.as_bytes()&&!exposed.swap(true,Ordering::AcqRel){
            if fs::write(base.join("admit-queued"),b"queued").is_err(){return true;}
            let until=Instant::now()+Duration::from_secs(5);
            while !base.join("capacity-drift-flushed").exists()&&Instant::now()<until{thread::sleep(Duration::from_millis(5));}
            if !base.join("capacity-drift-flushed").exists(){return true;}
            thread::sleep(Duration::from_millis(200));
        }false
    }));
    let mut manager=SessionManager::new();manager.set_result_guard(guard)?;
    let id=Uuid::new_v4().to_string();let setup=AcpSessionSetup::new(None,None)?.with_session_authority_guard(||true).for_reviewed_reader_history(&id)?;
    manager.open_new_with_setup(id.clone(),profile.review()?,vec![],setup,true,|_|None)?;
    let deadline=Instant::now()+Duration::from_secs(10);
    let ready=loop{let status=manager.status(&id).context("Reader actor disappeared")?;if status.phase==SessionPhase::Ready{break status;}
        ensure!(Instant::now()<deadline&&status.phase!=SessionPhase::Failed,"Fixture opening failed");thread::sleep(Duration::from_millis(5));};
    assert!(manager.reviewed_reader_context_capacity(&id,&ready.session_epoch,BODY.len()).is_err());
    fs::write(root.path().join("report-initial"),b"actual usage")?;
    let deadline=Instant::now()+Duration::from_secs(10);
    let (ready,capacity)=loop{let status=manager.status(&id).context("Reader actor disappeared")?;
        if let Ok(capacity)=manager.reviewed_reader_context_capacity(&id,&status.session_epoch,BODY.len()){break (status,capacity);}
        ensure!(Instant::now()<deadline,"Initial actual usage missing");thread::sleep(Duration::from_millis(5));};
    assert_eq!(capacity.reported(),(0,1000));
    // A genuine smaller capacity proof cannot authorize a larger body, even
    // when all model/epoch/telemetry witnesses are otherwise current.
    let short=manager.reviewed_reader_context_capacity(&id,&ready.session_epoch,1)?;
    let wrong=ReviewedReaderHistoryGuard::new(ready.config_revision,"fixture-model".into(),Arc::new(||true))?.with_required_context(short)?;
    assert!(manager.send_exact_reader_history_guarded(&id,&ready.session_epoch,"x".repeat(1001),"Reviewed fixture question".into(),true,wrong).is_err());
    assert!(!once.load(Ordering::Acquire)&&!root.path().join("unexpected-wire").exists());
    assert_eq!(manager.status(&id).context("Reader actor disappeared")?.phase,SessionPhase::Ready);
    let release=ReviewedReaderHistoryGuard::new(ready.config_revision,"fixture-model".into(),Arc::new(||true))?.with_required_context(capacity)?;
    assert_eq!(manager.send_exact_reader_history_guarded(&id,&ready.session_epoch,BODY.into(),"Reviewed fixture question".into(),true,release)?,1);
    assert!(once.load(Ordering::Acquire));assert!(root.path().join("capacity-drift-flushed").exists());
    let deadline=Instant::now()+Duration::from_secs(10);
    let terminal=loop{let status=manager.status(&id).context("Reader actor disappeared")?;if status.phase==SessionPhase::Failed{break status;}
        ensure!(Instant::now()<deadline,"Queued stale capacity was not denied");thread::sleep(Duration::from_millis(5));};
    assert_eq!(terminal.usage.context.as_ref().map(|u|(u.used,u.size)),Some((999,1000)));
    assert!(!capacity.current(&terminal)&&!root.path().join("unexpected-wire").exists());
    assert!(manager.last_turn(&id).is_none());
    manager.close(&id)?;let deadline=Instant::now()+Duration::from_secs(10);
    while !manager.worker_reaped(&id,&ready.session_epoch){ensure!(Instant::now()<deadline,"Reader worker not reaped");thread::sleep(Duration::from_millis(5));}
    Ok(())
}
