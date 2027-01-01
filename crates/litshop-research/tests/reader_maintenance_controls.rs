#![cfg(target_os="linux")]
//! Actual isolated peer, owner-approved Reader Assistant, context observation,
//! idle-only Stop, actual physical reap. No provider account or network.
use anyhow::{ensure,Context,Result};
use litshop_core::{Library,reader_assistant::{ReaderAssistantAnchor,ReaderAssistantKind,ReaderAssistantSource}};
use litshop_plugins::{agent_profiles::{AgentProfile,AgentRegistry},execution_result_guard::ResultGuard};
use litshop_research::reader_assistant_runtime::{ReaderAssistantLaunch,ReaderAssistantRuntime,ReaderAction,ReaderPhase,ReaderDisposition,ReaderPoll,ReaderRequestId};
use std::{fs,os::unix::fs::PermissionsExt,sync::Arc,time::{Instant,Duration},thread};
use uuid::Uuid;
const TEXT:&str="Exact synthetic reader selection.";
const PEER:&str=r#"#!/usr/bin/python3
import json,sys
sid='reader-maintenance-fixture'; held=None
def send(o): print(json.dumps(o),flush=True)
def update(data): send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':sid,'update':data}})
for line in sys.stdin:
    r=json.loads(line);method=r.get('method');p=r.get('params',{});i=r.get('id')
    if method=='initialize':result={'protocolVersion':1,'agentCapabilities':{},'authMethods':[]}
    elif method=='session/new':
        assert not p.get('mcpServers') and '_meta' not in p
        result={'sessionId':sid,'models':{'currentModelId':'fixture-model','availableModels':[{'modelId':'fixture-model','name':'Fixture'}]}}
    elif method=='session/prompt':
        assert len(p['prompt'])==1 and '_meta' not in p
        wire=p['prompt'][0]['text']
        update({'sessionUpdate':'usage_update','used':123,'size':1000,'cost':{'amount':0.045,'currency':'USD'}})
        update({'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Actual reply.'}})
        if 'Hold proof' in wire:held=i;continue
        result={'stopReason':'end_turn'}
    elif method=='session/cancel':
        assert held is not None
        send({'jsonrpc':'2.0','id':held,'result':{'stopReason':'cancelled'}});held=None;continue
    elif method=='session/close':result={}
    else:raise ValueError(method)
    if i is not None:send({'jsonrpc':'2.0','id':i,'result':result})
"#;
fn await_poll(runtime:&mut ReaderAssistantRuntime,id:Uuid,mut ready:impl FnMut(&ReaderPoll)->bool)->Result<ReaderPoll>{
    let deadline=Instant::now()+Duration::from_secs(12);
    loop{let p=runtime.poll(id)?;if ready(&p){return Ok(p)}
        ensure!(Instant::now()<deadline,"Reader maintenance fixture timeout");thread::sleep(Duration::from_millis(10));}
}
fn finish(runtime:&mut ReaderAssistantRuntime,request:ReaderRequestId)->Result<ReaderDisposition>{
    let r=await_poll(runtime,request.session,|p|p.terminal.is_some())?.terminal.context("Missing actual request terminal")?;
    assert_eq!(r.request,request);Ok(r.disposition)
}
#[test]
#[ignore="requires isolated XDG_CONFIG_HOME and canonical local TMPDIR"]
fn actual_reader_maintenance_observation_and_idle_stop()->Result<()>{
    let t=tempfile::tempdir()?;let mut lib=Library::open(t.path().join("library"))?;
    let unit=lib.create("Synthetic reader control")?;let path=t.path().join("source.md");fs::write(&path,TEXT)?;lib.add_attachment(&unit,&path)?;
    let a=lib.load(&unit)?.attachments[0].clone();
    let source=ReaderAssistantSource{unit_id:unit,attachment_id:a.id,attachment_version:a.version,delta_id:None,sha256:a.sha256};
    let executable=t.path().join("reader-control-peer");fs::write(&executable,PEER)?;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700))?;
    let mut profile=AgentProfile::new("Reader control fixture".into(),executable)?;profile.timeout_seconds=10;
    let mut registry=AgentRegistry::default();registry.insert(profile.clone())?;let registry_path=t.path().join("profiles.json");registry.save(&registry_path)?;
    let launch=|purpose|ReaderAssistantLaunch::prepare(&registry_path,&profile.id,source.clone(),ReaderAssistantAnchor::Markdown{start:0,end:TEXT.len() as u64},TEXT.into(),purpose,Some("fixture-model"));
    let mut runtime=ReaderAssistantRuntime::new(ResultGuard::default())?;
    let translator=runtime.open(launch(ReaderAssistantKind::Translation)?,true,Arc::new(||true))?;
    await_poll(&mut runtime,translator,|p|p.phase==ReaderPhase::Ready)?;
    assert!(runtime.maintenance_observation(translator).is_none());
    runtime.close(translator)?;await_poll(&mut runtime,translator,|p|p.worker_reaped)?;assert!(runtime.reap_closed(translator)?);
    let id=runtime.open(launch(ReaderAssistantKind::Conversation)?,true,Arc::new(||true))?;
    await_poll(&mut runtime,id,|p|p.phase==ReaderPhase::Ready)?;
    let before=runtime.maintenance_observation(id).context("Actual Assistant observation absent")?;
    assert_eq!(before.model.as_deref(),Some("fixture-model"));assert!(before.idle_ready);assert!(before.context.is_none());
    let review=runtime.prepare_request(id,ReaderAction::Chat{question:"Observe exact context".into()})?;
    let request=runtime.submit(review,true)?;assert_eq!(finish(&mut runtime,request)?,ReaderDisposition::Completed);
    let actual=runtime.maintenance_observation(id).context("Actual Assistant observation absent")?;
    assert!(actual.idle_ready);assert_eq!(actual.context,Some((123,1000)));assert_eq!(actual.reported_cost,Some(("0.045".into(),"USD".into())));
    assert!(actual.cache_read.is_none()&&actual.cache_write.is_none()&&actual.cache_hit_basis_points.is_none());
    let review=runtime.prepare_request(id,ReaderAction::Chat{question:"Hold proof".into()})?;let request=runtime.submit(review,true)?;
    await_poll(&mut runtime,id,|p|p.phase==ReaderPhase::Running&&p.text_chunks.iter().any(|text|text.contains("Actual reply")))?;
    assert!(runtime.retire_idle_assistant(actual.stamp.clone()).is_err(),"Stop must not cancel a live turn");
    runtime.stop(id,request)?;assert_eq!(finish(&mut runtime,request)?,ReaderDisposition::Cancelled);
    let stop=runtime.maintenance_observation(id).context("Expected same idle actor")?;
    assert!(stop.idle_ready);runtime.retire_idle_assistant(stop.stamp.clone())?;
    await_poll(&mut runtime,id,|p|p.worker_reaped)?;assert!(runtime.reap_closed(id)?);
    assert!(runtime.maintenance_observation(id).is_none());assert!(runtime.retire_idle_assistant(stop.stamp).is_err());
    assert_eq!(fs::read_to_string(path)?,TEXT);
    Ok(())
}
