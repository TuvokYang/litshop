//! Inert, durable task-summary dispatch receipt in the existing scheduler
//! journal. It records that a reviewed worker may contact its provider; never
//! a provider/server acknowledgement, model launch, or execution permission.
use super::*;
use crate::task_summary::{SummaryInput,SummarySource,TaskSummary,TaskSummaryProfile};

const MAX_DISPATCHES:usize=8192;
const MAX_OPEN_DISPATCHES:usize=32;
pub(super) const SUMMARY_SETTLE_EVENT_BYTES:u64=1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SummaryDispatchPurpose { DedicatedTaskProgress }
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum SummaryDispatchStatus {
    /// Durable intent preceding the only managed worker call. If no live
    /// worker is known, a request could already have reached a provider.
    Intent,
    /// A matching summary AND settlement committed in one journal event.
    Committed,
    /// The host failed to spawn the worker: no provider was invoked.
    NotStarted,
    /// No summary was committed; provider contact/result may be uncertain.
    Uncertain,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SummaryDispatchRecord {
    pub id:String,
    pub source:SummarySource,
    pub profile:TaskSummaryProfile,
    pub purpose:SummaryDispatchPurpose,
    pub input_sha256:String,
    pub intent_sequence:u64,
    pub updated_sequence:u64,
    pub status:SummaryDispatchStatus,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="snake_case",deny_unknown_fields)]
