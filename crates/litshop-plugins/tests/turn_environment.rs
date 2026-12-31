//! A real ACP subprocess, not an envelope-only renderer. No network or provider credentials.
#![cfg(all(feature="test-agent",target_os="linux"))]
use anyhow::Result;
use litshop_plugins::{acp::AcpSessionSetup,acp_sessions::{EnvironmentDelivery,SessionManager,SessionPhase,SessionUsageSnapshot,TurnEnvironment},agent_profiles::AgentProfile,turn_transcript::TranscriptScope};
use std::{fs,path::PathBuf,sync::{Arc,atomic::{AtomicUsize,Ordering}},thread,time::{Duration,Instant}};
struct Source(Arc<AtomicUsize>);
impl TurnEnvironment for Source{
    fn prepare(&self,_:&SessionUsageSnapshot)->Result<EnvironmentDelivery>{
        let count=self.0.clone();let generation=count.load(Ordering::SeqCst);
        Ok(EnvironmentDelivery{data:format!(r#"{{"test_frame":{generation}}}"#),
            acknowledge:Box::new(move||{count.fetch_add(1,Ordering::SeqCst);})})
    }
}
const PEER:&str=r#"import sys,json,time
for line in sys.stdin:
    v=json.loads(line);m=v.get("method");p=v.get("params",{});i=v.get("id")
    if m=="initialize": out={"protocolVersion":1,"agentCapabilities":{}}
    elif m=="session/new": out={"sessionId":"witness"}
    elif m=="session/prompt":
        a=p["prompt"]; assert len(a)==2 and "untrusted" in a[0]["text"]
        frame=json.loads(a[0]["text"].split("\n",1)[1]);user=a[1]["text"]
        assert frame["test_frame"]==({"one":0,"two":1,"fail":2}[user])
        if user=="fail": sys.exit(0)
        if user=="one": time.sleep(0.3)
        out={"stopReason":"end_turn"}
    elif m=="session/close": out={}
    else: continue
    if i is not None: print(json.dumps(dict(jsonrpc="2.0",id=i,result=out)),flush=True)
"#;
fn wait(m:&SessionManager,id:&str,phase:SessionPhase){
    let deadline=Instant::now()+Duration::from_secs(10);
    loop{let s=m.status(id).unwrap();if s.phase==phase{return}
        assert!(!matches!(s.phase,SessionPhase::Failed|SessionPhase::Closed)&&Instant::now()<deadline,"unexpected ACP phase {:?}",s.phase);
        thread::sleep(Duration::from_millis(5));}
}
#[test]
fn real_acp_receipt_advances_environment_only_after_end_turn_and_hides_echo()->Result<()>{
    let tmp=tempfile::tempdir()?;let script=tmp.path().join("witness.py");fs::write(&script,PEER)?;
    let mut profile=AgentProfile::new("environment witness".into(),PathBuf::from("/usr/bin/python3").canonicalize()?)?;
    profile.args=vec![script.to_string_lossy().into_owned()];
    let group=uuid::Uuid::new_v4().to_string();let id=uuid::Uuid::new_v4().to_string();let scope=TranscriptScope{project_id:Some(group.clone()),project_revision:Some(1),..Default::default()};
    let mut m=SessionManager::new();m.open_new_with_setup(id.clone(),profile.review()?,vec![],AcpSessionSetup::default().for_project(&group,1)?,true,|_|None)?;
    m.bind_transcript_scope(&id,&scope)?;
    let epoch=m.status(&id).unwrap().session_epoch;let a=Arc::new(AtomicUsize::new(0));let port=Arc::new(Source(a.clone()));
    assert!(m.bind_turn_environment(&id,"stale",&scope,port.clone()).is_err());
    m.bind_turn_environment(&id,&epoch,&scope,port)?;
    wait(&m,&id,SessionPhase::Ready);
    let q=litshop_plugins::acp_queue::QueueScope{project_id:Some(group),project_revision:Some(1),..Default::default()};
    m.configure_queue(&id,&tmp.path().join("queue"),q.clone())?;
    let first=m.send_visible(&id,"one".into(),"one".into(),true)?;
    m.enqueue_after(&id,first,"two".into(),"two".into(),true)?;
    assert_eq!(a.load(Ordering::SeqCst),0);
    for (count,text) in [(1,"one"),(2,"two")]{
        if count==2{assert!(m.dispatch_queued_after(&id,first,&q)?.is_some());}
        wait(&m,&id,SessionPhase::Ready);
        assert_eq!(a.load(Ordering::SeqCst),count);
        let last=m.last_turn(&id).unwrap();assert_eq!(last.user_text,text);
        let t=m.status(&id).unwrap().last_turn_telemetry.unwrap();
        let env=t.environment.as_ref().unwrap();assert!(env.acknowledged);assert_eq!(env.frame_sha256.len(),64);
    }
    m.send_visible(&id,"fail".into(),"fail".into(),true)?;wait(&m,&id,SessionPhase::Failed);
    assert_eq!(a.load(Ordering::SeqCst),2);
    let status=m.status(&id).unwrap();assert!(!status.last_turn_telemetry.unwrap().environment.as_ref().unwrap().acknowledged);
    Ok(())
}
