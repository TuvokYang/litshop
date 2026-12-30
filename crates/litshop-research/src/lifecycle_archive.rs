//! Device-local owner-only lifecycle receipts. A retained record is inert data,
//! never a grant or a resumable provider session. Exclusive per-attempt file
//! locks prevent recovery from racing a live callback; atomic snapshots retain
//! the complete append-only event prefix and are fsynced before a tool reply.
use crate::lifecycle_tools::{LifecycleBinding,LifecycleEvent,LifecycleSnapshot};
use anyhow::{ensure,Context,Result};
use litshop_plugins::lifecycle_wire::{self,OwnerAnswer};
use std::{collections::BTreeSet,fs::{self,File,OpenOptions,TryLockError},io::{Read,Write},path::{Path,PathBuf}};
const MAX_BYTES:u64=2*1024*1024;
const MAX_ATTEMPTS:usize=512;
fn uuid(s:&str)->bool{uuid::Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s)}
fn private_dir(path:&Path)->Result<()>{
    match fs::symlink_metadata(path){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{let mut b=fs::DirBuilder::new();#[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}match b.create(path){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}},
        Err(e)=>return Err(e.into()),Ok(_)=>{},
    }
    let m=fs::symlink_metadata(path)?;ensure!(m.is_dir()&&!m.file_type().is_symlink(),"lifecycle directory is not ordinary");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0,"lifecycle directory is not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"lifecycle directory reparse point denied");}
    Ok(())
}
fn ordinary(path:&Path)->Result<fs::Metadata>{let m=fs::symlink_metadata(path)?;ensure!(m.is_file()&&!m.file_type().is_symlink(),"invalid lifecycle record");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0&&m.nlink()==1,"lifecycle file is not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"lifecycle file reparse point denied");}
    Ok(m)
}
fn opts()->OpenOptions{let mut o=OpenOptions::new();o.read(true).write(true);#[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;o.mode(0o600);#[cfg(target_os="linux")]o.custom_flags(libc::O_NOFOLLOW);}o}
fn validate(s:&LifecycleSnapshot)->Result<()>{
    ensure!(s.binding.valid()&&s.binding.task.is_none()&&uuid(&s.binding.attempt)&&s.events.len()<=128,"invalid ordinary lifecycle snapshot");
    let mut completion=None;let mut pending:Option<(&str,&lifecycle_wire::QuestionRequest,bool)>=None;let mut ids=BTreeSet::new();
    for e in &s.events{ensure!(completion.is_none(),"event after terminal report");match e{
        LifecycleEvent::Descriptor{..}=>anyhow::bail!("Ordinary archive cannot carry task descriptor"),
        LifecycleEvent::Phase{report}=>{ensure!(pending.is_none(),"phase during unanswered question");lifecycle_wire::parse("phase_report",&serde_json::to_value(report)?)?;},
        LifecycleEvent::Question{review_id,request}=>{ensure!(pending.is_none()&&uuid(review_id)&&ids.insert(review_id),"invalid question identity");lifecycle_wire::parse("ask_question",&serde_json::to_value(request)?)?;pending=Some((review_id,request,false));},
        LifecycleEvent::QuestionInterrupted{review_id}=>{let (id,q,interrupted)=pending.context("unexpected interruption")?;ensure!(id==review_id&&!interrupted,"invalid question interruption");pending=Some((id,q,true));},
        LifecycleEvent::Answer{review_id,answer}=>{let (id,q,_)=pending.take().context("answer without question")?;ensure!(id==review_id,"answer identity changed");answer.validate(q)?;},
        LifecycleEvent::QuestionDenied{review_id}=>{let (id,_,_)=pending.take().context("denial without question")?;ensure!(id==review_id,"denial identity changed");},
        LifecycleEvent::Completion{report}=>{ensure!(pending.is_none()&&!report.checklist.is_empty(),"invalid terminal report");lifecycle_wire::parse("complete",&serde_json::to_value(report)?)?;completion=Some(report);}
    }}
    ensure!(completion==s.completion.as_ref()&&pending.map(|(id,_,_)|id)==s.pending_question.as_deref(),"lifecycle projection mismatch");
    ensure!(serde_json::to_vec(s)?.len() as u64<=MAX_BYTES,"lifecycle receipt budget exceeded");Ok(())
}
fn read(path:&Path)->Result<LifecycleSnapshot>{let m=ordinary(path)?;ensure!(m.len()<=MAX_BYTES,"lifecycle record too large");let mut bytes=Vec::new();opts().open(path)?.take(MAX_BYTES+1).read_to_end(&mut bytes)?;ensure!(bytes.len() as u64<=MAX_BYTES,"lifecycle record too large");let s=serde_json::from_slice(&bytes)?;validate(&s)?;Ok(s)}
fn publish(path:&Path,s:&LifecycleSnapshot,new:bool)->Result<()>{validate(s)?;let parent=path.parent().context("lifecycle parent missing")?;let mut f=tempfile::NamedTempFile::new_in(parent)?;serde_json::to_writer(f.as_file_mut(),s)?;f.as_file_mut().flush()?;f.as_file_mut().sync_all()?;
    if new{f.persist_noclobber(path).map_err(|_|anyhow::anyhow!("lifecycle publication collision"))?;}else{ordinary(path)?;f.persist(path).map_err(|_|anyhow::anyhow!("lifecycle publication failed"))?;}
    #[cfg(unix)]File::open(parent)?.sync_all()?;
    Ok(())
}
#[derive(Clone,Debug)]pub struct LifecycleArchive{root:PathBuf}
pub(crate) struct AttemptJournal{path:PathBuf,_lock:File,last:LifecycleSnapshot}
impl AttemptJournal{pub(crate) fn persist(&mut self,next:LifecycleSnapshot)->Result<()>{
    ensure!(next.binding==self.last.binding&&next.events.starts_with(&self.last.events)&&next.events.len()>=self.last.events.len()&&(!self.last.revoked||next.revoked)&&read(&self.path)?==self.last,"lifecycle journal changed");publish(&self.path,&next,false)?;self.last=next;Ok(())
}}
#[derive(Clone,Debug,PartialEq,Eq)]pub struct RetainedAttempt{pub binding:LifecycleBinding,pub event_count:usize,pub outcome:Option<lifecycle_wire::CompletionOutcome>,pub question_pending:bool}
#[derive(Clone,Debug,PartialEq,Eq)]pub struct RetainedQuestion{pub binding:LifecycleBinding,pub review_id:String,pub request:lifecycle_wire::QuestionRequest}
impl LifecycleArchive{
    pub fn open(root:&Path)->Result<Self>{ensure!(root.is_absolute(),"lifecycle archive root must be absolute");private_dir(root)?;Ok(Self{root:root.to_owned()})}
    /// Uses only device-local settings path, never a literature/workspace path.
    pub fn device_default()->Result<Self>{let path=litshop_plugins::agent_profiles::default_registry_path()?;let base=path.parent().context("device configuration directory unavailable")?;fs::create_dir_all(base)?;Self::open(&base.join("research-lifecycle"))}
    pub fn device_existing()->Result<Option<Self>>{let path=litshop_plugins::agent_profiles::default_registry_path()?;let root=path.parent().context("device configuration directory unavailable")?.join("research-lifecycle");match fs::symlink_metadata(&root){Ok(_)=>Ok(Some(Self::open(&root)?)),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into())}}
    fn path(&self,id:&str)->Result<PathBuf>{ensure!(uuid(id),"invalid lifecycle attempt identity");Ok(self.root.join(format!("{id}.json")))}
    fn lock(&self,id:&str,new:bool)->Result<Option<File>>{
        ensure!(uuid(id),"invalid lifecycle attempt identity");let path=self.root.join(format!("{id}.lock"));
        let file=if new{opts().create_new(true).open(&path)?}else{ordinary(&path)?;opts().open(&path)?};ordinary(&path)?;
        match file.try_lock(){Ok(())=>Ok(Some(file)),Err(TryLockError::WouldBlock)=>Ok(None),Err(TryLockError::Error(e))=>Err(e.into())}
    }
    fn ids(&self)->Result<Vec<String>>{let mut ids=Vec::new();for e in fs::read_dir(&self.root)?{let e=e?;let n=e.file_name();let Some(n)=n.to_str()else{continue};if let Some(id)=n.strip_suffix(".json"){if uuid(id){ids.push(id.to_owned());ensure!(ids.len()<=MAX_ATTEMPTS,"lifecycle archive limit reached");}}}ids.sort();Ok(ids)}
    pub(crate) fn begin(&self,binding:LifecycleBinding)->Result<AttemptJournal>{ensure!(self.ids()?.len()<MAX_ATTEMPTS,"lifecycle archive limit reached");let path=self.path(&binding.attempt)?;let lock=self.lock(&binding.attempt,true)?.context("lifecycle attempt already owned")?;let last=LifecycleSnapshot{binding,events:vec![],completion:None,pending_question:None,revoked:false};publish(&path,&last,true)?;Ok(AttemptJournal{path,_lock:lock,last})}
    fn retained(&self,id:&str)->Result<Option<AttemptJournal>>{let path=self.path(id)?;let Some(lock)=self.lock(id,false)?else{return Ok(None)};let last=read(&path)?;ensure!(last.binding.attempt==id,"lifecycle file identity changed");Ok(Some(AttemptJournal{path,_lock:lock,last}))}
    /// Retains all exact historical receipts. Busy attempts are deliberately
    /// absent; no recovery may operate on a currently executing callback.
    pub fn retained_snapshots(&self)->Result<Vec<LifecycleSnapshot>>{let mut s=Vec::new();let mut bytes=0usize;for id in self.ids()?{if let Some(j)=self.retained(&id)?{bytes=bytes.saturating_add(serde_json::to_vec(&j.last)?.len());ensure!(bytes<=32*1024*1024,"retained receipt view budget exceeded");s.push(j.last.clone());}}Ok(s)}
    pub fn retained_attempts(&self)->Result<Vec<RetainedAttempt>>{let mut out=Vec::new();for id in self.ids()?{if let Some(j)=self.retained(&id)?{if !j.last.events.is_empty(){let modified=ordinary(&j.path)?.modified().ok();out.push((modified,RetainedAttempt{binding:j.last.binding,event_count:j.last.events.len(),outcome:j.last.completion.map(|c|c.outcome),question_pending:j.last.pending_question.is_some()}));}}}out.sort_by(|a,b|b.0.cmp(&a.0));Ok(out.into_iter().map(|(_,v)|v).collect())}
    pub fn inspect(&self,binding:&LifecycleBinding)->Result<LifecycleSnapshot>{let j=self.retained(&binding.attempt)?.context("attempt is live")?;ensure!(j.last.binding==*binding,"retained attempt identity changed");Ok(j.last)}
    pub fn pending_questions(&self)->Result<Vec<RetainedQuestion>>{let mut out=Vec::new();for attempt in self.ids()?{if let Some(j)=self.retained(&attempt)?{let s=j.last;if let Some(id)=s.pending_question{let request=s.events.iter().find_map(|e|match e{LifecycleEvent::Question{review_id,request} if review_id==&id=>Some(request.clone()),_=>None}).context("retained question missing")?;out.push(RetainedQuestion{binding:s.binding,review_id:id,request});ensure!(out.len()<=128,"retained question view budget exceeded");}}}Ok(out)}
    /// Owner-only local resolution. On crash, insert interruption first. Never
    /// sends an answer to any provider or grants a replacement session.
    pub fn resolve(&self,expected:&RetainedQuestion,answer:Option<OwnerAnswer>)->Result<LifecycleSnapshot>{let mut j=self.retained(&expected.binding.attempt)?.context("attempt is live")?;let mut next=j.last.clone();ensure!(next.binding==expected.binding&&next.pending_question.as_deref()==Some(expected.review_id.as_str())&&next.events.iter().any(|e|matches!(e,LifecycleEvent::Question{review_id,request} if review_id==&expected.review_id&&request==&expected.request)),"stale retained question");
        if !matches!(next.events.last(),Some(LifecycleEvent::QuestionInterrupted{review_id}) if review_id==&expected.review_id){next.events.push(LifecycleEvent::QuestionInterrupted{review_id:expected.review_id.clone()});}
        if let Some(answer)=answer{answer.validate(&expected.request)?;next.events.push(LifecycleEvent::Answer{review_id:expected.review_id.clone(),answer});}else{next.events.push(LifecycleEvent::QuestionDenied{review_id:expected.review_id.clone()});}
        next.pending_question=None;next.revoked=true;j.persist(next.clone())?;Ok(next)
    }
}

#[cfg(test)]mod tests{use super::*;use crate::lifecycle_tools::LifecycleLease;use serde_json::json;#[test]fn durable_receipts_before_release_and_reopen()->Result<()>{
    let tmp=tempfile::tempdir()?;let archive=LifecycleArchive::open(&tmp.path().join("receipts"))?;
    let binding=LifecycleBinding::ordinary("conversation".into(),None);let names=lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect();let a=archive.clone();let id=binding.attempt.clone();
    let lease=LifecycleLease::new_durable(binding.clone(),&names,archive.clone(),move|review,_|{assert!(a.pending_questions()?.is_empty(),"live lock excludes recovery");let s=read(&a.path(&id)?)?;assert_eq!(s.pending_question.as_deref(),Some(review.review_id.as_str()));Ok(Some(OwnerAnswer::Option{id:"b".into()}))})?;
    let question=json!({"question":"literal","options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]});
    assert!(lease.call("ask_question",&question,&||true)?.get("owner_answer").is_some());
    let report=json!({"outcome":"blocked","report":"not verified","checklist":[{"item":"TODO","done":false}],"dependencies":[]});assert_eq!(lease.call("complete",&report,&||true)?["success_verified"],false);assert!(archive.retained_snapshots()?.is_empty());
    lease.renew_ordinary_attempt()?;let retained=archive.retained_snapshots()?;assert_eq!(retained.len(),1);assert_eq!(retained[0].binding,binding);assert!(retained[0].completion.is_some());drop(lease);
    assert_eq!(archive.retained_snapshots()?.len(),2);Ok(())
}
#[test]fn interrupted_crash_exact_owner_resolution_never_replays()->Result<()>{
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("receipts");let archive=LifecycleArchive::open(&root)?;let binding=LifecycleBinding::ordinary("ordinary".into(),None);let mut journal=archive.begin(binding.clone())?;
    let q=lifecycle_wire::QuestionRequest{question:"retained question".into(),options:vec![lifecycle_wire::QuestionOption{id:"a".into(),label:"A".into()},lifecycle_wire::QuestionOption{id:"b".into(),label:"B".into()}]};let review_id=uuid::Uuid::new_v4().to_string();let mut s=journal.last.clone();s.pending_question=Some(review_id.clone());s.events.push(LifecycleEvent::Question{review_id:review_id.clone(),request:q.clone()});journal.persist(s)?;
    assert!(archive.pending_questions()?.is_empty());drop(journal);drop(archive);let archive=LifecycleArchive::open(&root)?;let questions=archive.pending_questions()?;assert_eq!(questions.len(),1);let expected=&questions[0];assert_eq!(expected.binding,binding);assert!(archive.resolve(expected,Some(OwnerAnswer::Option{id:"wrong".into()})).is_err());let mut stale=expected.clone();stale.request.question.push('!');assert!(archive.resolve(&stale,None).is_err());
    let s=archive.resolve(expected,Some(OwnerAnswer::Option{id:"a".into()}))?;assert!(s.revoked&&s.pending_question.is_none());assert_eq!(s.events.len(),3);assert!(matches!(&s.events[1],LifecycleEvent::QuestionInterrupted{review_id:id} if id==&review_id));assert!(archive.resolve(expected,None).is_err());assert!(archive.pending_questions()?.is_empty());Ok(())
}
#[cfg(target_os="linux")]
#[test]fn abrupt_process_exit_leaves_exact_pending_question()->Result<()>{
    let tmp=tempfile::tempdir()?;let root=tmp.path().join("receipts");let archive=LifecycleArchive::open(&root)?;
    let status=std::process::Command::new(std::env::current_exe()?).args(["--exact","lifecycle_archive::tests::crash_peer","--nocapture"]).env("LITSHOP_TEST_LIFECYCLE_CRASH_ROOT",&root).status()?;assert_eq!(status.code(),Some(73));
    let p=archive.pending_questions()?;assert_eq!(p.len(),1);assert_eq!(p[0].request.question,"crash after durable question");let s=archive.resolve(&p[0],None)?;assert!(s.revoked&&s.pending_question.is_none());assert!(matches!(s.events[1],LifecycleEvent::QuestionInterrupted{..}));Ok(())
}
#[cfg(target_os="linux")]
#[test]fn crash_peer()->Result<()>{let Some(root)=std::env::var_os("LITSHOP_TEST_LIFECYCLE_CRASH_ROOT")else{return Ok(())};let archive=LifecycleArchive::open(&PathBuf::from(root))?;let binding=LifecycleBinding::ordinary("abrupt".into(),None);let names=lifecycle_wire::TOOLS.iter().map(|n|n.to_string()).collect();let lease=LifecycleLease::new_durable(binding,&names,archive,|_,_|std::process::exit(73))?;let q=json!({"question":"crash after durable question","options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]});let _=lease.call("ask_question",&q,&||true);unreachable!()}
}
