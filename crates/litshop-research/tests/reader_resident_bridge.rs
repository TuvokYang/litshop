#![cfg(target_os="linux")]
//! Real local ACP worker, exact .lit note, host-owned adoption, detach,
//! reattach and physical Stop/reap. No provider account or maintenance calls.
use anyhow::{ensure,Context,Result};
use litshop_core::{Library,LibraryReader,reader_assistant::{ReaderAssistantAnchor,ReaderAssistantKind,ReaderAssistantMessage,ReaderAssistantRecord,ReaderAssistantRole,ReaderAssistantSource}};
use litshop_plugins::{agent_profiles::{AgentProfile,AgentRegistry},execution_result_guard::ResultGuard,agent_settings_projection::reader_maintenance::Strategy};
use litshop_research::{reader_assistant_runtime::{ReaderAssistantLaunch,ReaderAssistantRuntime,ReaderAction,ReaderPhase,ReaderDisposition,ReaderPoll,ReaderResidentLaunchReview,ActualReaderResidentHost},
    reader_resident_host::ResidentPhase};
use std::{fs,os::unix::fs::PermissionsExt,sync::Arc,time::{Instant,Duration},thread};
use uuid::Uuid;
const TEXT:&str="Exact synthetic resident reader passage.";
const PEER:&str=r#"#!/usr/bin/python3
import json,sys,pathlib
base=pathlib.Path(__file__).parent
sid='reader-resident-fixture'
def send(o):print(json.dumps(o),flush=True)
def trace(method):
    with (base/'trace').open('a') as f:f.write(method+'\n')
for line in sys.stdin:
    r=json.loads(line);method=r.get('method');p=r.get('params',{});i=r.get('id')
    trace(method)
    if method=='initialize':result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
    elif method=='session/new':
        assert not p.get('mcpServers') and '_meta' not in p
        result={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}}
    elif method=='session/prompt':
        assert len(p['prompt'])==1 and '_meta' not in p
        send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Actual resident answer.'}}}})
        result={'stopReason':'end_turn'}
    elif method=='session/close':result={}
    else:raise ValueError(method)
    if i is not None:send({'jsonrpc':'2.0','id':i,'result':result})
