//! Real ACP stdio (offline synthetic peer), actual actor/archive and two
//! independent process epochs. Not a commercial provider acceptance test.
#![cfg(unix)]
use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::{SessionManager,SessionPhase},
    agent_profiles::AgentProfile,context_compaction::AcceptedCompaction,turn_transcript::TurnTranscriptStore};
use std::{fs,os::unix::fs::PermissionsExt,path::Path,time::{Duration,Instant},thread};
const PEER:&str=r#"#!/usr/bin/python3
import sys,json,pathlib
mode=sys.argv[1]
def send(v):print(json.dumps(dict(jsonrpc='2.0',**v)),flush=True)
def reply(r,v):send(dict(id=r['id'],result=v))
for line in sys.stdin:
 r=json.loads(line);m=r.get('method');p=r.get('params')
 if m=='initialize':reply(r,dict(protocolVersion=1,agentCapabilities={}))
 elif m=='session/new':
  assert not p['mcpServers'] and '_meta' not in p and 'systemPrompt' not in p
  if mode=='staged':
   model='other-model' if pathlib.Path(sys.argv[0]).with_suffix('.different-model').exists() else 'fixture-model'
   reply(r,dict(sessionId='S',configOptions=[dict(id='model',name='Model',category='model',type='select',currentValue=model,options=[dict(value=model,name='Fixture model')])]))
  else:reply(r,dict(sessionId='S'))
 elif m=='session/prompt':
  t=p['prompt'][0]['text']
  if mode in ('sum','fail'):
   cmd,obj=t.split('\n',1); assert '仅压缩' in cmd
   v=json.loads(obj);assert list(v)==['prior_summary','visible_turns'] and len(v['visible_turns'])>=1
   if mode=='fail':
    reply(r,dict(stopReason='refusal'));continue
   out=v['prior_summary']+'|'+','.join(str(i['turn']) for i in v['visible_turns'])
   send(dict(method='session/update',params=dict(sessionId='S',update=dict(sessionUpdate='usage_update',used=80,size=12000))))
  elif mode=='staged':
   if 'reviewed_historical_context' in t:
    v=json.loads(t);assert v['explicit_user_request']=='continue explicitly'
    assert 'recent_turns' in v['reviewed_historical_context'] and 'staged retained' in v['reviewed_historical_context']
    out='new context received once'
   else:out='ordinary user response'
  elif mode=='new':
   assert '以下为已审核' in t and 'recent_turns' in t and 'retained evidence' in t and 'old answer' in t
   out='new actor received reviewed context'
  else:out='old answer'
  send(dict(method='session/update',params=dict(sessionId='S',update=dict(sessionUpdate='agent_message_chunk',content=dict(type='text',text=out)))))
  reply(r,dict(stopReason='end_turn'))
 else:raise AssertionError(m)
