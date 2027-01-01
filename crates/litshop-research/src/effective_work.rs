//! Host-observed effective work, distinct from wall-clock task lifecycle and
//! ACP turn duration. Only a returned, explicitly instrumented execution span
//! is durable. No agent token counts, prompt latency, queue time, owner review,
//! or guessed idle/tool overlap is used as timing authority.
use crate::{study_project::StudyProject,study_scheduler::{StudyStore,StudyDashboard,StudyScheduleBinding,TaskStatus,TodoStatus,read_study_dashboard}};
use anyhow::{ensure,Context,Result};
use serde::{Serialize,Deserialize};
use sha2::{Digest,Sha256};
use std::{cell::RefCell,collections::{BTreeMap,BTreeSet},fs,io::{Read,Write},path::{Path,PathBuf},sync::{OnceLock,Arc,atomic::{AtomicBool,Ordering}},time::Instant};
use uuid::Uuid;

const DIR:&str="effective-work-v1";
const MAX_RECORD:usize=4096;
const MAX_RECORDS:usize=100_000;
const MAX_SCAN:u64=128*1024*1024;
const MAX_SPAN_NS:u64=24*60*60*1_000_000_000;
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s)}
fn hash(v:&[u8])->String{format!("{:x}",Sha256::digest(v))}
fn sha(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkItemWitness{pub item_id:String,pub item_revision:u64}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkScope{
    pub project_id:String,pub project_generation:u64,pub task_id:String,pub attempt_id:String,
    pub item:Option<WorkItemWitness>,
}
impl WorkScope{
    fn valid(&self)->bool{uuid(&self.project_id)&&self.project_generation>0&&uuid(&self.task_id)&&uuid(&self.attempt_id)
        &&self.item.as_ref().is_none_or(|v|uuid(&v.item_id)&&v.item_revision>0)}
}
/// Opaque exact owner/scheduler attribution. Not a tool permission or an
/// inference from an arbitrary list of simultaneously running TODO items.
#[derive(Clone,Debug)]
pub struct ReviewedWorkItem{scope:WorkScope}
impl ReviewedWorkItem{
    pub fn scope(&self)->&WorkScope{&self.scope}
}
fn active(d:&StudyDashboard,s:&WorkScope)->bool{
    d.schedule.tasks.iter().any(|t|t.id==s.task_id&&t.status==TaskStatus::Running&&t.active_run.as_deref()==Some(&s.attempt_id))
}
fn item_current(d:&StudyDashboard,s:&WorkScope)->bool{
    s.item.as_ref().is_none_or(|item|d.todos.iter().any(|t|t.id==item.item_id&&t.task_id==s.task_id&&t.revision==item.item_revision&&t.status==TodoStatus::Running))
}
impl StudyStore{
    /// Only host code may explicitly bind instrumentation to this precise
    /// running item. No revision/tool capability is taken from agent claims.
    pub fn review_effective_work_item(&self,project:&StudyProject,task_id:&str,attempt_id:&str,item_id:&str,item_revision:u64)->Result<ReviewedWorkItem>{
        ensure!(self.root()==project.root().join("schedule"),"Work attribution belongs to another project scheduler");
        let p=project.snapshot()?;
        let scope=WorkScope{project_id:p.id,project_generation:p.generation,task_id:task_id.into(),attempt_id:attempt_id.into(),
            item:Some(WorkItemWitness{item_id:item_id.into(),item_revision})};
        let d=self.dashboard()?;
        ensure!(scope.valid()&&active(&d,&scope)&&item_current(&d,&scope),"Work item is stale, inactive or belongs to another attempt");
        Ok(ReviewedWorkItem{scope})
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum WorkKind{LiteratureRead,LiteratureCommit,ProjectRead,WorkspaceRead,WorkspaceCommit,SchedulerRead,LifecycleControl}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkRecord{
    id:String,scope:WorkScope,clock_epoch:String,kind:WorkKind,start_ns:u64,end_ns:u64,
}
impl WorkRecord{
    fn validate(&self)->bool{uuid(&self.id)&&self.scope.valid()&&uuid(&self.clock_epoch)&&
        self.end_ns>=self.start_ns&&self.end_ns-self.start_ns<=MAX_SPAN_NS}
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope{format:u32,sha256:String,record:WorkRecord}
struct ClockAnchor{epoch:String,start:Instant}
fn clock()->&'static ClockAnchor{
    static CLOCK:OnceLock<ClockAnchor>=OnceLock::new();
    CLOCK.get_or_init(||ClockAnchor{epoch:Uuid::new_v4().to_string(),start:Instant::now()})
}
fn offset(t:Instant,anchor:&ClockAnchor)->Option<u64>{
    u64::try_from(t.checked_duration_since(anchor.start)?.as_nanos()).ok()
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum WorkCoverage{Unknown,Partial}
/// Even a complete local interval set is partial until the provider supplies
/// authoritative agent/model execution timing and every tool has exact span
/// instrumentation. Multiple process clocks cannot be safely combined as
/// if the monotonic axes shared an origin.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectiveWorkSummary{
    pub coverage:WorkCoverage,
    /// Union of measured intervals, only if one monotonic clock epoch; None
    /// means not measured or cannot establish a common monotonic axis.
    pub measured_ms:Option<u64>,
    pub per_clock_ms:Vec<u64>,
    pub observed_intervals:usize,
    pub agent_time_unknown:bool,
}
fn union_ns(mut spans:Vec<(u64,u64)>)->Result<u64>{
    spans.sort_unstable();let mut total=0u64;let mut current:Option<(u64,u64)>=None;
    for (start,end) in spans{
        ensure!(start<=end,"Invalid work interval");
        current=match current{
            None=>Some((start,end)),
            Some((a,b)) if start<=b=>Some((a,b.max(end))),
            Some((a,b))=>{total=total.checked_add(b-a).context("Work duration overflow")?;Some((start,end))}
        };
    }
    if let Some((a,b))=current{total=total.checked_add(b-a).context("Work duration overflow")?;}
    Ok(total)
}
fn summarize(records:&[WorkRecord])->Result<EffectiveWorkSummary>{
    let mut groups:BTreeMap<&str,Vec<(u64,u64)>>=BTreeMap::new();let mut ids=BTreeSet::new();
    for v in records{
        ensure!(v.validate()&&ids.insert(&v.id),"Invalid/repeated effective-work receipt");
        groups.entry(&v.clock_epoch).or_default().push((v.start_ns,v.end_ns));
    }
    let per_clock_ms=groups.into_values().map(|spans|union_ns(spans).map(|ns|ns/1_000_000)).collect::<Result<Vec<_>>>()?;
    let measured_ms=(per_clock_ms.len()==1).then(||per_clock_ms[0]);
    Ok(EffectiveWorkSummary{coverage:if records.is_empty(){WorkCoverage::Unknown}else{WorkCoverage::Partial},
        measured_ms,per_clock_ms,observed_intervals:records.len(),agent_time_unknown:true})
}
fn checked_dir(path:&Path)->Result<()>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_dir()&&!m.file_type().is_symlink(),"Invalid effective-work directory");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.mode()&0o077==0,"Effective-work directory not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Reparse directory rejected");}
    Ok(())
}
fn sync_dir(path:&Path)->Result<()>{
    #[cfg(unix)]fs::File::open(path)?.sync_all()?;
    #[cfg(not(unix))]let _=path;
    Ok(())
}
fn check_file(path:&Path)->Result<fs::Metadata>{
    let m=fs::symlink_metadata(path)?;
    ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=MAX_RECORD as u64,"Invalid effective-work receipt");
    #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!(m.nlink()==1&&m.mode()&0o077==0,"Effective-work receipt not private");}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;ensure!(m.file_attributes()&0x400==0,"Reparse receipt rejected");}
    Ok(m)
}
/// Local append-only receipts under the independently reviewed project control
/// directory, not the Agent workspace. A missing directory is Unknown.
/// This is not an execution grant or a synchronization format.
/// Bounded batch key for exact task-attempt and optional item projections.
/// No query permits a stale attempt to substitute its predecessor.
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub struct WorkQuery{pub task_id:String,pub attempt_id:String,pub item_id:Option<String>}
impl WorkQuery{fn valid(&self)->bool{uuid(&self.task_id)&&uuid(&self.attempt_id)&&self.item_id.as_deref().is_none_or(uuid)}}