"#;
fn wait(runtime:&mut ReaderAssistantRuntime,id:Uuid,mut ready:impl FnMut(&ReaderPoll)->bool)->Result<ReaderPoll>{
    let deadline=Instant::now()+Duration::from_secs(12);
    loop{let p=runtime.poll(id)?;if ready(&p){return Ok(p)}
        ensure!(Instant::now()<deadline,"Resident Reader fixture timeout");thread::sleep(Duration::from_millis(10));}
}
fn answer(runtime:&mut ReaderAssistantRuntime,id:Uuid,question:&str)->Result<ReaderAssistantRecord>{
    let review=runtime.prepare_request(id,ReaderAction::Chat{question:question.into()})?;
    let request=runtime.submit(review,true)?;
    let terminal=wait(runtime,id,|p|p.terminal.is_some())?.terminal.context("Actual Reader result unavailable")?;
    assert_eq!(terminal.request,request);assert_eq!(terminal.disposition,ReaderDisposition::Completed);
    assert!(terminal.save_authority.permits_save());
    ReaderAssistantRecord::new(terminal.key,terminal.selected_text,vec![
        ReaderAssistantMessage{role:ReaderAssistantRole::User,text:terminal.user_text,created_at_ms:terminal.admitted_at_ms},
        ReaderAssistantMessage{role:ReaderAssistantRole::Assistant,text:terminal.answer.context("Actual answer absent")?,created_at_ms:terminal.finished_at_ms},
    ])
}
#[test]
#[ignore="requires isolated XDG_CONFIG_HOME and canonical local TMPDIR"]
fn actual_host_owned_reader_adoption_detach_stop_reap_and_source_fence()->Result<()>{
    let t=tempfile::tempdir()?;let mut lib=Library::open(t.path().join("library"))?;
    let unit=lib.create("Resident Reader fixture")?;let source_file=t.path().join("original.md");fs::write(&source_file,TEXT)?;lib.add_attachment(&unit,&source_file)?;
    let a=lib.load(&unit)?.attachments[0].clone();let source=ReaderAssistantSource{unit_id:unit.clone(),attachment_id:a.id.clone(),attachment_version:a.version,delta_id:None,sha256:a.sha256};
    let peer=t.path().join("resident-reader-peer");fs::write(&peer,PEER)?;fs::set_permissions(&peer,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Resident fixture".into(),peer)?;profile.timeout_seconds=10;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=t.path().join("profiles.json");registry.save(&registry_path)?;
    let reader=LibraryReader::open(lib.root())?;let guard=ResultGuard::default();
    let launch=||ReaderAssistantLaunch::prepare(&registry_path,&profile.id,source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:TEXT.len() as u64},TEXT.into(),ReaderAssistantKind::Conversation,Some("fixture-model"));
    let mut host=ActualReaderResidentHost::default();
    // Ordinary modal authority cannot be revived/transferred after Drop.
    let mut modal=ReaderAssistantRuntime::new(guard.clone())?;
    let id=modal.open(launch()?,true,Arc::new(||true))?;wait(&mut modal,id,|p|p.phase==ReaderPhase::Ready)?;
    let old=answer(&mut modal,id,"Modal question")?;lib.save_reader_assistant(&old,None,&||true)?;
    assert!(host.prepare_adoption(&modal,id,&old,100).is_err());
    modal.close(id)?;wait(&mut modal,id,|p|p.worker_reaped)?;assert!(modal.reap_closed(id)?);
    // Actual separately reviewed host launch (no generic send after adoption).
    let mut runtime=ReaderAssistantRuntime::new(guard.clone())?;
    let id=ReaderResidentLaunchReview::prepare(launch()?,&reader)?.approve(&mut runtime,true)?;
    wait(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let record=answer(&mut runtime,id,"Actual host question")?;
    assert!(host.prepare_adoption(&runtime,id,&record,100).is_err(),"Unsaved reader dialogue cannot be adopted");
    lib.save_reader_assistant(&record,None,&||true)?;
    let review=host.prepare_adoption(&runtime,id,&record,100)?;let binding=review.actor();
    assert_eq!(binding.logical.conversation,Uuid::parse_str(&record.id)?);
    host.adopt(runtime,review,true,101).map_err(|(runtime,error)|{drop(runtime);error})?;
    let ticket=host.attach(binding)?;host.set_strategy(&ticket,Strategy::HotHold)?;host.detach(ticket)?;
    assert_eq!(host.poll(binding.logical)?.phase,ResidentPhase::Detached);
    let trace=t.path().join("trace");assert_eq!(fs::read_to_string(&trace)?.lines().filter(|l|*l=="session/prompt").count(),2);
    let stale=host.prepare_stop(binding,true,102)?;let ticket=host.attach(binding)?;
    assert!(host.stop(stale,true,103).is_err());assert!(host.view_current(&ticket));host.detach(ticket)?;
    // Physical same-manifest tamper can never reattach as a verified
    // source. Restore only the disposable synthetic fixture bytes.
    let stored=lib.attachment_path(&unit,&a.id)?;fs::write(&stored,b"Changed synthetic source")?;
    assert!(host.attach(binding).is_err());fs::write(&stored,TEXT)?;
    let ticket=host.attach(binding)?;host.detach(ticket)?;
    let stop=host.prepare_stop(binding,true,104)?;host.stop(stop,true,105)?;
    let deadline=Instant::now()+Duration::from_secs(12);
    loop{let view=host.poll(binding.logical)?;if view.phase==ResidentPhase::Stopped{assert!(view.actor.is_none());break}
        ensure!(Instant::now()<deadline,"Actual resident actor not reaped");thread::sleep(Duration::from_millis(10));}
    assert_eq!(fs::read_to_string(&trace)?.lines().filter(|l|*l=="session/prompt").count(),2);
    assert!(host.attach(binding).is_err());assert_eq!(fs::read(stored)?,TEXT.as_bytes());
    Ok(())
}
