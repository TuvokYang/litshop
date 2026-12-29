use anyhow::Result;
use litshop_plugins::{lifecycle_wire::{self,OwnerAnswer},research_xml::{self,parse_tool_call}};
use litshop_research::{ResearchSessionLease,lifecycle_tools::{LifecycleBinding,LifecycleEvent,LifecycleLease}};
use serde_json::json;
use std::{sync::{Arc,atomic::{AtomicUsize,Ordering,AtomicBool}},time::Duration};
fn names()->std::collections::BTreeSet<String>{lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect()}
fn binding()->LifecycleBinding{LifecycleBinding{project:None,task:None,conversation:"fixture-conversation".into(),attempt:"fixture-attempt".into()}}
#[test]
fn strict_xml_and_cancellation_no_implicit_answer()->Result<()>{
    let canceled=Arc::new(AtomicBool::new(false));let flag=canceled.clone();
    let lease=LifecycleLease::new(binding(),&names(),move|r,current|{assert!(current());assert_eq!(r.request.question,"literal question");flag.store(true,Ordering::Release);Ok(Some(OwnerAnswer::Option{id:"b".into()}))})?;
    let session=ResearchSessionLease::lifecycle_only(lease.clone())?;
    let allowed=lifecycle_wire::TOOLS;
    let q=parse_tool_call(r#"<tool_call name="ask_question" id="q"><arguments>{&quot;question&quot;:&quot;literal question&quot;,&quot;options&quot;:[{&quot;id&quot;:&quot;a&quot;,&quot;label&quot;:&quot;A&quot;},{&quot;id&quot;:&quot;b&quot;,&quot;label&quot;:&quot;B&quot;}]}</arguments></tool_call>"#,allowed)?.unwrap();
    assert!(session.call_tool_guarded(&q.name,&q.arguments,&||!canceled.load(Ordering::Acquire)).is_err());
    assert!(matches!(lease.snapshot()?.events.last(),Some(LifecycleEvent::QuestionInterrupted{..})));
    assert!(session.call_tool(&q.name,&q.arguments).is_err());
    let pending=lease.snapshot()?.pending_question.unwrap();lease.resolve_interrupted_question(&pending,None)?;
    assert!(parse_tool_call(r#"<tool_call name="phase_report" id="p"><arguments>{&quot;phase&quot;:&quot;p&quot;,&quot;phase&quot;:&quot;duplicate&quot;,&quot;report&quot;:&quot;r&quot;}</arguments></tool_call>"#,allowed).is_err());
    let c=parse_tool_call(r#"<tool_call name="complete" id="c"><arguments>{&quot;outcome&quot;:&quot;blocked&quot;,&quot;report&quot;:&quot;blocked&quot;,&quot;checklist&quot;:[{&quot;item&quot;:&quot;check&quot;,&quot;done&quot;:false}],&quot;dependencies&quot;:[]}</arguments></tool_call>"#,allowed)?.unwrap();
    let result=session.call_tool(&c.name,&c.arguments)?;assert!(session.lifecycle_terminal());assert!(research_xml::encode_tool_result(&c,&result)?.contains("success_verified"));assert!(session.call_tool(&c.name,&c.arguments).is_err());
    session.revoke()?;assert!(!session.authorized());Ok(())
}
#[cfg(target_os="linux")]
#[test]
fn actual_stdio_attempt_refusal_answer_and_real_stop()->Result<()>{
    use litshop_plugins::acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup};
    let count=Arc::new(AtomicUsize::new(0));let seen=count.clone();
    let lease=LifecycleLease::new(binding(),&names(),move|r,current|{assert!(current());let n=seen.fetch_add(1,Ordering::AcqRel);assert_eq!(r.binding,binding());if n==0{assert_eq!(r.request.question,"first deny");Ok(None)}else{assert_eq!(r.request.question,"second answer");Ok(Some(OwnerAnswer::Option{id:"b".into()}))}})?;
    let session=Arc::new(ResearchSessionLease::lifecycle_only(lease.clone())?);let dispatch=session.clone();
    let defs=session.tool_definitions().to_vec();assert!(AcpNativeTools::new(defs.clone(),|_,_|Ok(json!(null))).is_err());
    let native=AcpNativeTools::new_guarded(defs,move|name,args,guard|dispatch.call_tool_guarded(name,args,guard))?;
    let fixture=std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_lifecycle_agent.py");
    let mut config=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),fixture.display().to_string()]);config.trusted_external_process=true;config.timeout=Duration::from_secs(15);
    let mut client=AcpClient::spawn(config)?;client.initialize()?;let authority=session.clone();client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Lifecycle fixture".into()))?.with_session_authority_guard(move||authority.authorized()))?;let id=client.new_session()?;
    let response=client.prompt(&id,"synthetic lifecycle fixture")?;
    assert_eq!(response.stop_reason,"max_tokens");assert!(response.text.contains("LIFECYCLE_FIXTURE_REAL_END"));assert!(client.lifecycle_completed());assert!(client.prompt(&id,"next prompt").is_err());
    assert_eq!(count.load(Ordering::Acquire),2);let s=lease.snapshot()?;assert_eq!(s.events.len(),7);assert!(!s.completion.unwrap().claimed_ready());Ok(())
}

#[cfg(target_os="linux")]
#[test]
fn actual_healthy_end_turn_requires_fresh_attempt_before_reuse()->Result<()>{
    use litshop_plugins::acp::{AcpClient,AcpConfig,AcpNativeTools,AcpSessionSetup};
    let lease=LifecycleLease::new(binding(),&names(),|r,_|if r.request.question=="first deny"{Ok(None)}else{Ok(Some(OwnerAnswer::Option{id:"b".into()}))})?;
    let session=Arc::new(ResearchSessionLease::lifecycle_only(lease.clone())?);let dispatch=session.clone();let native=AcpNativeTools::new_guarded(session.tool_definitions().to_vec(),move|n,a,g|dispatch.call_tool_guarded(n,a,g))?;
    let fixture=std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owned_lifecycle_agent.py");
    let mut config=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),fixture.display().to_string(),"healthy".into()]);config.trusted_external_process=true;config.timeout=Duration::from_secs(15);
    let mut client=AcpClient::spawn(config)?;client.initialize()?;let authority=session.clone();let renewal=lease.clone();
    client.set_session_setup(AcpSessionSetup::new(Some(native),Some("Lifecycle fixture".into()))?.with_session_authority_guard(move||authority.authorized()).with_lifecycle_renewal(move||renewal.renew_ordinary_attempt()))?;
    let id=client.new_session()?;assert_eq!(client.prompt(&id,"first")?.stop_reason,"end_turn");assert!(client.lifecycle_completed());assert!(client.prompt(&id,"not renewed").is_err());
    client.renew_lifecycle_turn()?;assert!(!client.lifecycle_completed());assert_eq!(lease.archived_attempts()?.len(),1);assert_ne!(lease.current_binding()?,binding());
    assert_eq!(client.prompt(&id,"second")?.stop_reason,"end_turn");assert!(lease.snapshot()?.completion.unwrap().claimed_ready());assert!(client.lifecycle_completed());Ok(())
}