#[derive(Clone)]
pub struct EffectiveWorkStore{project:StudyProject,root:PathBuf}
impl EffectiveWorkStore{
    pub fn open(project:&StudyProject)->Result<Self>{
        project.revalidate()?;
        let root=project.root().join(DIR);
        match fs::symlink_metadata(&root){
            Ok(_)=>checked_dir(&root)?,
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(e)=>return Err(e.into()),
        }
        Ok(Self{project:project.clone(),root})
    }
    fn create(&self)->Result<()>{
        self.project.revalidate()?;
        if !self.root.exists(){
            let mut builder=fs::DirBuilder::new();
            #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;builder.mode(0o700);}
            match builder.create(&self.root){
                Ok(())=>sync_dir(self.project.root())?,
                Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},
                Err(e)=>return Err(e.into()),
            }
        }
        checked_dir(&self.root)?;
        self.project.revalidate()
    }
    fn append(&self,record:WorkRecord)->Result<()>{
        ensure!(record.validate(),"Invalid effective-work execution span");
        self.create()?;
        let bytes=serde_json::to_vec(&Envelope{format:1,sha256:hash(&serde_json::to_vec(&record)?),record:record.clone()})?;
        ensure!(bytes.len()<=MAX_RECORD,"Effective-work receipt too large");
        let mut f=tempfile::NamedTempFile::new_in(&self.root)?;
        f.write_all(&bytes)?;f.as_file().sync_all()?;
        self.project.revalidate()?;checked_dir(&self.root)?;
        f.persist_noclobber(self.root.join(format!("{}.json",record.id))).map_err(|_|anyhow::anyhow!("Effective-work receipt already present or unavailable"))?.sync_all()?;
        sync_dir(&self.root)
    }
    fn records(&self,task:Option<&str>,attempt:Option<&str>,item:Option<&str>)->Result<Vec<WorkRecord>>{
        ensure!(task.is_none_or(uuid)&&attempt.is_none_or(uuid)&&item.is_none_or(uuid)&&(task.is_some()||attempt.is_none()&&item.is_none()),"Invalid work history scope");
        self.project.revalidate()?;
        let pid=self.project.snapshot()?.id;
        match fs::symlink_metadata(&self.root){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(vec![]),
            Ok(_)=>checked_dir(&self.root)?,
            Err(e)=>return Err(e.into())
        }
        let mut out=vec![];let mut scan=0u64;let mut n=0usize;
        for entry in fs::read_dir(&self.root)?{
            n+=1;ensure!(n<=MAX_RECORDS,"Effective-work history scan budget exceeded");
            let path=entry?.path();
            if path.extension().and_then(|s|s.to_str())!=Some("json"){continue;}
            let meta=check_file(&path)?;
            scan=scan.checked_add(meta.len()).context("Work history scan overflow")?;
            ensure!(scan<=MAX_SCAN,"Work history scan budget exceeded");
            let mut opts=fs::OpenOptions::new();opts.read(true);
            #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;opts.custom_flags(libc::O_NOFOLLOW);}
            let f=opts.open(&path)?;let opened=f.metadata()?;
            ensure!(opened.is_file()&&opened.len()==meta.len(),"Work receipt changed before read");
            #[cfg(unix)]{use std::os::unix::fs::MetadataExt;ensure!((opened.dev(),opened.ino(),opened.nlink())==(meta.dev(),meta.ino(),1),"Work receipt identity changed");}
            let mut bytes=Vec::new();f.take(MAX_RECORD as u64+1).read_to_end(&mut bytes)?;
            ensure!(bytes.len()==meta.len() as usize&&bytes.len()<=MAX_RECORD,"Work receipt changed during read");
            let envelope:Envelope=serde_json::from_slice(&bytes)?;
            let r=&envelope.record;
            ensure!(envelope.format==1&&sha(&envelope.sha256)&&hash(&serde_json::to_vec(r)?)==envelope.sha256&&r.validate()&&
                path.file_stem().and_then(|s|s.to_str())==Some(r.id.as_str())&&r.scope.project_id==pid,"Corrupt or mismatched effective-work receipt");
            if task.is_none_or(|v|r.scope.task_id==v)&&attempt.is_none_or(|v|r.scope.attempt_id==v)&&item.is_none_or(|v|r.scope.item.as_ref().is_some_and(|w|w.item_id==v)){
                out.push(envelope.record);
            }
        }
        self.project.revalidate()?;
        Ok(out)
    }
    /// One verified directory scan for an entire dashboard, never a scan
    /// per row. Missing queries return Unknown in the presentation. Group
    /// only matching exact attempts, retaining item/total intervals separately.
    pub fn summaries(&self,queries:&BTreeSet<WorkQuery>)->Result<BTreeMap<WorkQuery,EffectiveWorkSummary>>{
        ensure!(queries.len()<=crate::study_scheduler::MAX_STUDY_TASKS+crate::study_scheduler::MAX_STUDY_TODOS&&queries.iter().all(WorkQuery::valid),
            "Invalid effective-work dashboard query budget");
        if queries.is_empty(){return Ok(BTreeMap::new());}
        let mut groups=BTreeMap::<WorkQuery,Vec<WorkRecord>>::new();
        for record in self.records(None,None,None)?{
            let task=WorkQuery{task_id:record.scope.task_id.clone(),attempt_id:record.scope.attempt_id.clone(),item_id:None};
            let item=record.scope.item.as_ref().map(|item|WorkQuery{item_id:Some(item.item_id.clone()),..task.clone()});
            if queries.contains(&task){groups.entry(task).or_default().push(record.clone());}
            if let Some(item)=item.filter(|v|queries.contains(v)){groups.entry(item).or_default().push(record);}
        }
        groups.into_iter().map(|(query,records)|Ok((query,summarize(&records)?))).collect()
    }
    /// Union across simultaneous tasks in this same project clock epoch.
    pub fn project_summary(&self)->Result<EffectiveWorkSummary>{summarize(&self.records(None,None,None)?)}
    pub fn task_summary(&self,task_id:&str,attempt:Option<&str>)->Result<EffectiveWorkSummary>{summarize(&self.records(Some(task_id),attempt,None)?)}
    pub fn item_summary(&self,task_id:&str,item_id:&str,attempt:Option<&str>)->Result<EffectiveWorkSummary>{summarize(&self.records(Some(task_id),attempt,Some(item_id))?)}
}
#[derive(Clone)]
pub(crate) struct WorkRecorder{store:EffectiveWorkStore,scope:WorkScope,schedule:StudyScheduleBinding,item_retired:Arc<AtomicBool>}
impl WorkRecorder{
    pub(crate) fn for_session(project:&StudyProject,mut scope:WorkScope)->Result<Self>{
        let p=project.snapshot()?;
        ensure!(scope.valid()&&p.id==scope.project_id&&p.generation==scope.project_generation,"Effective-work scope changed");
        let dash=read_study_dashboard(&project.root().join("schedule"))?;
        ensure!(active(&dash,&scope),"Effective-work attempt no longer running");
        // Explicit attribution may have expired; task recording remains,
        // never guess another current item.
        if !item_current(&dash,&scope){scope.item=None;}
        Ok(Self{store:EffectiveWorkStore::open(project)?,scope,schedule:StudyScheduleBinding::open(&project.root().join("schedule"))?,item_retired:Arc::new(AtomicBool::new(false))})
    }
    fn current(&self)->Option<WorkScope>{
        self.store.project.revalidate().ok()?;
        self.schedule.current().ok()?;
        let mut scope=self.scope.clone();
        // The scheduled lifecycle/turn guard already fences the exact task
        // attempt. Only an explicitly bound item needs a new journal view:
        // no full scheduler replay is added to ordinary tool timing paths.
        if self.item_retired.load(Ordering::Acquire){scope.item=None;}
        if scope.item.is_some()&&!read_study_dashboard(&self.store.project.root().join("schedule")).is_ok_and(|dash|
            active(&dash,&scope)&&item_current(&dash,&scope)){
            self.item_retired.store(true,Ordering::Release);scope.item=None;
        }
        Some(scope)
    }
    /// Call only around independently instrumented host execution, never
    /// around permission dialogs, task queue or whole ACP prompt. Panicking
    /// or killed callbacks publish no inferred end time.
    pub(crate) fn measure<T>(&self,kind:WorkKind,operation:impl FnOnce()->T)->T{
        let Some(mut scope)=self.current()else{return operation()};
        let anchor=clock();let start=Instant::now();
        let value=operation();
        let end=Instant::now();
        // Never attribute an entire span to an item that changed inside it.
        // An exact closed task span is still valid while its actual attempt
        // remains current. If proof is lost, keep unknown rather than invent.
        if let Some(after)=self.current(){
            if after.item!=scope.item{scope.item=None;}
            if let (Some(start_ns),Some(end_ns))=(offset(start,anchor),offset(end,anchor)){
                let _=self.store.append(WorkRecord{id:Uuid::new_v4().to_string(),scope,clock_epoch:anchor.epoch.clone(),kind,start_ns,end_ns});
            }
        }
        value
    }
}
thread_local!{static ACTIVE:RefCell<Option<WorkRecorder>>=const{RefCell::new(None)};}
pub(crate) fn current_recorder()->Option<WorkRecorder>{ACTIVE.with(|slot|slot.borrow().clone())}
pub(crate) fn with_recorder<T>(recorder:Option<WorkRecorder>,f:impl FnOnce()->T)->T{
    struct Reset(Option<WorkRecorder>);
    impl Drop for Reset{fn drop(&mut self){ACTIVE.with(|s|{s.replace(self.0.take());});}}
    let _reset=Reset(ACTIVE.with(|s|s.replace(recorder)));
    f()
}
pub(crate) fn measure<T>(kind:WorkKind,f:impl FnOnce()->T)->T{
    match current_recorder(){Some(r)=>r.measure(kind,f),None=>f()}
}