"#;
fn profile(p:&Path,mode:&str)->AgentProfile{
 let mut v=AgentProfile::new(mode.into(),p.into()).unwrap();v.args=vec![mode.into()];v.timeout_seconds=5;v
}
fn ready(m:&SessionManager,id:&str)->String{
 let deadline=Instant::now()+Duration::from_secs(15);
 loop{let s=m.status(id).unwrap();if s.phase==SessionPhase::Ready{return s.session_epoch}
 assert!(!matches!(s.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"{s:?}");thread::sleep(Duration::from_millis(4));}
}
fn open(m:&mut SessionManager,p:&Path,mode:&str,id:&str,project:&str){
 m.open_new_with_setup(id.into(),profile(p,mode).review().unwrap(),vec![],AcpSessionSetup::default().for_project(project,1).unwrap(),true,|_|None).unwrap();ready(m,id);
}
#[test]fn source_retained_confirmation_fenced_real_handoff(){
 let dir=tempfile::tempdir().unwrap();std::env::set_var("XDG_CONFIG_HOME",dir.path());
 let p=dir.path().join("peer");fs::write(&p,PEER).unwrap();fs::set_permissions(&p,fs::Permissions::from_mode(0o700)).unwrap();
 let mut m=SessionManager::new();open(&mut m,&p,"old","original","research");let epoch=ready(&m,"original");
 for text in ["a".repeat(75000),"b".repeat(75000),"retained evidence".into()]{
    m.send("original",text,true).unwrap();ready(&m,"original");
 }
 {
  use litshop_plugins::agent_profiles::{AgentRegistry,default_registry_path};
  let path=default_registry_path().unwrap();let mut reg=AgentRegistry::load(&path).unwrap();reg.insert(profile(&p,"sum")).unwrap();reg.save(&path).unwrap();
  let mut output=Vec::new();
  litshop_plugins::context_compaction_cli::run(&mut "1\n1\n压缩\n应用\n".as_bytes(),&mut output,1).unwrap();
  let output=String::from_utf8(output).unwrap();assert!(output.contains("已保存摘要回执")&&output.contains("|1|2"));
  let mut no=Vec::new();litshop_plugins::context_compaction_cli::run(&mut "1\n1\n取消\n".as_bytes(),&mut no,1).unwrap();
  assert!(String::from_utf8(no).unwrap().ends_with("已取消\n"));
 }
 let store=TurnTranscriptStore::device_existing().unwrap().unwrap();
 let original=store.read(&epoch,1).unwrap();assert_eq!(original.start.user_text.len(),75000);
 assert!(m.prepare_context_compaction("original","wrong",1).is_err());
 let plan=m.prepare_context_compaction("original",&epoch,1).unwrap();
 let sum=profile(&p,"sum").review().unwrap();assert!(plan.run(&store,&sum,false).is_err());
 assert!(plan.run(&store,&profile(&p,"fail").review().unwrap(),true).is_err());
 let proposal=plan.run(&store,&sum,true).unwrap();assert_eq!(proposal.passes().len(),2);
 assert!(proposal.passes().iter().all(|p|p.reported_context==Some((80,12000))));
 assert_eq!(proposal.text(),"|1|2");assert!(m.accept_context_compaction(proposal,"wrong",true).is_err());
 let proposal=plan.run(&store,&sum,true).unwrap();let digest=proposal.digest();
 let accepted=m.accept_context_compaction(proposal,&digest,true).unwrap();
 let fresh=AcceptedCompaction::reopen(&store,&epoch,accepted.receipt()).unwrap();
 assert_eq!(store.read(&epoch,1).unwrap().start.user_text,original.start.user_text);
 assert!(m.send_compacted_context(&fresh,"original",&epoch,true).is_err());
 open(&mut m,&p,"new","wrong","foreign");let wrong=ready(&m,"wrong");assert!(m.send_compacted_context(&fresh,"wrong",&wrong,true).is_err());
 use std::cell::Cell;
 let invoked=Cell::new(false);
 assert!(fresh.reassemble_for_new_session(&store,fresh.receipt(),false,||{invoked.set(true);Ok(AcpSessionSetup::default())}).is_err());
 assert!(!invoked.get());
 fresh.reassemble_for_new_session(&store,fresh.receipt(),true,||{invoked.set(true);Ok(AcpSessionSetup::default())}).unwrap();assert!(invoked.get());
 // No concurrent second top-level Coordinator. Explicitly close/reap the old
 // actor and reopen a fresh epoch under the existing Coordinator identity.
 let stale=plan.run(&store,&sum,true).unwrap();let d=stale.digest();
 m.close("original").unwrap();
 let deadline=Instant::now()+Duration::from_secs(10);
 while !m.worker_reaped("original",&epoch){assert!(Instant::now()<deadline);thread::sleep(Duration::from_millis(5));}
 m.forget_closed("original").unwrap();open(&mut m,&p,"new","original","research");let new=ready(&m,"original");
 assert!(m.accept_context_compaction(stale,&d,true).is_err());
 assert!(m.send_compacted_context(&fresh,"original",&new,false).is_err());
 assert_eq!(m.send_compacted_context(&fresh,"original",&new,true).unwrap(),1);
 ready(&m,"original");assert_eq!(store.read(&new,1).unwrap().terminal.unwrap().assistant_text,"new actor received reviewed context");
 assert!(m.send_compacted_context(&fresh,"original",&new,true).is_err());
 assert_eq!(store.read(&epoch,3).unwrap().start.user_text,"retained evidence");
 staged_continuation(&mut m,&p);
}

