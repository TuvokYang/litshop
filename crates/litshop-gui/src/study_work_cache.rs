//! Render-independent cache of actual host execution intervals. One bounded
//! request per visible project, one in-flight worker, no I/O from lookups.
use litshop_research::{
    effective_work::{EffectiveWorkStore,EffectiveWorkSummary,WorkQuery},
    study_project::StudyProject,
    study_scheduler::{StudyDashboard,StudyTask,StudyTodo,TaskStatus},
};
use std::{collections::{BTreeMap,BTreeSet},path::{Path,PathBuf},sync::{mpsc,Arc},time::{Duration,Instant}};

const ACTIVE_REFRESH:Duration=Duration::from_secs(2);
const IDLE_REFRESH:Duration=Duration::from_secs(8);
const CACHE_EXPIRY:Duration=Duration::from_secs(20);
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct WorkOwner{root:PathBuf,library:PathBuf,id:String,generation:u64}
impl WorkOwner{
    pub(super) fn new(root:&Path,library:&Path,id:&str,generation:u64)->Self{
        Self{root:root.into(),library:library.into(),id:id.into(),generation}
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Stamp{task_revision:u64,item_revision:Option<u64>}
/// The task can keep a previous summary on disk; a retry cannot reuse it
/// while Pending, Claimed, or with a different active trial UUID.
fn run_for<'a>(data:&'a StudyDashboard,task:&'a StudyTask)->Option<&'a str>{
    if matches!(task.status,TaskStatus::Pending|TaskStatus::Claimed){return None}
    let run=data.timelines.get(&task.id)?.last_run.as_deref()?;
    if task.status.is_active()&&task.active_run.as_deref()!=Some(run){return None}
    Some(run)
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct WorkLookup{query:WorkQuery,stamp:Stamp}
impl WorkLookup{
    pub(crate) fn task(data:&StudyDashboard,task:&StudyTask)->Option<Self>{
        Some(Self{query:WorkQuery{task_id:task.id.clone(),attempt_id:run_for(data,task)?.into(),item_id:None},stamp:Stamp{task_revision:task.revision,item_revision:None}})
    }
    pub(super) fn item_for_task(task:Option<&Self>,item:&StudyTodo)->Option<Self>{
        let mut lookup=task?.clone();
        if lookup.query.task_id!=item.task_id{return None}
        lookup.query.item_id=Some(item.id.clone());lookup.stamp.item_revision=Some(item.revision);Some(lookup)
    }
    pub(super) fn item_matches(&self,item:&StudyTodo)->bool{
        self.query.task_id==item.task_id&&self.query.item_id.as_deref()==Some(item.id.as_str())&&self.stamp.item_revision==Some(item.revision)
    }
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct WorkRequest{owner:WorkOwner,keys:BTreeMap<WorkQuery,Stamp>,active:bool}
impl WorkRequest{
    pub(super) fn from_dashboard(owner:WorkOwner,data:&StudyDashboard)->Self{
        let mut keys=BTreeMap::new();
        let mut tasks=BTreeMap::new();
        for task in &data.schedule.tasks{
            if let Some(lookup)=WorkLookup::task(data,task){
                tasks.insert(task.id.clone(),lookup.clone());
                keys.insert(lookup.query,lookup.stamp);
            }
        }
        for item in &data.todos{
            if let Some(mut lookup)=tasks.get(&item.task_id).cloned(){
                lookup.query.item_id=Some(item.id.clone());lookup.stamp.item_revision=Some(item.revision);
                keys.insert(lookup.query,lookup.stamp);
            }
        }
        Self{owner,keys,active:data.schedule.tasks.iter().any(|t|t.status.is_active())}
    }
    fn refresh(&self)->Duration{if self.active{ACTIVE_REFRESH}else{IDLE_REFRESH}}
    fn read(&self)->Option<WorkValues>{
        let project=StudyProject::open(&self.owner.root,&self.owner.library).ok()?;
        let current=project.snapshot().ok()?;
        if current.id!=self.owner.id||current.generation!=self.owner.generation{return None}
        let queries=self.keys.keys().cloned().collect::<BTreeSet<_>>();
        let values=EffectiveWorkStore::open(&project).ok()?.summaries(&queries).ok()?;
        let after=project.snapshot().ok()?;
        (after.id==current.id&&after.generation==current.generation).then_some(values)
    }
}
type WorkValues=BTreeMap<WorkQuery,EffectiveWorkSummary>;
struct Pending{epoch:Arc<()>,request:WorkRequest,rx:mpsc::Receiver<Option<WorkValues>>}
struct Published{epoch:Arc<()>,request:WorkRequest,values:WorkValues,observed:Instant}
#[derive(Default)]
pub(super) struct WorkCache{
    wanted:Option<WorkRequest>,epoch:Arc<()>,pending:Option<Pending>,published:Option<Published>,last_started:Option<Instant>,
}
impl WorkCache{
    /// Call from the owner timer/poll, never from render. Changed selection
    /// clears old publication immediately. An obsolete in-flight worker may
    /// finish, but its epoch cannot be reused after A→B→A navigation.
    pub(super) fn poll(&mut self,wanted:Option<WorkRequest>,now:Instant)->bool{
        self.poll_with(wanted,now,|request|request.read())
    }
    fn poll_with(&mut self,wanted:Option<WorkRequest>,now:Instant,load:impl FnOnce(WorkRequest)->Option<WorkValues>+Send+'static)->bool{
        let mut changed=false;
        if self.wanted!=wanted{
            self.epoch=Arc::new(());
            // Preserve only unchanged rows of the exact same owner generation.
            // A concurrent TODO revision does not blank unrelated cards; a
            // project switch, retry or stale item can never preserve its key.
            self.published=self.published.take().and_then(|mut old|{
                let next=wanted.as_ref()?;
                if old.request.owner!=next.owner{return None}
                old.values.retain(|key,_|old.request.keys.get(key).zip(next.keys.get(key)).is_some_and(|(a,b)|a==b));
                old.request=next.clone();old.epoch=self.epoch.clone();Some(old)
            });
            self.wanted=wanted;
            self.last_started=None;changed=true;
        }
        if let Some(pending)=self.pending.as_ref(){
            let values=match pending.rx.try_recv(){
                Ok(v)=>Some(v),Err(mpsc::TryRecvError::Disconnected)=>Some(None),Err(mpsc::TryRecvError::Empty)=>None,
            };
            if let Some(values)=values{
                let pending=self.pending.take().expect("known work worker");
                if Arc::ptr_eq(&pending.epoch,&self.epoch)&&self.wanted.as_ref()==Some(&pending.request){
                    self.published=values.map(|values|Published{epoch:pending.epoch,request:pending.request,values,observed:now});
                    // Throttle from completion too: a slow history scan must
                    // not turn into a continuous loop of new disk scans.
                    self.last_started=Some(now);changed=true;
                }
            }
        }
        if self.published.as_ref().is_some_and(|p|now.saturating_duration_since(p.observed)>CACHE_EXPIRY){
            self.published=None;changed=true;
        }
        if self.pending.is_none(){
            if let Some(request)=self.wanted.as_ref().filter(|v|!v.keys.is_empty()&&self.last_started.is_none_or(|started|now.saturating_duration_since(started)>=v.refresh())){
                let request=request.clone();let work=request.clone();
                let (tx,rx)=mpsc::sync_channel(1);
                self.last_started=Some(now);
                if std::thread::Builder::new().name("study-effective-work-read".into()).spawn(move||{let _=tx.send(load(work));}).is_ok(){
                    self.pending=Some(Pending{epoch:self.epoch.clone(),request,rx});
                }else{
                    self.published=None;changed=true;
                }
            }
        }
        changed
    }
    /// Read only exact cached IDs/revisions, with no locks, filesystem, or
    /// request side effects. A popup's retained stale item cannot see a new run.
    pub(super) fn get(&self,owner:&WorkOwner,lookup:&WorkLookup)->Option<&EffectiveWorkSummary>{
        let p=self.published.as_ref()?;
        if !Arc::ptr_eq(&p.epoch,&self.epoch)||&p.request.owner!=owner||p.request.keys.get(&lookup.query)!=Some(&lookup.stamp)
            ||p.observed.elapsed()>CACHE_EXPIRY{return None}
        p.values.get(&lookup.query)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_research::effective_work::WorkCoverage;
    use anyhow::Context;
    fn request(project:&str,run:&str,task_version:u64,item_version:u64)->(WorkRequest,WorkLookup){
        let owner=WorkOwner::new(Path::new("/project"),Path::new("/library"),project,1);
        let query=WorkQuery{task_id:"task".into(),attempt_id:run.into(),item_id:Some("item".into())};
        let stamp=Stamp{task_revision:task_version,item_revision:Some(item_version)};
        (WorkRequest{owner,keys:BTreeMap::from([(query.clone(),stamp)]),active:true},WorkLookup{query,stamp})
    }
    fn value(ms:u64)->EffectiveWorkSummary{EffectiveWorkSummary{coverage:WorkCoverage::Partial,measured_ms:Some(ms),per_clock_ms:vec![ms],observed_intervals:1,agent_time_unknown:true}}
    fn wait_worker(cache:&mut WorkCache,wanted:WorkRequest,now:Instant){
        for _ in 0..1000{
            cache.poll_with(Some(wanted.clone()),now,|_|None);
            if cache.pending.is_none(){return}
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("work cache worker deadline")
    }
    #[test]fn stale_project_epoch_and_retry_cannot_publish(){
        let now=Instant::now();let (a,old)=request("a","run1",1,1);let (b,_)=request("b","run2",2,2);
        let mut cache=WorkCache::default();let (release,wait)=mpsc::channel();
        let q=old.query.clone();
        cache.poll_with(Some(a.clone()),now,move|_|{wait.recv().unwrap();Some(BTreeMap::from([(q,value(999))]))});
        cache.poll_with(Some(b),now,|_|panic!("single worker"));
        cache.poll_with(Some(a.clone()),now,|_|panic!("single worker"));
        release.send(()).unwrap();
        // Old A is obsolete even though the new desired key happens to equal
        // A again; only the new request can supply a newly observed value.
        for _ in 0..1000{
            let q=old.query.clone();cache.poll_with(Some(a.clone()),now,move|_|Some(BTreeMap::from([(q,value(10))])));
            assert!(cache.get(&a.owner,&old).is_none_or(|v|v.measured_ms==Some(10)));
            if cache.get(&a.owner,&old).is_some(){break}
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(cache.get(&a.owner,&old).unwrap().measured_ms,Some(10));
        let (retry,new)=request("a","run3",3,2);cache.poll_with(Some(retry.clone()),now,move |_|Some(BTreeMap::from([(new.query,value(20))])));
        assert!(cache.get(&a.owner,&old).is_none());
        wait_worker(&mut cache,retry.clone(),now);
        let (_,current)=request("a","run3",3,2);
        assert_eq!(cache.get(&retry.owner,&current).unwrap().measured_ms,Some(20));
        let (_,stale_item)=request("a","run3",3,1);
        assert!(cache.get(&retry.owner,&stale_item).is_none());
        assert!(cache.get(&request("b","run3",3,2).0.owner,&current).is_none());
    }
    #[test]fn unreadable_refresh_retires_old_measurements_and_missing_item_is_unknown(){
        let now=Instant::now();let (request,lookup)=request("a","run",1,1);
        let mut cache=WorkCache::default();let q=lookup.query.clone();
        cache.poll_with(Some(request.clone()),now,move |_|Some(BTreeMap::from([(q,value(12))])));
        wait_worker(&mut cache,request.clone(),now);
        assert!(cache.get(&request.owner,&lookup).is_some());
        let mut unknown=lookup.clone();unknown.query.item_id=Some("not-measured".into());
        assert!(cache.get(&request.owner,&unknown).is_none());
        let later=now+ACTIVE_REFRESH;
        cache.poll_with(Some(request.clone()),later,|_|None);wait_worker(&mut cache,request.clone(),later);
        assert!(cache.get(&request.owner,&lookup).is_none());
    }
    #[test]fn same_owner_only_preserves_independently_unchanged_rows(){
        let now=Instant::now();let (mut initial,old)=request("a","run1",1,1);
        let mut unaffected=old.clone();unaffected.query.task_id="other".into();unaffected.query.item_id=None;unaffected.stamp.item_revision=None;
        initial.keys.insert(unaffected.query.clone(),unaffected.stamp);
        let mut cache=WorkCache::default();let a=old.query.clone();let b=unaffected.query.clone();
        cache.poll_with(Some(initial.clone()),now,move |_|Some(BTreeMap::from([(a,value(11)),(b,value(22))])));
        wait_worker(&mut cache,initial.clone(),now);
        let mut changed=initial.clone();changed.keys.insert(old.query.clone(),Stamp{task_revision:2,item_revision:Some(2)});
        let (release,wait)=mpsc::channel();cache.poll_with(Some(changed.clone()),now,move |_|{let _=wait.recv();None});
        assert!(cache.get(&changed.owner,&old).is_none());
        assert_eq!(cache.get(&changed.owner,&unaffected).unwrap().measured_ms,Some(22));
        release.send(()).unwrap();wait_worker(&mut cache,changed,now);
    }
    #[test]fn actual_project_receipts_are_loaded_in_one_async_snapshot()->anyhow::Result<()>{
        use litshop_research::{ResearchSessionLease,study_tools::StudyToolReview,
            study_scheduler::{StudyStore,TaskSpec},lifecycle_tools::{LifecycleBinding,LifecycleLease}};
        let tmp=tempfile::tempdir()?;let library=tmp.path().join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&tmp.path().join("projects"),&library,"Owner project","")?;
        std::fs::create_dir(project.root().join("schedule"))?;
        let mut store=StudyStore::create(&project.root().join("schedule"),"Study","")?;
        let task=store.add_task(TaskSpec{prompt_config:None, title:"Measure".into(),prompt:"fixture".into(),dependencies:vec![],parent_id:None})?;
        let revision=store.snapshot()?.tasks[0].revision;
        let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),revision)]))?.pop().unwrap().run_id;
        store.mark_running(&task,&run)?;
        let p=project.snapshot()?;
        let grant=StudyToolReview::prepare(&project,"fixture",&BTreeSet::from(["get_study_project".into()]))?.approve(true)?;
        let life=LifecycleLease::new(LifecycleBinding{project:Some(p.id.clone()),task:Some(task),conversation:run.clone(),attempt:run},
            &BTreeSet::from(["complete".into()]),|_,_|Ok(None))?;
        let lease=ResearchSessionLease::project_lifecycle_only(grant,life)?;
        lease.call_tool("get_study_project",&serde_json::json!({}))?;
        let dashboard=store.dashboard()?;
        let owner=WorkOwner::new(project.root(),&library,&p.id,p.generation);
        let lookup=WorkLookup::task(&dashboard,&dashboard.schedule.tasks[0]).unwrap();
        let request=WorkRequest::from_dashboard(owner.clone(),&dashboard);
        let mut cache=WorkCache::default();
        cache.poll(Some(request.clone()),Instant::now());
        assert!(cache.get(&owner,&lookup).is_none());
        for _ in 0..1000{
            cache.poll(Some(request.clone()),Instant::now());
            if cache.pending.is_none(){break}
            std::thread::sleep(Duration::from_millis(2));
        }
        let summary=cache.get(&owner,&lookup).context("No actual host receipt loaded")?;
        assert_eq!(summary.coverage,WorkCoverage::Partial);assert!(summary.agent_time_unknown);
        assert_eq!(summary.observed_intervals,1);assert!(summary.measured_ms.is_some());
        Ok(())
    }

}