#[cfg(test)]
mod work_tests{
    use super::*;
    use crate::{study_scheduler::TaskSpec,study_tools::StudyToolReview,lifecycle_tools::{LifecycleBinding,LifecycleLease},ResearchSessionLease};
    use serde_json::json;
    use std::{sync::{Arc,atomic::{AtomicU64,Ordering}},thread,time::Duration};
    fn scope()->WorkScope{WorkScope{project_id:Uuid::new_v4().to_string(),project_generation:1,task_id:Uuid::new_v4().to_string(),attempt_id:Uuid::new_v4().to_string(),item:None}}
    #[test]
    fn union_does_not_double_count_nested_or_repeated_and_unknown_clock_is_not_total(){
        let s=scope();let clock=Uuid::new_v4().to_string();
        let record=|a:u64,b:u64,epoch:&str|WorkRecord{id:Uuid::new_v4().to_string(),scope:s.clone(),clock_epoch:epoch.into(),kind:WorkKind::ProjectRead,start_ns:a*1_000_000,end_ns:b*1_000_000};
        let vals=vec![record(1u64,101,&clock),record(10,25,&clock),record(80,120,&clock),record(150,180,&clock)];
        let stat=summarize(&vals).unwrap();assert_eq!(stat.measured_ms,Some(149));assert_eq!(stat.coverage,WorkCoverage::Partial);assert!(stat.agent_time_unknown);
        let mut duplicate=vals.clone();duplicate.push(vals[0].clone());assert!(summarize(&duplicate).is_err());
        let mut multi=vals;multi.push(record(1,100,&Uuid::new_v4().to_string()));
        let stat=summarize(&multi).unwrap();assert!(stat.measured_ms.is_none());assert_eq!(stat.per_clock_ms.len(),2);
        assert_eq!(summarize(&[]).unwrap().coverage,WorkCoverage::Unknown);assert_eq!(summarize(&[]).unwrap().measured_ms,None);
    }
    fn setup(root:Option<&Path>)->Result<(tempfile::TempDir,StudyProject,StudyStore,WorkScope,String)>{
        let temp=if let Some(root)=root{tempfile::tempdir_in(root)?}else{tempfile::tempdir()?};
        let lib=temp.path().join("library");fs::create_dir(&lib)?;
        let p=StudyProject::create(&temp.path().join("projects"),&lib,"Work","Test")?;
        fs::create_dir(p.root().join("schedule"))?;
        let mut store=StudyStore::create(&p.root().join("schedule"),"Work","Test")?;
        let task=store.add_task(TaskSpec{prompt_config:None, title:"Read evidence".into(),prompt:"fixture".into(),dependencies:vec![],parent_id:None})?;
        let snap=store.snapshot()?;let rev=snap.tasks[0].revision;
        let item=store.add_todo(snap.revision,&task,rev,None,"One explicit item",&||true)?;
        let snap=store.snapshot()?;
        let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),snap.tasks[0].revision)]))?.pop().unwrap().run_id;
        store.mark_running(&task,&run)?;
        let d=store.dashboard()?;
        store.set_todo_status(d.schedule.revision,&task,d.schedule.tasks[0].revision,Some(run.clone()),&item,d.todos[0].revision,TodoStatus::Running,"fixture",&||true)?;
        let snap=p.snapshot()?;let s=WorkScope{project_id:snap.id,project_generation:snap.generation,task_id:task,attempt_id:run,item:None};
        Ok((temp,p,store,s,item))
    }
    fn lease(p:&StudyProject,s:&WorkScope)->Result<ResearchSessionLease>{
        let project=StudyToolReview::prepare(p,"test",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
        let life=LifecycleLease::new(LifecycleBinding{project:Some(s.project_id.clone()),task:Some(s.task_id.clone()),conversation:s.attempt_id.clone(),attempt:s.attempt_id.clone()},
            &BTreeSet::from(["ask_question".into()]),|_,_|{thread::sleep(Duration::from_millis(25));Ok(None)})?;
        ResearchSessionLease::project_lifecycle_only(project,life)
    }
    #[test]
    fn actual_scheduled_dispatch_persists_only_work_and_explicit_item_never_wait_or_crash()->Result<()>{
        let(_temp,p,mut scheduler,s,item)=setup(None)?;
        let store=EffectiveWorkStore::open(&p)?;
        let lease=lease(&p,&s)?;
        // The scheduler is already Running, but time in a waiting user
        // question (including deny) is not a tool execution interval.
        assert!(lease.call_tool("ask_question",&json!({"question":"Choose","options":[{"id":"yes","label":"Yes"},{"id":"no","label":"No"}]})).is_err());
        assert_eq!(store.task_summary(&s.task_id,None)?.coverage,WorkCoverage::Unknown);
        lease.call_tool("get_study_project",&json!({}))?;
        assert_eq!(store.task_summary(&s.task_id,None)?.observed_intervals,1);
        assert_eq!(store.item_summary(&s.task_id,&item,None)?.coverage,WorkCoverage::Unknown);
        let todo=scheduler.dashboard()?.todos.remove(0);
        assert!(scheduler.review_effective_work_item(&p,&s.task_id,&Uuid::new_v4().to_string(),&item,todo.revision).is_err());
        let review=scheduler.review_effective_work_item(&p,&s.task_id,&s.attempt_id,&item,todo.revision)?;
        lease.bind_effective_work_item(review)?;
        lease.call_tool("get_study_project",&json!({}))?;
        assert_eq!(store.item_summary(&s.task_id,&item,Some(&s.attempt_id))?.observed_intervals,1);
        // A later revision invalidates item attribution, never guesses another.
        let d=scheduler.dashboard()?;
        scheduler.set_todo_status(d.schedule.revision,&s.task_id,d.schedule.tasks[0].revision,Some(s.attempt_id.clone()),&item,d.todos[0].revision,TodoStatus::Done,"complete item",&||true)?;
        lease.call_tool("get_study_project",&json!({}))?;
        assert_eq!(store.item_summary(&s.task_id,&item,None)?.observed_intervals,1);
        assert_eq!(EffectiveWorkStore::open(&p)?.task_summary(&s.task_id,None)?.observed_intervals,3);
        let all=WorkQuery{task_id:s.task_id.clone(),attempt_id:s.attempt_id.clone(),item_id:None};
        let row=WorkQuery{item_id:Some(item.clone()),..all.clone()};
        let stale=WorkQuery{attempt_id:Uuid::new_v4().to_string(),..all.clone()};
        let batch=store.summaries(&BTreeSet::from([all.clone(),row.clone(),stale.clone()]))?;
        assert_eq!(batch.get(&all).unwrap().observed_intervals,3);
        assert_eq!(batch.get(&row).unwrap().observed_intervals,1);
        assert!(!batch.contains_key(&stale));

        // Incomplete span dropped by panic is never assigned an invented end.
        let r=WorkRecorder::for_session(&p,s.clone())?;
        let before=store.task_summary(&s.task_id,None)?.observed_intervals;
        let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||r.measure(WorkKind::ProjectRead,||panic!("owned unfinished operation"))));
        assert_eq!(store.task_summary(&s.task_id,None)?.observed_intervals,before);
        scheduler.finish(&s.task_id,&s.attempt_id,TaskStatus::Cancelled,"fixture stopped")?;
        assert_eq!(EffectiveWorkStore::open(&p)?.task_summary(&s.task_id,Some(&s.attempt_id))?.observed_intervals,before);
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="Requires explicitly selected verified local workspace filesystem"]
    fn actual_workspace_review_wait_is_outside_recorded_span()->Result<()>{
        use crate::study_workspace_tools::StudyWorkspaceToolReview;
        let root=std::env::var_os("LITSHOP_TEST_EFFECTIVE_WORK_EXT_ROOT").context("Provide test-only local ext/XFS/Btrfs directory")?;
        let(_temp,p,_scheduler,s,_item)=setup(Some(Path::new(&root)))?;
        fs::write(p.workspace().join("input.txt"),b"owned fixture")?;
        let done=Arc::new(AtomicU64::new(0));let marker=done.clone();
        let write_done=Arc::new(AtomicU64::new(0));let write_marker=write_done.clone();
        let project=StudyToolReview::prepare_scope_only(&p,"test")?.approve(true)?;
        let workspace=StudyWorkspaceToolReview::prepare(&p,"test",&BTreeSet::from(["read_workspace_file".into(),"write_workspace_file".into()]))?.approve(true,move|_|{
            thread::sleep(Duration::from_millis(75));write_marker.store(offset(Instant::now(),clock()).unwrap(),Ordering::Release);Ok(true)
        })?
            .with_read_reviewer(move|_,_|{thread::sleep(Duration::from_millis(75));marker.store(offset(Instant::now(),clock()).unwrap(),Ordering::Release);Ok(true)})?;
        let life=LifecycleLease::new(LifecycleBinding{project:Some(s.project_id.clone()),task:Some(s.task_id.clone()),conversation:s.attempt_id.clone(),attempt:s.attempt_id.clone()},
            &BTreeSet::from(["complete".into()]),|_,_|Ok(None))?;
        let lease=ResearchSessionLease::with_workspace(None,Some(project),Some(workspace))?.with_lifecycle(life)?;
        let _=clock();
        let v=lease.call_tool("read_workspace_file",&json!({"path":"input.txt","encoding":"utf8"}))?;
        assert_eq!(v["data"],"owned fixture");
        let records=EffectiveWorkStore::open(&p)?.records(Some(&s.task_id),Some(&s.attempt_id),None)?;
        assert_eq!(records.len(),1);assert_eq!(records[0].kind,WorkKind::WorkspaceRead);
        assert!(done.load(Ordering::Acquire)>0&&records[0].start_ns>=done.load(Ordering::Acquire));
        assert_eq!(lease.call_tool("write_workspace_file",&json!({"path":"output.txt","expected_sha256":"missing","encoding":"utf8","data":"result"}))?["committed"],true);
        let records=EffectiveWorkStore::open(&p)?.records(Some(&s.task_id),Some(&s.attempt_id),None)?;
        let write=records.iter().find(|v|v.kind==WorkKind::WorkspaceCommit).unwrap();
        assert_eq!(records.len(),2);assert!(write_done.load(Ordering::Acquire)>0&&write.start_ns>=write_done.load(Ordering::Acquire));
        Ok(())
    }
    #[test]
    fn actual_literature_review_wait_excluded_from_cross_thread_writer_span()->Result<()>{
        use crate::{ResearchHost,study_project::LiteratureSnapshot};
        use std::sync::Mutex;
        let(_temp,p,_scheduler,mut s,_item)=setup(None)?;
        let mut library=litshop_core::Library::open(p.bound_library())?;
        let unit=library.create("Test citation")?;let linked=LiteratureSnapshot::from_manifest(&library.load(&unit)?)?;
        s.project_generation=p.link(s.project_generation,linked)?.generation;
        let library=Arc::new(Mutex::new(library));let writer=library.clone();
        let confirmed=Arc::new(AtomicU64::new(0));let marker=confirmed.clone();
        let host=ResearchHost::new(p.bound_library().to_owned(),move|request|{
            thread::sleep(Duration::from_millis(40));marker.store(offset(Instant::now(),clock()).unwrap(),Ordering::Release);
            let writer=writer.clone();
            thread::spawn(move||request.apply(&mut writer.lock().unwrap())).join().map_err(|_|anyhow::anyhow!("writer fixture panicked"))?
        })?;
        let lit=host.issue(host.prepare_project_intersection(true,"test",None,&BTreeSet::from([unit.clone()]),&BTreeSet::from(["add_note".into()]))?,true)?;
        let project=StudyToolReview::prepare_scope_only(&p,"test")?.approve(true)?;
        let life=LifecycleLease::new(LifecycleBinding{project:Some(s.project_id.clone()),task:Some(s.task_id.clone()),conversation:s.attempt_id.clone(),attempt:s.attempt_id.clone()},
            &BTreeSet::from(["complete".into()]),|_,_|Ok(None))?;
        let lease=ResearchSessionLease::new(Some(lit),Some(project))?.with_lifecycle(life)?;
        let _=clock();
        assert_eq!(lease.call_tool("add_note",&json!({"id":unit,"expected_revision":1,"text":"Confirmed note"}))?["committed"],true);
        let records=EffectiveWorkStore::open(&p)?.records(Some(&s.task_id),Some(&s.attempt_id),None)?;
        assert_eq!(records.len(),1);assert_eq!(records[0].kind,WorkKind::LiteratureCommit);
        assert!(confirmed.load(Ordering::Acquire)>0&&records[0].start_ns>=confirmed.load(Ordering::Acquire));
        Ok(())
    }
}