// This is intentionally part of the same environment-isolated fixture binary;
// no test may race process-global XDG_CONFIG_HOME with another fixture.
fn staged_continuation(m:&mut SessionManager,p:&Path){
 let profile=profile(p,"staged");let local="staged";let project="research";
 m.open_new_with_setup(local.into(),profile.review().unwrap(),vec![],AcpSessionSetup::default().for_project(project,1).unwrap(),true,|_|None).unwrap();
 let epoch=ready(m,local);
 for text in ["staged first","staged retained"]{m.send(local,text.into(),true).unwrap();ready(m,local);}
 let store=TurnTranscriptStore::device_existing().unwrap().unwrap();let sum=super_profile(p);
 let plan=m.prepare_context_compaction(local,&epoch,1).unwrap();let proposal=plan.run(&store,&sum,true).unwrap();let digest=proposal.digest();
 let accepted=m.accept_context_compaction(proposal,&digest,true).unwrap();let receipt=accepted.receipt().to_owned();
 let prepare=||AcpSessionSetup::default().for_project(project,1);
 let stage=|m:&SessionManager|m.stage_compacted_continuation(&accepted,&receipt,profile.review().unwrap(),vec![],true,prepare,|_|None).unwrap();
 assert!(m.stage_compacted_continuation(&accepted,&receipt,profile.review().unwrap(),vec![],false,||panic!("unapproved assembly"),|_|None).is_err());
 assert!(m.stage_compacted_continuation(&accepted,&receipt,profile.review().unwrap(),vec![],true,||AcpSessionSetup::default().for_project("foreign",1),|_|None).is_err());
 let poll=|c:&litshop_plugins::acp_sessions::CompactionContinuation|{let deadline=Instant::now()+Duration::from_secs(15);loop{let s=c.status().unwrap();if s.phase==SessionPhase::Ready{return s.session_epoch;}assert!(!matches!(s.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"{s:?}");thread::sleep(Duration::from_millis(4));}};
 let candidate=stage(m);let new=poll(&candidate);
 assert_eq!(m.status(local).unwrap().session_epoch,epoch);assert_eq!(candidate.status().unwrap().started_turn_count,Some(0));
 assert!(m.commit_compacted_continuation(candidate,&receipt,&new,false).is_err());assert_eq!(m.status(local).unwrap().session_epoch,epoch);
 let candidate=stage(m);let _new=poll(&candidate);
 assert!(m.commit_compacted_continuation(candidate,&receipt,"stale-epoch",true).is_err());assert_eq!(m.status(local).unwrap().session_epoch,epoch);
 let model_marker=p.with_extension("different-model");fs::write(&model_marker,b"fixture only").unwrap();
 let candidate=stage(m);let different=poll(&candidate);fs::remove_file(&model_marker).unwrap();
 assert!(m.commit_compacted_continuation(candidate,&receipt,&different,true).is_err());assert_eq!(m.status(local).unwrap().session_epoch,epoch);
 let candidate=stage(m);let new=poll(&candidate);m.commit_compacted_continuation(candidate,&receipt,&new,true).unwrap();
 assert_eq!(m.status(local).unwrap().session_epoch,new);assert_eq!(m.status(local).unwrap().started_turn_count,Some(0));
 assert!(m.send(local,"denied".into(),false).is_err());
 assert_eq!(m.send(local,"continue explicitly".into(),true).unwrap(),1);ready(m,local);
 let t=store.read(&new,1).unwrap();assert_eq!(t.start.user_text,"continue explicitly");assert_eq!(t.terminal.unwrap().assistant_text,"new context received once");
 assert_eq!(m.last_turn(local).unwrap().user_text,"continue explicitly","compatibility context never becomes a synthetic archived user message");
 m.send(local,"second".into(),true).unwrap();ready(m,local);
 assert_eq!(store.read(&new,2).unwrap().terminal.unwrap().assistant_text,"ordinary user response");
 assert_eq!(store.read(&epoch,2).unwrap().start.user_text,"staged retained");
 let repeat=m.prepare_context_compaction(local,&new,1).unwrap();let prop=repeat.run(&store,&sum,true).unwrap();
 assert!(prop.text().contains("staged retained"),"prior reviewed evidence must survive subsequent compaction");
 let d=prop.digest();let accepted=m.accept_context_compaction(prop,&d,true).unwrap();
 assert!(AcceptedCompaction::reopen(&store,&new,accepted.receipt()).unwrap().handoff_text(&store).unwrap().contains("staged retained"));
 let receipt=accepted.receipt().to_owned();
 let candidate=m.stage_compacted_continuation(&accepted,&receipt,profile.review().unwrap(),vec![],true,prepare,|_|None).unwrap();let staged=poll(&candidate);
 m.send(local,"original advances during preview".into(),true).unwrap();ready(m,local);
 assert!(m.commit_compacted_continuation(candidate,&receipt,&staged,true).is_err());assert_eq!(m.status(local).unwrap().session_epoch,new);
 assert_eq!(store.read(&new,3).unwrap().start.user_text,"original advances during preview");
}
fn super_profile(p:&Path)->litshop_plugins::agent_profiles::AgentLaunchReview{profile(p,"sum").review().unwrap()}