pub(super) enum SummaryDispatchEvent {
    Intent{id:String,source:SummarySource,profile:TaskSummaryProfile,purpose:SummaryDispatchPurpose,input_sha256:String},
    Settle{id:String,task_id:String,source_revision:u64,expected:u64,status:SummaryDispatchStatus},
}
impl SummaryDispatchEvent {
    pub(super) fn task(&self)->&str {match self{Self::Intent{source,..}=>&source.task_id,Self::Settle{task_id,..}=>task_id}}
}
#[derive(Clone,Default)]
pub(super) struct SummaryDispatchProjection {
    // Source watermark is globally monotonic in this exact schedule. Do not
    // replay the same task/source merely because the profile or project
    // generation was changed. Records retain the full reviewed provenance.
    project_id:Option<String>,
    records:BTreeMap<(String,u64),SummaryDispatchRecord>,
    ids:BTreeSet<String>,
    open:BTreeSet<String>,
}
fn key(source:&SummarySource)->(String,u64){(source.task_id.clone(),source.source_revision)}
fn digest(input:&SummaryInput)->Result<String>{
    Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(input)?)))
}
fn valid_digest(s:&str)->bool{s.len()==64&&s.bytes().all(|c|c.is_ascii_hexdigit()&&!c.is_ascii_uppercase())}
impl Projection {
    pub(super) fn open_summary_dispatches(&self)->u64{self.summary_dispatch.open.len() as u64}
    fn summary_intent_current(&self,source:&SummarySource)->Result<()> {
        let record=self.task(&source.task_id)?;
        ensure!(valid_id(&source.project_id)&&source.project_generation>0&&source.task_revision>0
            &&source.source_revision>=source.task_revision&&source.attempt_id.as_deref().is_some_and(valid_id)
            &&!record.descriptor_reviewed&&crate::task_summary::eligible(record.task.status)
            &&record.task.revision==source.task_revision&&record.summary_source_revision==source.source_revision
            &&record.timeline.last_run==source.attempt_id
            &&self.coordinator.main.as_ref().is_none_or(|main|main.project_id==source.project_id)
            &&record.summary.as_ref().is_none_or(|old|old.source.source_revision<source.source_revision),
            "Summary dispatch source changed");
        Ok(())
    }
    pub(super) fn apply_summary_dispatch(&mut self,seq:u64,event:&SummaryDispatchEvent)->Result<()> {
        match event {
            SummaryDispatchEvent::Intent{id,source,profile,purpose,input_sha256}=>{
                self.summary_intent_current(source)?;
                let d=&mut self.summary_dispatch;
                // One unsettled dispatch per logical task; preserve historical
                // consumed source watermarks even after terminal settlement.
                ensure!(valid_id(id)&&profile.valid()&&valid_digest(input_sha256)
                    &&d.project_id.as_ref().is_none_or(|project|project==&source.project_id)
                    &&d.records.len()<MAX_DISPATCHES&&d.open.len()<MAX_OPEN_DISPATCHES
                    &&!d.open.contains(&source.task_id)&&!d.ids.contains(id)&&!d.records.contains_key(&key(source)),
                    "Summary dispatch already spent or resource limit");
                d.project_id=Some(source.project_id.clone());
                d.open.insert(source.task_id.clone());d.ids.insert(id.clone());
                d.records.insert(key(source),SummaryDispatchRecord{id:id.clone(),source:source.clone(),profile:profile.clone(),purpose:*purpose,
                    input_sha256:input_sha256.clone(),intent_sequence:seq,updated_sequence:seq,status:SummaryDispatchStatus::Intent});
            }
            SummaryDispatchEvent::Settle{id,task_id,source_revision,expected,status}=>{
                ensure!(matches!(status,SummaryDispatchStatus::NotStarted|SummaryDispatchStatus::Uncertain),"Invalid summary dispatch settlement");
                let d=&mut self.summary_dispatch;
                let r=d.records.get_mut(&(task_id.clone(),*source_revision)).context("Summary dispatch missing")?;
                ensure!(r.id==*id&&r.updated_sequence==*expected&&r.status==SummaryDispatchStatus::Intent&&d.open.remove(task_id),
                    "Summary dispatch settlement stale or already consumed");
                r.status=*status;r.updated_sequence=seq;
            }
        }
        Ok(())
    }
    /// Check on every SummaryCommit, including old replay: an already
    /// reserved source can be published ONLY by its one exact receipt. Old
    /// manually obtained summaries without any dispatch record still replay.
    pub(super) fn settle_summary_commit(&mut self,seq:u64,summary:&TaskSummary,dispatch_id:Option<&str>,permanent_title:bool)->Result<()> {
        let d=&mut self.summary_dispatch;
        match (d.records.get_mut(&key(&summary.source)),dispatch_id) {
            (None,None) if !d.open.contains(&summary.source.task_id)=>Ok(()),
            (Some(r),Some(id))=>{
                ensure!(permanent_title&&r.id==id&&r.source==summary.source&&r.profile==summary.profile
                    &&r.purpose==SummaryDispatchPurpose::DedicatedTaskProgress&&r.status==SummaryDispatchStatus::Intent
                    &&d.open.remove(&summary.source.task_id),"Summary commit does not match its unspent dispatch intent");
                r.status=SummaryDispatchStatus::Committed;r.updated_sequence=seq;Ok(())
            }
            _=>anyhow::bail!("Summary commit must consume its exact dispatch intent"),
        }
    }
    pub(super) fn recover_summary_dispatches(&self)->Vec<Action>{
        self.summary_dispatch.records.values().filter(|r|r.status==SummaryDispatchStatus::Intent)
            .map(|r|Action::SummaryDispatch{operation:settle(r,SummaryDispatchStatus::Uncertain)}).collect()
    }
}
fn settle(r:&SummaryDispatchRecord,status:SummaryDispatchStatus)->SummaryDispatchEvent{
    SummaryDispatchEvent::Settle{id:r.id.clone(),task_id:r.source.task_id.clone(),source_revision:r.source.source_revision,
        expected:r.updated_sequence,status}
}
impl StudyStore {
    /// Reserve the exact configured source before the host can spawn a worker.
    /// The existing owner guard must establish real current provider/profile
    /// and isolation consent; a journal intent cannot authorize that action.
    pub(crate) fn reserve_summary_dispatch(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,input:&SummaryInput,
        profile:&TaskSummaryProfile,guard:&dyn Fn()->bool)->Result<Option<SummaryDispatchRecord>> {
        self.healthy()?;
        ensure!(self.root==project.root().join("schedule")&&input.source.project_id==snapshot.id
            &&input.source.project_generation==snapshot.generation&&snapshot.summary_settings.as_ref().is_some_and(|s|&s.profile==profile)
            &&guard(),"Summary dispatch unavailable or revoked");
        let actual=self.summary_input(project,snapshot,&input.source.task_id)?.context("Summary dispatch source unavailable")?;
        ensure!(&actual==input,"Summary dispatch input changed");
        let k=key(&input.source);
        if self.state.summary_dispatch.records.contains_key(&k)||self.state.summary_dispatch.open.contains(&input.source.task_id){return Ok(None)}
        let event=SummaryDispatchEvent::Intent{id:id.into(),source:input.source.clone(),profile:profile.clone(),
            purpose:SummaryDispatchPurpose::DedicatedTaskProgress,input_sha256:digest(input)?};
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(vec![Action::SummaryDispatch{operation:event}],guard))?;
        self.state.summary_dispatch.records.get(&k).cloned().map(Some).context("Committed summary dispatch missing")
    }
    /// Local accounting only: no provider call and no success assertion.
    /// The current owner may retire an older exact source when project
    /// generation changed while the background worker was running.
    pub(crate) fn settle_summary_dispatch(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,record:&SummaryDispatchRecord,
        status:SummaryDispatchStatus)->Result<()> {
        self.healthy()?;
        ensure!(self.root==project.root().join("schedule")&&record.source.project_id==snapshot.id
            &&record.source.project_generation<=snapshot.generation&&self.state.summary_dispatch.records.get(&key(&record.source))==Some(record),
            "Summary dispatch settlement scope changed");
        project.try_with_reviewed_snapshot(snapshot,||self.append(vec![Action::SummaryDispatch{operation:settle(record,status)}]))
    }
    /// Sole runner shutdown accounting after its exact owned worker has
    /// returned and been joined. No current source/provider authority is
    /// claimed by this local uncertain settlement; no new request is sent.
    pub(crate) fn retire_joined_summary_dispatch(&mut self,record:&SummaryDispatchRecord)->Result<()> {
        self.healthy()?;
        ensure!(self.state.summary_dispatch.records.get(&key(&record.source))==Some(record),"Summary dispatch retirement changed");
        self.append(vec![Action::SummaryDispatch{operation:settle(record,SummaryDispatchStatus::Uncertain)}])
    }
    /// Exact owner-local receipt history; no source text or provider secret.
    /// An archived Intent is unresolved, never evidence the request was sent.
    pub fn summary_dispatch_history(&self,project:&StudyProject,snapshot:&ProjectSnapshot,task_id:&str,after:u64,limit:usize)->Result<Vec<SummaryDispatchRecord>> {
        self.healthy()?;
        ensure!(self.root==project.root().join("schedule")&&valid_id(task_id)&&(1..=128).contains(&limit)
            &&self.state.summary_dispatch.project_id.as_ref().is_none_or(|p|p==&snapshot.id),"Invalid summary dispatch page");
        project.try_with_reviewed_snapshot(snapshot,||{
            self.state.task(task_id)?;
            let range=(task_id.to_owned(),0)..=(task_id.to_owned(),u64::MAX);
            ensure!(self.state.summary_dispatch.records.range(range.clone()).all(|(_,r)|r.source.project_id==snapshot.id&&r.source.project_generation<=snapshot.generation),"Summary dispatch journal scope mismatch");
            Ok(self.state.summary_dispatch.records.range(range)
                .filter(|(_,r)|r.intent_sequence>after)
                .take(limit).map(|(_,r)|r.clone()).collect())
        })
    }
}
