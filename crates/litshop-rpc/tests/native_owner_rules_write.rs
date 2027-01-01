//! Actual private litshopd stdio authoring through the selected owner, the
//! sole stdin pump and the existing SQLite domain. No browser/provider.
#![cfg(unix)]
use anyhow::{ensure,Context,Result};
use litshop_rpc::{application_request::Method,application_response::Result as Reply,frame::Direction,host_request::Method as HostMethod,host_response::Result as HostReply,*};
use litshop_research::{owner_rule_policy::OwnerRuleEditReview,study_project::StudyProject,study_scheduler::{StudyStore,TaskSpec}};
use litshop_plugins::execution_result_guard::ResultGuard;
use prost::Message;
use sha2::{Digest,Sha256};
use std::{path::{Path,PathBuf},process::{Child,ChildStdin,ChildStdout,Command,Stdio},io::{BufRead,BufReader,Write}};
use uuid::Uuid;

fn digest(v:&impl Message)->String{format!("{:x}",Sha256::digest(v.encode_to_vec()))}
fn old_digest(rules:&[String])->String{digest(&NativeOwnerRulesDigest{rules:rules.to_vec()})}
struct Fixture{_temp:tempfile::TempDir,root:PathBuf,lib:PathBuf,config:PathBuf}
impl Fixture{
    fn new()->Result<Self>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?;
        let lib=root.join("library");drop(litshop_core::Library::open(&lib)?);
        let config=root.join("config/litshop");std::fs::create_dir_all(&config)?;
        for d in ["home","cache","data","tmp"]{std::fs::create_dir(root.join(d))?;}
        Ok(Self{_temp:temp,root,lib,config})
    }
    fn command(&self)->Command{
        let mut c=Command::new(env!("CARGO_BIN_EXE_litshopd"));
        c.arg("--library").arg(&self.lib).env_clear().env("HOME",self.root.join("home"))
            .env("XDG_CONFIG_HOME",self.root.join("config")).env("XDG_CACHE_HOME",self.root.join("cache"))
            .env("XDG_DATA_HOME",self.root.join("data")).env("TMPDIR",self.root.join("tmp"));
        c
    }
    fn global(&self,pumped:bool)->Result<Peer>{
        let mut c=self.command();c.arg("--agent-settings-root").arg(&self.config);
        if pumped{c.args(["--native-owner-rules-writes","allow"]);}
        Peer::start(c)
    }
    fn research(&self,project:&StudyProject)->Result<Peer>{
        let snap=project.snapshot()?;let mut c=self.command();
        c.arg("--native-research-root").arg(project.root()).arg("--native-research-config-root").arg(&self.config)
            .arg("--native-research-project-id").arg(snap.id).arg("--native-research-project-generation").arg(snap.generation.to_string())
            .args(["--native-owner-rules-writes","allow"]);
        Peer::start(c)
    }
    fn db(&self)->PathBuf{self.config.join("study-owner-rules.sqlite3")}
}
struct Peer{child:Child,input:Option<ChildStdin>,output:ChildStdout,next:u64,last_reverse:u64}
impl Drop for Peer{
    fn drop(&mut self){
        // Synthetic test cleanup only, never production recovery.
        self.input.take();if self.child.try_wait().ok().flatten().is_none(){let _=self.child.kill();let _=self.child.wait();}
    }
}
impl Peer{
    fn start(mut c:Command)->Result<Self>{
        let mut child=c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input=child.stdin.take().context("missing fixture input")?;let output=child.stdout.take().context("missing fixture output")?;
        Ok(Self{child,input:Some(input),output,next:1,last_reverse:0})
    }
    fn send(&mut self,method:Method)->Result<u64>{
        let id=self.next;self.next+=1;
        write_frame(self.input.as_mut().context("fixture input closed")?,&Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))})?;
        Ok(id)
    }
    fn response(&mut self,id:u64)->Result<Reply>{
        let frame=read_frame(&mut self.output)?.context("missing fixture response")?;
        let Some(Direction::ApplicationResponse(r))=frame.direction else{anyhow::bail!("Unexpected response direction")};
        ensure!(r.request_id==id,"Wrong application response ID");r.result.context("missing application result")
    }
    fn call(&mut self,m:Method)->Result<Reply>{let id=self.send(m)?;self.response(id)}
    fn init(&mut self,research:bool,cancels:bool)->Result<Capabilities>{
        let Reply::Capabilities(c)=self.call(Method::Initialize(Initialize{protocol_version:1,client_name:"native Rules controlled host".into(),
            host:Some(HostCapabilities{agent_settings_owner:!research,native_research_review:research,native_owner_rules_read:true,
                native_owner_rules_review:true,native_review_cancellation:cancels,..Default::default()})}))? else{anyhow::bail!("missing native owner capabilities")};
        Ok(c)
    }
    fn read(&mut self,scope:&NativeOwnerRuleScope)->Result<NativeOwnerRulesView>{
        let Reply::NativeOwnerRulesView(v)=self.call(Method::NativeOwnerRulesRead(NativeOwnerRulesRead{scope:Some(scope.clone())}))?else{anyhow::bail!("Missing native Rules read")};
        assert_eq!(v.scope.as_ref(),Some(scope));Ok(v)
    }
    fn open(&mut self,scope:&NativeOwnerRuleScope)->Result<NativeOwnerRulesEditView>{
        let current=self.read(scope)?;
        let Reply::NativeOwnerRulesEditView(v)=self.call(Method::NativeOwnerRulesOpenEdit(NativeOwnerRulesOpenEdit{
            scope:Some(scope.clone()),saved_revision:current.saved_revision,old_rules_sha256:old_digest(&current.rules)}))?else{anyhow::bail!("Missing exact native Rules edit view")};
        assert_eq!(v.scope.as_ref(),Some(scope));assert_eq!(v.saved_revision,current.saved_revision);
        assert_eq!(v.old_rules,current.rules);assert_eq!(v.old_rules_sha256,old_digest(&v.old_rules));assert!(!v.edit_view_id.is_empty());Ok(v)
    }
    fn commit_request(view:&NativeOwnerRulesEditView,next:Vec<String>)->NativeOwnerRulesCommitEdit{
        NativeOwnerRulesCommitEdit{scope:view.scope.clone(),edit_view_id:view.edit_view_id.clone(),saved_revision:view.saved_revision,
            old_rules_sha256:view.old_rules_sha256.clone(),next_rules:next}
    }
    fn begin(&mut self,req:NativeOwnerRulesCommitEdit)->Result<(u64,NativeReviewCancellationKey)>{
        let id=self.send(Method::NativeOwnerRulesCommitEdit(req.clone()))?;
        let f=read_frame(&mut self.output)?.context("missing actual native reverse review")?;
        let Some(Direction::HostRequest(h))=f.direction else{anyhow::bail!("expected actual native reverse review")};
        let Some(HostMethod::ReviewNativeOwnerRules(review))=h.method else{anyhow::bail!("wrong native review")};
        assert!(h.request_id>self.last_reverse);self.last_reverse=h.request_id;
        assert_eq!(review.application_request_id,id);assert_eq!(review.reverse_request_id,h.request_id);assert_eq!(review.request,Some(req.clone()));
        let view=review.view.as_ref().context("missing held original Rules view")?;
        assert_eq!(view.scope,req.scope);assert_eq!(view.edit_view_id,req.edit_view_id);
        assert_eq!(view.saved_revision,req.saved_revision);assert_eq!(old_digest(&view.old_rules),req.old_rules_sha256);
        assert_eq!(review.request_sha256,digest(&req));
        let mut unsigned=review.clone();unsigned.review_sha256.clear();assert_eq!(review.review_sha256,digest(&unsigned));
        let key=NativeReviewCancellationKey{owner_session:req.scope.unwrap().owner_session,operation_kind:NativeReviewOperationKind::OwnerRulesEdit as i32,
            application_request_id:id,reverse_request_id:h.request_id,review_id:review.review_id,request_sha256:review.request_sha256,
            review_sha256:review.review_sha256,edit_view_id:req.edit_view_id};
        Ok((id,key))
    }
    fn decide(&mut self,key:&NativeReviewCancellationKey,approved:bool)->Result<()>{
        write_frame(self.input.as_mut().context("fixture input closed")?,&Frame{direction:Some(Direction::HostResponse(HostResponse{
            request_id:key.reverse_request_id,result:Some(HostReply::NativeOwnerRulesDecision(NativeOwnerRulesDecision{key:Some(key.clone()),approved}))}))})
    }
    fn cancel(&mut self,key:&NativeReviewCancellationKey)->Result<u64>{self.send(Method::CancelNativeReview(CancelNativeReview{key:Some(key.clone())}))}
    fn outcome(&mut self,id:u64,key:&NativeReviewCancellationKey,expected:NativeOwnerRulesCommitOutcome)->Result<NativeOwnerRulesCommitResult>{
        let Reply::NativeOwnerRulesCommitResult(r)=self.response(id)?else{anyhow::bail!("Missing typed Rules commit result")};
        assert_eq!(r.key.as_ref(),Some(key));assert_eq!(r.outcome,expected as i32);Ok(r)
    }
    fn cancelled(&mut self,id:u64,key:&NativeReviewCancellationKey,expected:NativeReviewCancelDisposition)->Result<()>{
        let Reply::NativeReviewCancelResult(r)=self.response(id)?else{anyhow::bail!("Missing separate cancellation response")};
        assert_eq!(r.key.as_ref(),Some(key));assert_eq!(r.disposition,expected as i32);Ok(())
    }
    fn eof(&mut self){self.input.take();}
    fn stop(&mut self,success:bool)->Result<()>{
        self.eof();ensure!(read_frame(&mut self.output)?.is_none(),"Unexpected extra native response");
        assert_eq!(self.child.wait()?.success(),success);Ok(())
    }
}
fn global_scope(c:&Capabilities)->NativeOwnerRuleScope{
    NativeOwnerRuleScope{owner_session:c.agent_settings_session.clone(),level:NativeOwnerRuleLevel::Global as i32,..Default::default()}
}
#[test]
fn actual_native_rules_authoring_global_exact_review_clear_cancel_and_replay()->Result<()>{
    use NativeOwnerRulesCommitOutcome as O;
    use NativeReviewCancelDisposition as C;
    let f=Fixture::new()?;
    assert!(!f.db().exists());
    let mut peer=f.global(true)?;let c=peer.init(false,true)?;
    assert!(c.native_owner_rules_read&&c.native_owner_rules_write&&c.native_review_cancellation&&!c.native_research_owner&&!c.mutation&&!c.agent_role_review);
    let scope=global_scope(&c);
    let mut foreign=scope.clone();foreign.owner_session=Uuid::new_v4().to_string();
    assert!(matches!(peer.call(Method::NativeOwnerRulesOpenEdit(NativeOwnerRulesOpenEdit{
        scope:Some(foreign),saved_revision:0,old_rules_sha256:old_digest(&[])}))?,Reply::Error(_)));
    let v=peer.open(&scope)?;let req=Peer::commit_request(&v,vec!["Review original evidence".into()]);
    let (id,key)=peer.begin(req.clone())?;assert!(!f.db().exists());
    peer.decide(&key,false)?;
    assert_eq!(peer.outcome(id,&key,O::BeforeCommit)?.cancelled,Some(false));assert!(!f.db().exists());
    assert!(matches!(peer.call(Method::NativeOwnerRulesCommitEdit(req))?,Reply::Error(_)));
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Forged decision".into()]))?;
    let mut forged=key.clone();forged.review_sha256="0".repeat(64);peer.decide(&forged,true)?;
    assert_eq!(peer.outcome(id,&key,O::BeforeCommit)?.cancelled,Some(false));assert!(!f.db().exists());
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Cancelled draft".into()]))?;
    let cancel=peer.cancel(&key)?;
    assert_eq!(peer.outcome(id,&key,O::BeforeCommit)?.cancelled,Some(true));
    peer.cancelled(cancel,&key,C::AcceptedBeforeCommit)?;assert!(!f.db().exists());
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Review original evidence".into()]))?;
    let mut wrong=key.clone();wrong.review_id=Uuid::new_v4().to_string();
    let cancel=peer.cancel(&wrong)?;peer.decide(&key,true)?;
    assert_eq!(peer.outcome(id,&key,O::Committed)?.revision,Some(1));peer.cancelled(cancel,&wrong,C::NotAvailable)?;
    let saved=peer.read(&scope)?;assert_eq!(saved.saved_revision,1);assert_eq!(saved.rules,vec!["Review original evidence"]);
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec![]))?;
    peer.decide(&key,true)?;assert_eq!(peer.outcome(id,&key,O::Committed)?.revision,Some(2));
    let late=peer.cancel(&key)?;peer.cancelled(late,&key,C::TooLate)?;
    let saved=peer.read(&scope)?;assert_eq!(saved.saved_revision,2);assert!(saved.rules.is_empty());
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec![]))?;
    peer.decide(&key,true)?;assert_eq!(peer.outcome(id,&key,O::Unchanged)?.revision,Some(2));
    peer.stop(true)?;
    let record=OwnerRuleEditReview::prepare_global(&f.config.join("agent-profiles.json"),vec![],&ResultGuard::default())?;
    assert_eq!(record.expected_revision(),2);assert!(record.current_rules().is_empty());
    Ok(())
}
#[test]
fn actual_native_rules_direct_or_forged_startup_stays_read_only()->Result<()>{
    let f=Fixture::new()?;
    let mut direct=f.global(false)?;let c=direct.init(false,true)?;
    assert!(c.native_owner_rules_read&&!c.native_owner_rules_write&&!c.native_review_cancellation);
    let scope=global_scope(&c);
    assert!(matches!(direct.call(Method::NativeOwnerRulesOpenEdit(NativeOwnerRulesOpenEdit{
        scope:Some(scope),saved_revision:0,old_rules_sha256:old_digest(&[])}))?,Reply::Error(_)));
    direct.stop(true)?;assert!(!f.db().exists());
    let mut no_cap=f.global(true)?;
    no_cap.send(Method::Initialize(Initialize{protocol_version:1,client_name:"missing cancellation".into(),
        host:Some(HostCapabilities{agent_settings_owner:true,native_owner_rules_read:true,native_owner_rules_review:true,..Default::default()})}))?;
    // Keep stdin open until the initialization is actually refused. Do not
    // race a clean EOF before the reader has delivered the startup request.
    assert!(read_frame(&mut no_cap.output)?.is_none());
    no_cap.eof();assert!(!no_cap.child.wait()?.success());assert!(!f.db().exists());Ok(())
}
#[test]
fn actual_native_rules_research_task_scope_uses_same_sole_runner()->Result<()>{
    use NativeOwnerRulesCommitOutcome as O;
    let f=Fixture::new()?;
    let project=StudyProject::create(&f.root.join("studies"),&f.lib,"Rules project fixture","")?;
    let snap=project.snapshot()?;let control=project.root().join("schedule");std::fs::create_dir(&control)?;
    let mut store=StudyStore::create(&control,"Rules fixture","")?;
    let task=store.add_task(TaskSpec{title:"Task one".into(),prompt:"Review evidence".into(),dependencies:vec![],parent_id:None,prompt_config:None})?;
    let rev=store.snapshot()?.tasks[0].revision;drop(store);
    let mut peer=f.research(&project)?;let c=peer.init(true,true)?;
    assert!(c.native_owner_rules_write&&c.native_review_cancellation&&c.native_research_owner&&!c.agent_settings_owner);
    assert!(StudyStore::open(&control).is_err(),"actual native owner retains the sole scheduler");
    let research=NativeOwnerRuleScope{owner_session:c.native_research_session.clone(),level:NativeOwnerRuleLevel::Research as i32,
        project_id:Some(snap.id.clone()),project_generation:Some(snap.generation),task_id:None,task_revision:None};
    let scope=NativeOwnerRuleScope{level:NativeOwnerRuleLevel::Task as i32,task_id:Some(task.clone()),task_revision:Some(rev),..research.clone()};
    let stale=NativeOwnerRuleScope{task_revision:Some(rev+1),..scope.clone()};
    assert!(matches!(peer.call(Method::NativeOwnerRulesOpenEdit(NativeOwnerRulesOpenEdit{
        scope:Some(stale),saved_revision:0,old_rules_sha256:old_digest(&[])}))?,Reply::Error(_)));
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Task restricted rule".into()]))?;
    peer.decide(&key,true)?;assert_eq!(peer.outcome(id,&key,O::Committed)?.revision,Some(1));
    assert!(peer.read(&research)?.rules.is_empty());
    let v=peer.open(&research)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Research rule".into()]))?;
    peer.decide(&key,true)?;assert_eq!(peer.outcome(id,&key,O::Committed)?.revision,Some(1));
    assert_eq!(peer.read(&scope)?.rules,vec!["Task restricted rule"]);
    peer.stop(true)?;let store=StudyStore::open(&control)?;assert_eq!(store.snapshot()?.tasks[0].revision,rev);
    assert!(store.coordinator_progress()?.is_none());Ok(())
}
#[test]
fn actual_native_rules_positive_reverse_eof_cannot_commit_while_sqlite_writer_held()->Result<()>{
    use NativeOwnerRulesCommitOutcome as O;
    let f=Fixture::new()?;
    let guard=ResultGuard::default();
    OwnerRuleEditReview::prepare_global(&f.config.join("agent-profiles.json"),vec!["Original rule".into()],&guard)?.approve_global(true,&guard)?;
    let mut peer=f.global(true)?;let caps=peer.init(false,true)?;let scope=global_scope(&caps);
    let v=peer.open(&scope)?;let (id,key)=peer.begin(Peer::commit_request(&v,vec!["Must not replace under EOF".into()]))?;
    // Actual disposable rollback-journal writer holds BEGIN IMMEDIATE until
    // the daemon returns the original result. This tests real half-close
    // around approved but unavailable row admission; it does not claim the
    // daemon had already executed UPDATE at the instant of observed EOF.
    let mut held=Command::new("/usr/bin/python3").arg("-c").arg(
        "import sqlite3,sys\nc=sqlite3.connect(sys.argv[1]); c.execute('BEGIN IMMEDIATE'); print('HELD',flush=True); sys.stdin.read(1); c.rollback()")
        .arg(f.db()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut held_input=held.stdin.take().context("missing lock fixture input")?;
    let mut held_out=BufReader::new(held.stdout.take().context("missing lock fixture output")?);
    let mut ready=String::new();held_out.read_line(&mut ready)?;assert_eq!(ready.trim(),"HELD");
    peer.decide(&key,true)?;peer.eof();
    let result=peer.outcome(id,&key,O::BeforeCommit);
    held_input.write_all(b"x")?;drop(held_input);assert!(held.wait()?.success());
    assert_eq!(result?.cancelled,Some(true));peer.stop(true)?;
    let current=OwnerRuleEditReview::prepare_global(&f.config.join("agent-profiles.json"),vec![],&guard)?;
    assert_eq!(current.expected_revision(),1);assert_eq!(current.current_rules(),&["Original rule".to_owned()]);Ok(())
}

fn varint(mut value:u64,buf:&mut Vec<u8>){while value>=128{buf.push((value as u8&0x7f)|0x80);value>>=7;}buf.push(value as u8);}
fn field(tag:u64,bytes:&[u8],out:&mut Vec<u8>){varint(tag*8+2,out);varint(bytes.len() as u64,out);out.extend_from_slice(bytes);}
fn duplicate_cancel_frame(id:u64,key:&NativeReviewCancellationKey)->Vec<u8>{
    let mut cancel=vec![];let k=key.encode_to_vec();field(1,&k,&mut cancel);field(1,&k,&mut cancel);
    let mut request=vec![0x08];varint(id,&mut request);field(170,&cancel,&mut request);
    let mut frame=vec![];field(1,&request,&mut frame);
    let mut wire=(frame.len() as u32).to_be_bytes().to_vec();wire.extend_from_slice(&frame);wire
}
#[test]
fn actual_native_rules_duplicate_nested_cancel_identity_is_protocol_fault_without_write()->Result<()>{
    let f=Fixture::new()?;let mut peer=f.global(true)?;let c=peer.init(false,true)?;
    let scope=global_scope(&c);let v=peer.open(&scope)?;
    let (_id,key)=peer.begin(Peer::commit_request(&v,vec!["Never commit malformed control".into()]))?;
    let wire=duplicate_cancel_frame(peer.next,&key);
    // Prost alone would merge this repeated singular field to the genuine
    // key; the actual transport must reject the original ambiguous bytes.
    let decoded=Frame::decode(&wire[4..])?;
    let Some(Direction::ApplicationRequest(ApplicationRequest{method:Some(Method::CancelNativeReview(cancel)),..}))=decoded.direction
        else{anyhow::bail!("fixture did not decode to the forbidden merged key")};
    assert_eq!(cancel.key.as_ref(),Some(&key));
    assert!(read_frame(&mut wire.as_slice()).is_err());
    let input=peer.input.as_mut().context("missing native input")?;input.write_all(&wire)?;input.flush()?;
    assert!(read_frame(&mut peer.output)?.is_none());peer.eof();assert!(!peer.child.wait()?.success());
    assert!(!f.db().exists());Ok(())
}
