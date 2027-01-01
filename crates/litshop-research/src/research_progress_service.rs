//! Owner-facing, read-only research progress application service. The server
//! resolves an already-authorized StudyProject; arbitrary request paths, raw
//! journal payloads, provider sessions, transcript bodies and writer handles
//! are never exported. Retain one opaque view per authorized client snapshot,
//! and invalidate it when the project/verified schedule head changes.
use crate::{
    effective_work::{EffectiveWorkStore,EffectiveWorkSummary,WorkCoverage,WorkQuery},
    study_project::{StudyProject,StudyAgentRole},
    study_scheduler::{StudyScheduleBinding,ProgressCapture,ProgressAttempt,RecordedDelegation,
        StudyDashboard,TaskStatus,TodoStatus,TaskAgentChoice,AttemptAgentReceipt,TaskTimeline},
};
use anyhow::{ensure,Result,Context};
use litshop_plugins::{
    turn_telemetry::{TurnTelemetryStore,TurnTelemetryRecord},
    turn_transcript::TurnTranscriptStore,
};
pub use litshop_plugins::turn_telemetry::{TurnStatistics,TurnOutcome,TokenBasis,ToolCounts};
pub use crate::task_projection_metadata::{AssignedRole,CommittedTaskSummary};
pub use crate::task_usage::ObservedExecution;
pub use crate::task_history::{TaskHistoryPage,TaskCompletionReceipt};
pub use crate::coordinator_history::{CoordinatorHistoryPage,HistoryCursor,HistoryOrigin,HistoryChunk,HistoryTelemetry,MAX_HISTORY_PAGE};
use serde::{Serialize,Deserialize};
use std::{collections::{BTreeMap,BTreeSet},fs};
use uuid::Uuid;

pub const MAX_PROGRESS_PAGE:usize=32;
pub const MAX_PROGRESS_PAGE_BYTES:usize=256*1024;
fn uuid(id:&str)->bool{Uuid::parse_str(id).is_ok_and(|u|!u.is_nil()&&u.to_string()==id)}
fn unavailable<T>(value:Result<T>)->Result<T>{value.map_err(|_|anyhow::anyhow!("Research progress unavailable or changed; reopen the project"))}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressScope {
    /// Server-owned opaque snapshot identity, not an authorization token.
    pub view_id:String,
    pub project_id:String,
    pub project_generation:u64,
    /// None only when the scheduler has never been initialized.
    pub schedule_revision:Option<u64>,
    pub schedule_sha256:Option<String>,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
pub struct ProgressCounts{pub done:usize,pub total:usize}
impl From<(usize,usize)> for ProgressCounts{fn from(v:(usize,usize))->Self{Self{done:v.0,total:v.1}}}

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum ArchiveAvailability{Available,Missing,Unavailable}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ProgressHeader{
    pub scope:ProgressScope,
    pub project_name:String,
    pub schedule_initialized:bool,
    pub schedule_title:Option<String>,
    /// Totals include retained invalidated tasks/items; progress excludes
    /// them per canonical scheduler rules. A 0/0 checklist isn't complete.
    pub total_tasks:usize,pub total_todos:usize,pub total_attempts:usize,
    pub task_progress:ProgressCounts,pub todo_progress:ProgressCounts,
    pub effective_work_archive:ArchiveAvailability,
    pub telemetry_archive:ArchiveAvailability,
    /// Bodies and original wire prompts/results require a separate,
    /// independently scoped owner-facing archive API; not implemented here.
    pub transcript_text_available:bool,
    pub graph_control:Option<GraphControlSummary>,
}
/// Durable saved policy only; never infer a live owner-process grant.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct GraphControlSummary {
    pub saved_revision:Option<u64>,pub saved_generation:Option<u64>,
    pub saved_grant:bool,pub topology:bool,pub task_rules:bool,pub role_template:bool,
    pub max_pins:Option<u8>,pub child_roles:Vec<StudyAgentRole>,pub pending_proposals:Vec<GraphProposalSummary>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct GraphProposalSummary {pub sequence:u64,pub source_turn:u64,pub base_revision:u64,pub edit_count:usize,pub pin_count:usize}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct TaskGraphPinSummary {pub project_generation:u64,pub graph_revision:u64}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct RoleReceipt{
    pub project_id:String,pub project_generation:u64,
    pub binding_id:String,pub binding_revision:u64,
    pub role:StudyAgentRole,pub name:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct AgentReceipt{
    pub profile_id:String,pub profile_revision:u64,pub profile_name:String,
    pub executable_sha256:String,pub prompt_sha256:String,
    /// Exact role receipt from the started attempt, never guessed from
    /// profile role flags, current role pool or task assignment.
    pub role:Option<RoleReceipt>,
    pub graph_revision:Option<u64>,
}
fn agent_receipt(receipt:&AttemptAgentReceipt,project:&str)->AgentReceipt{
    AgentReceipt{profile_id:receipt.profile_id.clone(),profile_revision:receipt.profile_revision,
        profile_name:receipt.profile_name.clone(),executable_sha256:receipt.executable_sha256.clone(),
        prompt_sha256:receipt.prompt_sha256.clone(),
        graph_revision:receipt.role.as_ref().filter(|r|r.project_id==project).and_then(|_|receipt.prompt_graph.as_ref().map(|g|g.revision)),
        role:receipt.role.as_ref().filter(|r|r.project_id==project).map(|r|RoleReceipt{
            project_id:r.project_id.clone(),project_generation:r.project_generation,binding_id:r.binding_id.clone(),
            binding_revision:r.binding_revision,role:r.role,name:r.name.clone(),
        })}
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct DelegationReceipt{
    pub event_revision:u64,pub parent_task_id:String,pub parent_attempt_id:String,
}
impl From<&RecordedDelegation> for DelegationReceipt{fn from(r:&RecordedDelegation)->Self{
    Self{event_revision:r.event_revision,parent_task_id:r.parent_task_id.clone(),parent_attempt_id:r.parent_attempt_id.clone()}
}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct TaskTimes{
    pub created_ms:u64,pub updated_ms:u64,pub attempt_count:u64,
    pub last_run:Option<String>,pub claimed_ms:Option<u64>,
    pub started_ms:Option<u64>,pub ended_ms:Option<u64>,pub invalidated_ms:Option<u64>,
}
impl From<&TaskTimeline> for TaskTimes{fn from(t:&TaskTimeline)->Self{
    Self{created_ms:t.created_ms,updated_ms:t.updated_ms,attempt_count:t.attempt_count,
        last_run:t.last_run.clone(),claimed_ms:t.claimed_ms,started_ms:t.started_ms,
        ended_ms:t.ended_ms,invalidated_ms:t.invalidated_ms}
}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct MeasuredWork{
    pub attempt_id:String,pub coverage:WorkCoverage,
    /// Measured union of local tool intervals only if a single clock epoch;
    /// None for multiple clocks. Never infer from wall time or tokens.
    pub measured_ms:Option<u64>,pub observed_intervals:usize,pub clock_epochs:usize,
    pub agent_time_unknown:bool,
}
fn work_receipt(run:&str,value:&EffectiveWorkSummary)->MeasuredWork{
    MeasuredWork{attempt_id:run.into(),coverage:value.coverage,measured_ms:value.measured_ms,
        observed_intervals:value.observed_intervals,clock_epochs:value.per_clock_ms.len(),
        agent_time_unknown:value.agent_time_unknown}
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct RecordedTurnStatistics{
    pub attempt_id:String,pub session_epoch:String,pub turn:u64,pub telemetry_id:String,
    pub project_generation:u64,pub started_ms:u64,pub ended_ms:u64,pub outcome:TurnOutcome,
    /// Latest linked physical turn, not a logical-attempt total or a live
    /// model rate. The canonical stats type distinguishes unknown/observed.
    pub statistics:TurnStatistics,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct TaskProjection{
    pub id:String,pub revision:u64,pub title:String,pub parent_id:Option<String>,
    /// Actual first committed generated title (never replaces authored title).
    #[serde(skip_serializing_if="Option::is_none")]
    pub permanent_title:Option<String>,
    pub dependencies:Vec<String>,pub blocked_by:Vec<String>,pub status:TaskStatus,pub result_usable:bool,
    pub active_run:Option<String>,pub times:TaskTimes,pub todo_progress:ProgressCounts,
    pub assigned_agent:Option<TaskAgentChoice>,pub actual_attempt_agent:Option<AgentReceipt>,
    pub assigned_role:Option<AssignedRole>,
    pub committed_summary:Option<CommittedTaskSummary>,
    pub delegation:Option<DelegationReceipt>,
    pub effective_work:Option<MeasuredWork>,
    pub latest_recorded_turn:Option<RecordedTurnStatistics>,
    pub execution:Option<ObservedExecution>,
    pub graph_pin:Option<TaskGraphPinSummary>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct TodoProjection{
    pub id:String,pub task_id:String,pub title:String,pub revision:u64,pub status:TodoStatus,
    pub created_ms:u64,pub updated_ms:u64,pub started_ms:Option<u64>,
    pub ended_ms:Option<u64>,pub invalidated_ms:Option<u64>,pub invalidated_reason:Option<String>,
    /// Only actual explicitly item-bound receipts for the projected attempt.
    pub effective_work:Option<MeasuredWork>,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct AttemptProjection{
    pub task_id:String,pub attempt_id:String,pub claim_revision:u64,pub status:TaskStatus,
    pub claimed_ms:u64,pub started_ms:Option<u64>,pub ended_ms:Option<u64>,
    pub actual_agent:Option<AgentReceipt>,
    /// For the timeline's latest run only in this slice. Older attempts have
    /// no inferred measurements; absence is intentionally null.
    pub effective_work:Option<MeasuredWork>,
    pub latest_recorded_turn:Option<RecordedTurnStatistics>,
    pub execution:Option<ObservedExecution>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum ProgressPageKind{Tasks,Todos{task_id:Option<String>},Attempts{task_id:String}}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressCursor{
    pub view_id:String,pub kind:ProgressPageKind,pub next_offset:usize,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProgressPageRequest{
    pub scope:ProgressScope,pub kind:ProgressPageKind,pub cursor:Option<ProgressCursor>,pub limit:usize,
}
#[derive(Clone,Debug,PartialEq,Serialize)]
#[serde(tag="kind",content="rows",rename_all="snake_case")]
pub enum ProgressRows{Tasks(Vec<TaskProjection>),Todos(Vec<TodoProjection>),Attempts(Vec<AttemptProjection>)}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct ProgressPage{
    pub scope:ProgressScope,pub rows:ProgressRows,pub total:usize,pub next:Option<ProgressCursor>,
}

#[derive(Clone,Debug,Serialize)]
pub struct ProgressEventsPage {
    pub scope:ProgressScope,
    pub after_sequence:u64,
    pub high_water_sequence:u64,
    pub discarded_through:u64,
    pub history_gap:bool,
    pub rows:Vec<crate::study_scheduler::ProgressEvent>,
    pub next_after_sequence:Option<u64>,
}

pub struct ResearchHandoffRow{
    pub direction:crate::study_scheduler::HandoffDirection,
    pub summary:crate::study_scheduler::HandoffProgressSummary,
    pub payload:Option<crate::study_scheduler::HandoffSubmission>,
}
pub struct ResearchHandoffPage{
    pub scope:ProgressScope,pub participant:String,pub rows:Vec<ResearchHandoffRow>,pub next_after_sequence:Option<u64>,
}
pub use crate::research_evidence_view::{ReferenceEvidenceRow,ClaimEvidenceRow};
pub enum ResearchEvidenceRows{References(Vec<ReferenceEvidenceRow>),Claims(Vec<ClaimEvidenceRow>)}
pub struct ResearchEvidencePage{
    pub scope:ProgressScope,pub rows:ResearchEvidenceRows,pub total:usize,pub next_offset:Option<usize>,
}
pub struct ResearchBoardSignalsPage {
    pub scope:ProgressScope,pub after_sequence:u64,pub high_water_sequence:u64,
    pub rows:Vec<ResearchHandoffRow>,pub next_after_sequence:Option<u64>,
}


// Intentionally not serializable, not Debug, and not a filesystem grant.
// A server must hold it under the already authenticated owner's context,
// rather than reconstructing it from arbitrary RPC-supplied IDs or paths.
pub struct ResearchProgressView{
    project:StudyProject,
    schedule:Option<(StudyScheduleBinding,(u64,String))>,
    header:ProgressHeader,
    tasks:Vec<TaskProjection>,
    todos:Vec<TodoProjection>,
    attempts:Vec<AttemptProjection>,
    events:Vec<crate::study_scheduler::ProgressEvent>,
    events_discarded_through:u64,
    coordinator:Option<crate::study_scheduler::CoordinatorProgress>,
    coordinator_history:Option<crate::coordinator_history::CoordinatorHistory>,
    task_history_attempts:Vec<ProgressAttempt>,
    task_history_archives:Option<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>,
    task_history:Option<crate::task_history::TaskHistory>,
    handoffs:Vec<crate::study_scheduler::HandoffProgressSummary>,
    evidence_snapshot:crate::study_project::StudySnapshot,
    claims:Vec<crate::claim_assessment::ClaimAssessmentRecord>,
    claim_counts:BTreeMap<String,u32>,
}

fn no_schedule(project:&StudyProject)->Result<bool>{
    match fs::symlink_metadata(project.root().join("schedule")){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(true),
        Ok(_)=>Ok(false),
        Err(e)=>Err(e.into()),
    }
}
fn actual_turn(project:&str,generation:u64,task:&str,run:&str,agent:&AttemptAgentReceipt,r:&TurnTelemetryRecord,
    transcripts:&TurnTranscriptStore)->Option<RecordedTurnStatistics>{
    if r.local_session_id!=run||r.profile_id!=agent.profile_id||r.profile_revision!=agent.profile_revision
        ||r.executable_sha256!=agent.executable_sha256{return None;}
    let epoch=r.session_epoch.as_deref()?;
    let t=transcripts.read(epoch,r.turn).ok()?;
    let scope=&t.start.scope;
    let transcript_generation=scope.project_revision.filter(|g|*g>0&&*g<=generation)?;
    if let Some(role)=&agent.role{
        if role.project_id!=project||role.project_generation!=transcript_generation{return None;}
    }
    let terminal=t.terminal.as_ref()?;
    if t.start.local_id!=run||t.start.session_epoch!=epoch||t.start.turn!=r.turn
        ||scope.project_id.as_deref()!=Some(project)||scope.task_id.as_deref()!=Some(task)
        ||scope.task_attempt_id.as_deref()!=Some(run)||terminal.telemetry_id.as_deref()!=Some(r.id.as_str())
        ||terminal.outcome!=r.outcome{return None;}
    Some(RecordedTurnStatistics{attempt_id:run.into(),session_epoch:epoch.into(),turn:r.turn,
        telemetry_id:r.id.clone(),project_generation:transcript_generation,
        started_ms:r.started_at_unix_ms,ended_ms:r.ended_at_unix_ms,outcome:r.outcome,statistics:r.statistics.clone()})
}
fn metrics(project:&str,generation:u64,dash:&StudyDashboard,
    attempts:&[ProgressAttempt],archives:Result<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>)
    ->(ArchiveAvailability,BTreeMap<String,RecordedTurnStatistics>,crate::task_usage::UsageProjection){
    let (telemetry,transcripts)=match archives{
        Ok((Some(t),Some(a)))=>(t,a),
        Ok(_)=>return (ArchiveAvailability::Missing,BTreeMap::new(),Default::default()),
        Err(_)=>return (ArchiveAvailability::Unavailable,BTreeMap::new(),Default::default()),
    };
    let runs=dash.timelines.values().filter_map(|t|t.last_run.clone()).collect::<BTreeSet<_>>();
    let Ok(records)=telemetry.latest_for_sessions(&runs)else{return (ArchiveAvailability::Unavailable,BTreeMap::new(),Default::default());};
    let result=dash.timelines.iter().filter_map(|(task,t)|{
        let run=t.last_run.as_deref()?;let agent=t.last_agent.as_ref()?;
        let record=records.get(run)?;
        actual_turn(project,generation,task,run,agent,record,&transcripts).map(|stats|(task.clone(),stats))
    }).collect();
    // Independent aggregate scan; fail closed and preserve the latest linked
    // receipt even when the old archive exceeds its aggregate budget.
    match crate::task_usage::collect(project,generation,attempts,&telemetry,&transcripts){
        Ok(usage)=>(ArchiveAvailability::Available,result,usage),
        Err(_)=>(ArchiveAvailability::Unavailable,result,Default::default()),
    }
}
fn work_metrics(project:&StudyProject,dash:&StudyDashboard)->(ArchiveAvailability,BTreeMap<WorkQuery,EffectiveWorkSummary>){
    let mut queries=BTreeSet::new();
    for t in &dash.schedule.tasks{
        let Some(run)=dash.timelines.get(&t.id).and_then(|r|r.last_run.as_ref())else{continue;};
        if matches!(t.status,TaskStatus::Pending|TaskStatus::Claimed)||t.status.is_active()&&t.active_run.as_ref()!=Some(run){continue;}
        queries.insert(WorkQuery{task_id:t.id.clone(),attempt_id:run.clone(),item_id:None});
    }
    for item in &dash.todos{
        if let Some(run)=dash.timelines.get(&item.task_id).and_then(|r|r.last_run.as_ref()){
            let task=WorkQuery{task_id:item.task_id.clone(),attempt_id:run.clone(),item_id:None};
            if queries.contains(&task){queries.insert(WorkQuery{item_id:Some(item.id.clone()),..task});}
        }
    }
    match EffectiveWorkStore::open(project).and_then(|store|store.summaries(&queries)){
        Ok(values)=>(ArchiveAvailability::Available,values),
        Err(_)=>(ArchiveAvailability::Unavailable,BTreeMap::new()),
    }
}
fn lookup_work(dash:&StudyDashboard,work:&BTreeMap<WorkQuery,EffectiveWorkSummary>,task:&str,item:Option<&str>)->Option<MeasuredWork>{
    let run=dash.timelines.get(task)?.last_run.as_ref()?;
    let value=work.get(&WorkQuery{task_id:task.into(),attempt_id:run.clone(),item_id:item.map(str::to_owned)})?;
    (value.coverage!=WorkCoverage::Unknown).then(||work_receipt(run,value))
}
fn attempt_row(project:&str,dash:&StudyDashboard,a:&ProgressAttempt,work:&BTreeMap<WorkQuery,EffectiveWorkSummary>,
    statistics:&BTreeMap<String,RecordedTurnStatistics>,usage:&crate::task_usage::UsageProjection)->AttemptProjection{
    let latest=dash.timelines.get(&a.task_id).and_then(|t|t.last_run.as_deref())==Some(a.attempt_id.as_str());
    AttemptProjection{task_id:a.task_id.clone(),attempt_id:a.attempt_id.clone(),claim_revision:a.claim_revision,
        status:a.status,claimed_ms:a.claimed_ms,started_ms:a.started_ms,ended_ms:a.ended_ms,
        actual_agent:a.agent.as_ref().map(|agent|agent_receipt(agent,project)),
        effective_work:latest.then(||lookup_work(dash,work,&a.task_id,None)).flatten(),
        latest_recorded_turn:statistics.get(&a.task_id).filter(|t|latest&&t.attempt_id==a.attempt_id).cloned(),
        execution:usage.attempts.get(&a.attempt_id).cloned()}
}

impl ResearchProgressView{
    /// Host-only: project already resolved under authenticated owner scope;
    /// no remote request can select an arbitrary directory. Discovery never
    /// creates a scheduler, telemetry archive, provider or workspace.
    pub fn open(project:&StudyProject,expected_project_id:&str,expected_generation:u64,current:&dyn Fn()->bool)->Result<Self>{
        Self::capture(project,expected_project_id,expected_generation,current,||Ok((
            TurnTelemetryStore::device_existing()?,TurnTranscriptStore::device_existing()?
        )))
    }
    /// Explicit owner-reviewed *local* archive base supplied by a trusted
    /// application startup path, never a serialized request argument. Absent
    /// base leaves telemetry unavailable; no home/config probing or writes.
    pub fn open_reviewed_archive(project:&StudyProject,expected_project_id:&str,expected_generation:u64,
        archive_base:Option<&std::path::Path>,current:&dyn Fn()->bool)->Result<Self>{
        Self::capture(project,expected_project_id,expected_generation,current,||{
            let base=archive_base.context("Reviewed progress archive unavailable")?;
            Ok((TurnTelemetryStore::open_existing(base)?,TurnTranscriptStore::open_existing(base)?))
        })
    }
    fn capture(project:&StudyProject,expected_project_id:&str,expected_generation:u64,current:&dyn Fn()->bool,
        archives:impl FnOnce()->Result<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>)->Result<Self>{
        ensure!(uuid(expected_project_id)&&expected_generation>0&&current(),"Invalid or cancelled progress scope");
        let project_state=unavailable(project.snapshot())?;
        ensure!(project_state.id==expected_project_id&&project_state.generation==expected_generation,"Research project changed; refresh progress");
        let absent=unavailable(no_schedule(project))?;
        let mut view=Self{project:project.clone(),schedule:None,header:ProgressHeader{
            scope:ProgressScope{view_id:Uuid::new_v4().to_string(),project_id:project_state.id.clone(),
                project_generation:project_state.generation,schedule_revision:None,schedule_sha256:None},
            project_name:project_state.name.clone(),schedule_initialized:false,schedule_title:None,
            total_tasks:0,total_todos:0,total_attempts:0,task_progress:(0,0).into(),todo_progress:(0,0).into(),
            effective_work_archive:ArchiveAvailability::Missing,telemetry_archive:ArchiveAvailability::Missing,transcript_text_available:false,graph_control:None,
        },tasks:vec![],todos:vec![],attempts:vec![],events:vec![],events_discarded_through:0,coordinator:None,coordinator_history:None,task_history_attempts:vec![],task_history_archives:None,task_history:None,handoffs:vec![],evidence_snapshot:project_state.clone(),claims:vec![],claim_counts:BTreeMap::new()};
        if !absent{
            let binding=unavailable(StudyScheduleBinding::open(&project.root().join("schedule")))?;
            let ProgressCapture{dashboard,stamp,attempts,delegations,events,events_discarded_through,summary_source_revisions,coordinator,coordinator_actors,handoffs,graph_pins,graph_scope,pending_graph_proposals,claims}=unavailable(binding.capture_progress())?;
            view.events=events;view.events_discarded_through=events_discarded_through;
            ensure!(handoffs.iter().all(|r|r.project_id==project_state.id&&r.project_generation<=project_state.generation),"Handoff journal scope mismatch");
            view.handoffs=handoffs;
            ensure!(claims.len()<=1024&&claims.iter().all(|r|r.request.project_id==project_state.id&&r.request.project_generation<=project_state.generation&&r.created_seq>0&&r.updated_seq>=r.created_seq&&r.updated_seq<=stamp.0),"Foreign claim journal");
            for r in &claims{*view.claim_counts.entry(r.request.reference_id.clone()).or_default()+=1;}
            view.claims=claims;
            if let Some(record)=graph_scope.as_ref(){ensure!(record.project_id==project_state.id&&record.generation<=project_state.generation,"Graph scope journal mismatch");}
            ensure!(pending_graph_proposals.keys().all(|(id,g)|id==&project_state.id&&*g<=project_state.generation),"Graph proposal journal mismatch");
            let mut pending_graph_proposals=pending_graph_proposals.get(&(project_state.id.clone(),project_state.generation)).cloned().unwrap_or_default();
            pending_graph_proposals.sort_unstable_by_key(|p|p.sequence);
            if graph_scope.is_some()||!pending_graph_proposals.is_empty()||!graph_pins.is_empty(){
                let policy=graph_scope.as_ref().and_then(|r|r.policy.as_ref());
                view.header.graph_control=Some(GraphControlSummary{
                    saved_revision:graph_scope.as_ref().map(|r|r.revision),saved_generation:graph_scope.as_ref().map(|r|r.generation),
                    saved_grant:policy.is_some(),topology:policy.is_some_and(|p|p.topology),task_rules:policy.is_some_and(|p|p.task_rules),
                    role_template:policy.is_some_and(|p|p.role_template),max_pins:policy.map(|p|p.max_pins),
                    child_roles:policy.map(|p|p.children.iter().map(|b|b.role).collect()).unwrap_or_default(),
                    pending_proposals:pending_graph_proposals,
                });
            }
            ensure!(graph_pins.values().all(|p|p.project_id==project_state.id&&p.project_generation<=project_state.generation),"Graph pin journal mismatch");
            ensure!(coordinator.as_ref().is_none_or(|m|m.project_id==project_state.id),"Coordinator journal scope mismatch");
            view.coordinator=coordinator;
            ensure!(current(),"Progress request cancelled");
            let (work_state,work)=work_metrics(project,&dashboard);
            ensure!(current(),"Progress request cancelled");
            let archives=archives();
            view.task_history_attempts=attempts.clone();
            view.task_history_archives=archives.as_ref().ok().cloned();
            if let Some(main)=view.coordinator.as_ref(){
                // Retain only reviewed archive handles. Do not read private
                // conversation text until the owner opens this exact history.
                let source=archives.as_ref().map(|(t,a)|(t.clone(),a.clone())).map_err(|_|anyhow::anyhow!("Archive unavailable"));
                view.coordinator_history=Some(crate::coordinator_history::CoordinatorHistory::new(&project_state.id,project_state.generation,main,coordinator_actors,source));
            }
            let (telemetry_state,statistics,usage)=metrics(&project_state.id,project_state.generation,&dashboard,&attempts,archives);
            view.header.scope.schedule_revision=Some(stamp.0);view.header.scope.schedule_sha256=Some(stamp.1.clone());
            view.header.schedule_initialized=true;view.header.schedule_title=Some(dashboard.schedule.title.clone());
            view.header.task_progress=dashboard.task_progress().into();view.header.todo_progress=dashboard.todo_progress(None).into();
            view.header.total_tasks=dashboard.schedule.tasks.len();view.header.total_todos=dashboard.todos.len();view.header.total_attempts=attempts.len();
            view.header.effective_work_archive=work_state;view.header.telemetry_archive=telemetry_state;
            // Compute all checklist counts in one pass rather than N tasks ×
            // M TODOs; canonical policy excludes invalidated tasks/items.
            let active=dashboard.schedule.tasks.iter().filter(|t|t.status!=TaskStatus::Invalidated).map(|t|t.id.as_str()).collect::<BTreeSet<_>>();
            let mut progress=BTreeMap::<&str,(usize,usize)>::new();
            for item in &dashboard.todos{
                if item.status!=TodoStatus::Invalidated&&active.contains(item.task_id.as_str()){
                    let count=progress.entry(&item.task_id).or_default();count.1+=1;count.0+=usize::from(item.status==TodoStatus::Done);
                }
            }
            for t in &dashboard.schedule.tasks{
                let timeline=dashboard.timelines.get(&t.id).context("Canonical attempt timeline unavailable")?;
                view.tasks.push(TaskProjection{id:t.id.clone(),revision:t.revision,title:t.title.clone(),parent_id:t.parent_id.clone(),
                    permanent_title:dashboard.permanent_task_titles.get(&t.id).cloned(),
                    dependencies:t.dependencies.clone(),blocked_by:t.blocked_by.clone(),status:t.status,result_usable:t.result_usable,
                    active_run:t.active_run.clone(),times:timeline.into(),todo_progress:progress.get(t.id.as_str()).copied().unwrap_or_default().into(),
                    assigned_agent:t.assigned_agent.clone(),actual_attempt_agent:timeline.last_agent.as_ref().map(|a|agent_receipt(a,&project_state.id)),
                    assigned_role:crate::task_projection_metadata::assigned_role(&project_state,t),
                    committed_summary:crate::task_projection_metadata::committed_summary(&project_state,t,timeline,
                        summary_source_revisions.get(&t.id).copied(),dashboard.task_summaries.get(&t.id)),
                    delegation:delegations.get(&t.id).map(Into::into),effective_work:lookup_work(&dashboard,&work,&t.id,None),
                    latest_recorded_turn:statistics.get(&t.id).cloned(),execution:usage.tasks.get(&t.id).cloned(),
                    graph_pin:graph_pins.get(&t.id).map(|p|TaskGraphPinSummary{project_generation:p.project_generation,graph_revision:p.graph.revision})});
            }
            view.todos=dashboard.todos.iter().map(|t|TodoProjection{id:t.id.clone(),task_id:t.task_id.clone(),title:t.title.clone(),
                revision:t.revision,status:t.status,created_ms:t.created_ms,updated_ms:t.updated_ms,started_ms:t.started_ms,ended_ms:t.ended_ms,
                invalidated_ms:t.invalidated_ms,invalidated_reason:t.invalidated_reason.clone(),effective_work:lookup_work(&dashboard,&work,&t.task_id,Some(&t.id))}).collect();
            view.attempts=attempts.iter().map(|a|attempt_row(&project_state.id,&dashboard,a,&work,&statistics,&usage)).collect();
            view.schedule=Some((binding,stamp));
        }
        view.check_current(current)?;
        Ok(view)
    }
    fn check_current(&self,current:&dyn Fn()->bool)->Result<()>{
        ensure!(current(),"Progress request cancelled");
        let p=unavailable(self.project.snapshot())?;
        ensure!(p.id==self.header.scope.project_id&&p.generation==self.header.scope.project_generation,
            "Research project changed; refresh progress");
        let same=match &self.schedule{
            Some((binding,stamp))=>unavailable(binding.progress_head_matches(stamp))?,
            None=>unavailable(no_schedule(&self.project))?,
        };
        let p_after=unavailable(self.project.snapshot())?;
        ensure!(same&&p_after.id==p.id&&p_after.generation==p.generation&&current(),"Progress snapshot changed; refresh progress");
        Ok(())
    }
    /// Read only the verified frozen event suffix. A gap is explicit and
    /// must establish a fresh baseline, never animate omitted/replayed rows.
    /// Advance to high_water_sequence only after the final page.
    pub fn progress_events(&self,scope:&ProgressScope,after:u64,limit:usize,current:&dyn Fn()->bool)->Result<ProgressEventsPage>{
        self.progress_events_with_coordinator(scope,after,limit,false,current)
    }
    pub fn progress_events_with_coordinator(&self,scope:&ProgressScope,after:u64,limit:usize,include_coordinator:bool,current:&dyn Fn()->bool)->Result<ProgressEventsPage>{
        ensure!(scope==&self.header.scope&&(1..=MAX_PROGRESS_PAGE).contains(&limit),"Invalid progress event scope or page limit");
        self.check_current(current)?;
        let high=scope.schedule_revision.unwrap_or(0);
        ensure!(after<=high,"Event watermark exceeds verified head");
        let start=self.events.partition_point(|row|row.sequence<=after);
        // Old clients retain the old task-only stream; omitted main events
        // still consume true journal sequence numbers. Filter before paging.
        let mut visible=self.events[start..].iter().filter(|r|include_coordinator||r.coordinator_conversation_id.is_none());
        let rows=visible.by_ref().take(limit).cloned().collect::<Vec<_>>();
        let next=if visible.next().is_some(){rows.last().map(|row|row.sequence)}else{None};
        let page=ProgressEventsPage{scope:scope.clone(),after_sequence:after,high_water_sequence:high,
            discarded_through:self.events_discarded_through,history_gap:after<self.events_discarded_through,
            rows,next_after_sequence:next};
        ensure!(serde_json::to_vec(&page)?.len()<=MAX_PROGRESS_PAGE_BYTES,"Progress event page exceeds budget");
        self.check_current(current)?;Ok(page)
    }
    /// Same immutable canonical journal capture as the task/TODO pages.
    /// Main absence is explicit; durable Active observation is not a live
    /// process status. Only trusted local adapter projects this snapshot.
    pub fn coordinator(&self,scope:&ProgressScope,current:&dyn Fn()->bool)->Result<Option<&crate::study_scheduler::CoordinatorProgress>>{
        ensure!(scope==&self.header.scope,"Coordinator progress view mismatch");
        self.check_current(current)?;
        Ok(self.coordinator.as_ref())
    }
    pub fn coordinator_history(&mut self,scope:&ProgressScope,conversation:&str,expected_revision:u64,cursor:Option<HistoryCursor>,limit:usize,current:&dyn Fn()->bool)->Result<CoordinatorHistoryPage>{
        ensure!(scope==&self.header.scope,"Coordinator history scope changed");
        self.check_current(current)?;
        let main=self.coordinator.as_ref().context("Coordinator missing")?;
        ensure!(main.conversation_id==conversation&&main.revision==expected_revision,"Coordinator history identity changed");
        let mut page=unavailable(self.coordinator_history.as_mut().context("Coordinator archive unavailable")?.page(main,cursor,limit))?;
        crate::archive_history::enrich_coordinator_history(&self.project,&mut page)?;
        self.check_current(current)?;
        Ok(page)
    }
    pub fn task_history(&mut self,scope:&ProgressScope,task_id:&str,attempt_id:&str,claim_revision:u64,
        cursor:Option<HistoryCursor>,limit:usize,current:&dyn Fn()->bool)->Result<TaskHistoryPage>{
        ensure!(scope==&self.header.scope,"Task history scope changed");
        self.check_current(current)?;
        let attempt=self.task_history_attempts.iter().find(|a|a.task_id==task_id&&a.attempt_id==attempt_id&&a.claim_revision==claim_revision)
            .context("Task/attempt selection is not in this canonical view")?;
        if self.project.root().join("history.sqlite3").try_exists()?{
            let (schedule,stamp)=self.schedule.as_ref().context("Task history schedule unavailable")?;
            let completion=unavailable(schedule.task_completion(attempt,stamp))?;
            if let Some(page)=crate::archive_history::portable_task_page(&self.project,attempt,completion,cursor.clone(),limit)?{
                self.check_current(current)?;return Ok(page)
            }
        }
        if self.task_history.as_ref().is_none_or(|h|h.key()!=(task_id,attempt_id,claim_revision)){
            ensure!(cursor.is_none(),"Task history continuation selection changed");
            let archives=self.task_history_archives.clone().context("Task history archive unavailable");
            let (schedule,stamp)=self.schedule.as_ref().context("Task history schedule unavailable")?;
            let completion=unavailable(schedule.task_completion(attempt,stamp))?;
            self.task_history=Some(crate::task_history::TaskHistory::new(&scope.project_id,scope.project_generation,attempt.clone(),archives,completion));
        }
        let page=unavailable(self.task_history.as_ref().context("Task history unavailable")?.page(cursor,limit))?;
        self.check_current(current)?;Ok(page)
    }
    /// Owner-scoped side history, bounded metadata cards or exactly one
    /// lazily selected original payload. No journal or ACP writer.
    pub fn handoff_history(&self,scope:&ProgressScope,participant:&str,after:u64,limit:usize,event_id:Option<&str>,result_guard:&litshop_plugins::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<ResearchHandoffPage>{
        ensure!(scope==&self.header.scope&&uuid(participant)&&(1..=32).contains(&limit)&&event_id.is_none_or(|v|uuid(v)&&after==0&&limit==1),"Invalid handoff history view or selection");
        self.check_current(current)?;
        ensure!(self.tasks.iter().any(|t|t.id==participant)||self.coordinator.as_ref().is_some_and(|m|m.conversation_id==participant),"Unknown handoff participant");
        let mut rows=self.handoffs.iter().filter(|r|r.sequence>after&&r.direction(participant).is_some()&&event_id.is_none_or(|id|r.event_id==id));
        let mut result=Vec::new();
        for summary in rows.by_ref().take(limit){
            result_guard.check_json(&serde_json::to_value(summary)?)?;
            let payload=if event_id.is_some(){
                let (schedule,stamp)=self.schedule.as_ref().context("Handoff schedule unavailable")?;
                let payload=unavailable(schedule.handoff_payload(summary,stamp))?;
                result_guard.check_json(&serde_json::to_value(&payload)?)?;Some(payload)
            }else{None};
            result.push(ResearchHandoffRow{direction:summary.direction(participant).unwrap(),summary:summary.clone(),payload});
        }
        ensure!(event_id.is_none()||result.len()==1,"Handoff event not in participant's history");
        let next_after_sequence=if rows.next().is_some(){result.last().map(|r|r.summary.sequence)}else{None};
        self.check_current(current)?;
        Ok(ResearchHandoffPage{scope:scope.clone(),participant:participant.into(),rows:result,next_after_sequence})
    }
    /// Exact current-project graph signal enqueue events only. The immutable
    /// retained handoff summaries are already captured with the journal head;
    /// never reopen a scheduler, scan participants or retrieve a payload.
    /// Evidence status is explicitly requested for this already-reviewed
    /// project only. No per-card scans and no raw transcript/quote body.
    pub fn research_evidence(&self,scope:&ProgressScope,claims:bool,offset:usize,limit:usize,guard:&litshop_plugins::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<ResearchEvidencePage>{
        ensure!(scope==&self.header.scope&&(1..=16).contains(&limit),"Invalid evidence scope or limit");self.check_current(current)?;
        let total=if claims{self.claims.len()}else{self.evidence_snapshot.references.len()};
        ensure!(offset<=total,"Evidence page offset exceeds view");let end=offset.saturating_add(limit).min(total);
        let rows=if claims{
            ResearchEvidenceRows::Claims(self.claims[offset..end].iter().map(|r|{ensure!(current(),"Evidence read revoked");crate::research_evidence_view::claim_row(&self.project,&self.evidence_snapshot,r,guard)}).collect::<Result<_>>()?)
        }else{
            ResearchEvidenceRows::References(self.evidence_snapshot.references[offset..end].iter().map(|r|{ensure!(current(),"Evidence read revoked");crate::research_evidence_view::reference_row(&self.project,&self.evidence_snapshot,r,*self.claim_counts.get(&r.id).unwrap_or(&0),guard)}).collect::<Result<_>>()?)
        };
        self.check_current(current)?;Ok(ResearchEvidencePage{scope:scope.clone(),rows,total,next_offset:(end<total).then_some(end)})
    }
    pub fn board_signals(&self,scope:&ProgressScope,after:u64,limit:usize,result_guard:&litshop_plugins::execution_result_guard::ResultGuard,current:&dyn Fn()->bool)->Result<ResearchBoardSignalsPage>{
        ensure!(scope==&self.header.scope&&(1..=32).contains(&limit),"Invalid board signal scope or limit");
        let high=scope.schedule_revision.context("Board signal journal unavailable")?;
        ensure!(after<=high,"Board signal cursor exceeds current view");
        self.check_current(current)?;
        let offset=self.handoffs.partition_point(|row|row.sequence<=after);
        let mut rows=self.handoffs[offset..].iter().filter(|r|r.route.is_some()&&r.project_id==scope.project_id&&r.project_generation==scope.project_generation);
        let mut result=Vec::new();
        for summary in rows.by_ref().take(limit){
            ensure!(summary.sequence<=high&&summary.revision<=high,"Board signal outside captured journal");
            result_guard.check_json(&serde_json::to_value(summary)?)?;
            result.push(ResearchHandoffRow{direction:crate::study_scheduler::HandoffDirection::Outgoing,summary:summary.clone(),payload:None});
        }
        let next_after_sequence=if rows.next().is_some(){result.last().map(|r|r.summary.sequence)}else{None};
        self.check_current(current)?;
        Ok(ResearchBoardSignalsPage{scope:scope.clone(),after_sequence:after,high_water_sequence:high,rows:result,next_after_sequence})
    }
    pub fn header(&self,current:&dyn Fn()->bool)->Result<ProgressHeader>{
        self.check_current(current)?;Ok(self.header.clone())
    }
    /// Each page belongs to exactly this server-side view, same canonical
    /// project generation and journal head. No filesystem/user paths accepted.
    pub fn page(&self,request:ProgressPageRequest,current:&dyn Fn()->bool)->Result<ProgressPage>{
        ensure!(request.scope==self.header.scope&&(1..=MAX_PROGRESS_PAGE).contains(&request.limit),"Invalid progress page scope or limit");
        let offset=if let Some(cursor)=request.cursor.as_ref(){
            ensure!(cursor.view_id==request.scope.view_id&&cursor.kind==request.kind&&cursor.next_offset>0,"Invalid progress page cursor");
            cursor.next_offset
        }else{0};
        let check_task=|task:&str|->Result<()>{
            ensure!(uuid(task)&&self.tasks.iter().any(|t|t.id==task),"Unknown task in progress scope");Ok(())
        };
        self.check_current(current)?;
        let (rows,total,n)=match &request.kind{
            ProgressPageKind::Tasks=>{
                let (v,total)=bounded_rows(self.tasks.iter(),offset,request.limit)?;
                let n=v.len();(ProgressRows::Tasks(v),total,n)
            }
            ProgressPageKind::Todos{task_id}=>{
                if let Some(task)=task_id{check_task(task)?;}
                let (v,total)=bounded_rows(self.todos.iter().filter(|t|task_id.as_ref().is_none_or(|id|id==&t.task_id)),offset,request.limit)?;
                let n=v.len();(ProgressRows::Todos(v),total,n)
            }
            ProgressPageKind::Attempts{task_id}=>{
                check_task(task_id)?;
                let (v,total)=bounded_rows(self.attempts.iter().filter(|t|&t.task_id==task_id),offset,request.limit)?;
                let n=v.len();(ProgressRows::Attempts(v),total,n)
            }
        };
        let end=offset.checked_add(n).context("Invalid progress page offset")?;
        let page=ProgressPage{scope:request.scope.clone(),rows,total,next:(end<total).then(||ProgressCursor{
            view_id:request.scope.view_id,kind:request.kind,next_offset:end,
        })};
        ensure!(serde_json::to_vec(&page)?.len()<=MAX_PROGRESS_PAGE_BYTES,"Progress page response exceeds budget");
        self.check_current(current)?;
        Ok(page)
    }
}
fn bounded_rows<'a,T:Clone+Serialize+'a>(rows:impl Iterator<Item=&'a T>+Clone,offset:usize,limit:usize)->Result<(Vec<T>,usize)>{
    let total=rows.clone().count();
    ensure!(offset<=total,"Invalid progress offset");
    let mut out=vec![];let mut bytes=4096usize; // reserves typed page envelope
    for row in rows.skip(offset).take(limit){
        let len=serde_json::to_vec(row)?.len();
        let next=bytes.checked_add(len+1).context("Progress row budget overflow")?;
        if next>MAX_PROGRESS_PAGE_BYTES{ensure!(!out.is_empty(),"Progress row exceeds response budget");break;}
        out.push(row.clone());bytes=next;
    }
    Ok((out,total))
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{study_scheduler::{StudyStore,TaskSpec,AttemptRoleReceipt},
        effective_work::{WorkRecorder,WorkScope,WorkItemWitness,WorkKind}};
    use litshop_plugins::{
        turn_telemetry::{ToolObservation,TurnConfigSnapshot},
        agent_telemetry::CanonicalTokens,
        turn_transcript::{TranscriptScope,TranscriptStart,TranscriptTerminal},
    };
    use serde_json::json;
    use sha2::{Digest,Sha256};
    use std::{path::Path,time::Duration};
    fn setup()->Result<(tempfile::TempDir,StudyProject)>{
        let temp=tempfile::tempdir()?;
        let lib=temp.path().join("absolute-private-library");fs::create_dir(&lib)?;
        let p=StudyProject::create(&temp.path().join("absolute-private-projects"),&lib,"Progress fixture","Owner private description")?;
        Ok((temp,p))
    }
    fn store(p:&StudyProject)->Result<StudyStore>{
        fs::create_dir(p.root().join("schedule"))?;
        StudyStore::create(&p.root().join("schedule"),"Plan","Private goal")
    }
    fn open(p:&StudyProject)->Result<ResearchProgressView>{
        let identity=p.snapshot()?;
        ResearchProgressView::capture(p,&identity.id,identity.generation,&||true,||Ok((None,None)))
    }
    fn task_spec(title:&str,dep:Vec<String>,parent_id:Option<String>)->TaskSpec{
        TaskSpec{prompt_config:None, title:title.into(),prompt:"NEVER_PROJECT_PROMPT".into(),dependencies:dep,parent_id}
    }
    fn task_revision(s:&StudyStore,id:&str)->Result<u64>{
        Ok(s.snapshot()?.tasks.into_iter().find(|t|t.id==id).context("task missing")?.revision)
    }
    fn todo(s:&mut StudyStore,task:&str,title:&str)->Result<String>{
        let revision=task_revision(s,task)?;
        s.add_todo(s.snapshot()?.revision,task,revision,None,title,&||true)
    }
    fn mark(s:&mut StudyStore,task:&str,id:&str,run:Option<String>,status:TodoStatus,reason:&str)->Result<()>{
        let d=s.dashboard()?;let t=d.todos.iter().find(|t|t.id==id).context("todo missing")?;
        s.set_todo_status(d.schedule.revision,task,task_revision(s,task)?,run,id,t.revision,status,reason,&||true)
    }
    fn request(v:&ResearchProgressView,kind:ProgressPageKind,limit:usize,cursor:Option<ProgressCursor>)->ProgressPageRequest{
        ProgressPageRequest{scope:v.header.scope.clone(),kind,cursor,limit}
    }
    fn rows(v:&ResearchProgressView,kind:ProgressPageKind)->Result<ProgressRows>{
        Ok(v.page(request(v,kind,32,None),&||true)?.rows)
    }
    fn running(s:&mut StudyStore,task:&str,agent:Option<AttemptAgentReceipt>)->Result<String>{
        let run=s.claim_ready(1,&BTreeMap::from([(task.into(),task_revision(s,task)?)]))?.pop().context("claim missing")?.run_id;
        s.mark_running_with_agent(task,&run,agent)?;
        Ok(run)
    }
    #[test]
    fn missing_scheduler_read_never_initializes_and_exact_owner_scope_expires()->Result<()>{
        let(_tmp,p)=setup()?;
        let view=open(&p)?;
        let head=view.header(&||true)?;
        assert!(!head.schedule_initialized&&head.scope.schedule_revision.is_none()&&head.scope.schedule_sha256.is_none());
        assert_eq!(head.task_progress,ProgressCounts{done:0,total:0});
        assert!(!p.root().join("schedule").exists());
        assert!(!p.root().join("effective-work-v1").exists());
        assert!(matches!(rows(&view,ProgressPageKind::Tasks)?,ProgressRows::Tasks(t)if t.is_empty()));
        assert!(ResearchProgressView::open(&p,&Uuid::new_v4().to_string(),head.scope.project_generation,&||true).is_err());
        assert!(view.header(&||false).is_err());
        let _s=store(&p)?;
        assert!(view.header(&||true).is_err());
        let fresh=open(&p)?;
        assert!(fresh.header(&||true)?.schedule_initialized);
        assert!(fresh.page(request(&view,ProgressPageKind::Tasks,1,None),&||true).is_err());
        Ok(())
    }
    #[test]
    fn actual_live_scheduler_tree_progress_history_and_work_are_read_only()->Result<()>{
        let(tmp,p)=setup()?;let project=p.snapshot()?;let mut s=store(&p)?;
        let parent=s.add_task(task_spec("Coordinator parent",vec![],None))?;
        let child=s.add_task(task_spec("Dependent child",vec![parent.clone()],Some(parent.clone())))?;
        let other=s.add_task(task_spec("Independent",vec![],None))?;
        let work=todo(&mut s,&parent,"Evidence read")?;
        let excluded=todo(&mut s,&parent,"Obsolete")?;
        mark(&mut s,&parent,&excluded,None,TodoStatus::Invalidated,"replaced by reviewed plan")?;
        let child_item=todo(&mut s,&child,"Wait dependency")?;
        let first=running(&mut s,&parent,None)?;
        s.finish(&parent,&first,TaskStatus::Failed,"NEVER_PROJECT_OUTPUT")?;
        s.retry(&parent,task_revision(&s,&parent)?,"owner reviewed retry")?;
        let actual=AttemptAgentReceipt{prompt_graph:None, profile_id:"fixture-profile".into(),profile_revision:3,profile_name:"Fixture Agent".into(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:project.id.clone(),project_generation:project.generation,
                binding_id:Uuid::new_v4().to_string(),binding_revision:2,role:StudyAgentRole::Coordinator,name:"Lead".into()})};
        let current=running(&mut s,&parent,Some(actual.clone()))?;
        mark(&mut s,&parent,&work,Some(current.clone()),TodoStatus::Running,"reviewed")?;
        let d=s.dashboard()?;
        let item=d.todos.iter().find(|t|t.id==work).unwrap();
        let recorder=WorkRecorder::for_session(&p,WorkScope{project_id:project.id.clone(),project_generation:project.generation,
            task_id:parent.clone(),attempt_id:current.clone(),item:Some(WorkItemWitness{item_id:work.clone(),item_revision:item.revision})})?;
        recorder.measure(WorkKind::ProjectRead,||std::thread::sleep(Duration::from_millis(7)));
        let view=open(&p)?;let header=view.header(&||true)?;
        assert_eq!(header.scope.schedule_revision,Some(d.schedule.revision));
        assert_eq!(header.total_tasks,3);assert_eq!(header.total_todos,3);assert_eq!(header.total_attempts,2);
        assert_eq!(header.task_progress,ProgressCounts{done:0,total:3});
        assert_eq!(header.todo_progress,ProgressCounts{done:0,total:2});
        assert_eq!(header.telemetry_archive,ArchiveAvailability::Missing);
        // Page while exclusive writer remains open. Viewing cannot recover the
        // active run, acquire writer lease, change the journal or claim child.
        let ProgressRows::Tasks(all)=rows(&view,ProgressPageKind::Tasks)?else{panic!()};
        assert_eq!(s.dashboard()?,d);
        let a=all.iter().find(|t|t.id==parent).unwrap();
        let b=all.iter().find(|t|t.id==child).unwrap();
        assert_eq!(a.status,TaskStatus::Running);assert_eq!(a.active_run.as_ref(),Some(&current));assert!(a.times.started_ms.is_some()&&a.times.ended_ms.is_none());
        assert_eq!(a.times.attempt_count,2);assert_eq!(a.actual_attempt_agent.as_ref().unwrap().role.as_ref().unwrap().role,StudyAgentRole::Coordinator);
        assert!(a.assigned_agent.is_none());assert!(b.delegation.is_none(),"ordinary parent relation isn't coordinator delegation");
        assert_eq!(b.parent_id.as_ref(),Some(&parent));assert_eq!(b.dependencies,vec![parent.clone()]);
        assert_eq!(b.blocked_by,vec![parent.clone()]);assert_eq!(b.todo_progress,ProgressCounts{done:0,total:1});
        let measured=a.effective_work.as_ref().unwrap();assert_eq!(measured.coverage,WorkCoverage::Partial);
        assert!(measured.agent_time_unknown&&measured.measured_ms.unwrap()>=7);
        assert!(a.latest_recorded_turn.is_none());
        let ProgressRows::Todos(shared)=rows(&view,ProgressPageKind::Todos{task_id:None})?else{panic!()};
        assert_eq!(shared.len(),3);
        let obsolete=shared.iter().find(|t|t.id==excluded).unwrap();
        assert_eq!(obsolete.invalidated_reason.as_deref(),Some("replaced by reviewed plan"));
        assert!(obsolete.invalidated_ms.is_some()&&obsolete.effective_work.is_none());
        let active=shared.iter().find(|t|t.id==work).unwrap();
        assert!(active.effective_work.as_ref().is_some_and(|m|m.attempt_id==current));
        let ProgressRows::Todos(filtered)=rows(&view,ProgressPageKind::Todos{task_id:Some(child.clone())})?else{panic!()};
        assert_eq!(filtered.len(),1);assert_eq!(filtered[0].id,child_item);
        assert!(filtered[0].effective_work.is_none());
        let ProgressRows::Attempts(attempts)=rows(&view,ProgressPageKind::Attempts{task_id:parent.clone()})?else{panic!()};
        assert_eq!(attempts.len(),2);
        assert_eq!(attempts[0].attempt_id,current);assert_eq!(attempts[0].status,TaskStatus::Running);
        assert_eq!(attempts[1].attempt_id,first);assert_eq!(attempts[1].status,TaskStatus::Failed);
        assert!(attempts[1].ended_ms.is_some()&&attempts[1].actual_agent.is_none()&&attempts[1].effective_work.is_none());
        let wire=serde_json::to_string(&(header,all,shared,attempts))?;
        assert!(!wire.contains(tmp.path().to_str().unwrap())&&!wire.contains("absolute-private-library")&&!wire.contains("NEVER_PROJECT_PROMPT")&&!wire.contains("NEVER_PROJECT_OUTPUT"));
        // Stale view/cursor must not rebind to a changed journal.
        let page=view.page(request(&view,ProgressPageKind::Tasks,1,None),&||true)?;
        let cursor=page.next.unwrap();
        let bad=request(&view,ProgressPageKind::Todos{task_id:None},1,Some(cursor.clone()));
        assert!(view.page(bad,&||true).is_err());
        let other_page=view.page(request(&view,ProgressPageKind::Tasks,1,Some(cursor.clone())),&||true)?;
        assert!(matches!(other_page.rows,ProgressRows::Tasks(t)if t.len()==1));
        s.invalidate(&other,task_revision(&s,&other)?,"Owner superseded")?;
        assert!(view.page(request(&view,ProgressPageKind::Tasks,1,Some(cursor)),&||true).is_err());
        let fresh=open(&p)?;assert_eq!(fresh.header(&||true)?.task_progress.total,2);
        p.update_metadata(project.generation,"Changed","Owner edited")?;
        assert!(fresh.header(&||true).is_err());
        Ok(())
    }
    #[test]
    fn actual_delegation_provenance_survives_parent_change_and_no_fake_child_launch()->Result<()>{
        use crate::study_scheduler::{TodoEdit,LiveCheckpointWriter};
        let(_tmp,p)=setup()?;
        let initial=p.snapshot()?;
        let lead=Uuid::new_v4().to_string();let review=Uuid::new_v4().to_string();
        let project=p.declare_agent(initial.generation,StudyAgentRole::Coordinator,"Lead",&lead,"Lead profile")?;
        let project=p.declare_agent(project.generation,StudyAgentRole::Reviewer,"Reviewer",&review,"Reviewer profile")?;
        let lead_binding=project.agent_bindings.iter().find(|a|a.profile_id==lead).context("lead binding missing")?;
        let review_binding=project.agent_bindings.iter().find(|a|a.profile_id==review).context("review binding missing")?;
        let mut s=store(&p)?;
        let parent=s.add_task(task_spec("Parent",vec![],None))?;
        let other=s.add_task(task_spec("Another branch",vec![],None))?;
        let agent=AttemptAgentReceipt{prompt_graph:None, profile_id:lead,profile_revision:1,profile_name:"Lead profile".into(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(AttemptRoleReceipt{
                project_id:project.id.clone(),project_generation:project.generation,binding_id:lead_binding.id.clone(),
                binding_revision:lead_binding.revision,role:StudyAgentRole::Coordinator,name:lead_binding.name.clone(),
            })};
        let run=running(&mut s,&parent,Some(agent))?;
        let mut writer=LiveCheckpointWriter::register(&s)?;
        let bound=StudyScheduleBinding::open(s.root())?;
        let before=bound.read(None)?;
        let choice=TaskAgentChoice{profile_id:review.clone(),profile_revision:1,
            binding:Some((review_binding.id.clone(),review_binding.revision))};
        let reviewed=before.prepare_edit(before.stamp().0,TodoEdit::Delegate{
            spec:task_spec("Delegated review",vec![parent.clone()],Some(parent.clone())),agent:choice.clone(),parent_run:run.clone(),
        })?;
        let worker_project=p.clone();let worker_snapshot=project.clone();
        let (tx,rx)=std::sync::mpsc::channel();
        let worker=std::thread::spawn(move||{let _=tx.send(reviewed.apply_reviewed(&worker_project,&worker_snapshot,&||true));});
        let deadline=std::time::Instant::now()+Duration::from_secs(5);
        let committed=loop{
            writer.poll(&mut s)?;
            if let Ok(result)=rx.try_recv(){break result?;}
            ensure!(std::time::Instant::now()<deadline,"Delegation fixture did not commit");
            std::thread::sleep(Duration::from_millis(2));
        };
        worker.join().expect("reviewed delegation worker");
        let child=committed.task.id;
        let view=open(&p)?;
        let ProgressRows::Tasks(tasks)=rows(&view,ProgressPageKind::Tasks)?else{panic!()};
        let a=tasks.iter().find(|t|t.id==child).unwrap();
        let receipt=a.delegation.as_ref().context("Delegation evidence missing")?;
        assert_eq!(receipt.parent_task_id,parent);assert_eq!(receipt.parent_attempt_id,run);
        assert_eq!(receipt.event_revision,committed.event_seq);
        assert_eq!(a.assigned_agent.as_ref(),Some(&choice));
        assert!(a.actual_attempt_agent.is_none()&&a.times.started_ms.is_none()&&a.status==TaskStatus::Pending);
        assert_eq!(view.header(&||true)?.total_attempts,1);
        s.finish(&parent,&run,TaskStatus::Succeeded,"Plan recorded")?;
        // Organizational reparenting must not rewrite original provenance.
        s.edit_task(&child,task_revision(&s,&child)?,task_spec("Delegated review",vec![parent.clone()],Some(other.clone())))?;
        let updated=open(&p)?;
        let ProgressRows::Tasks(tasks)=rows(&updated,ProgressPageKind::Tasks)?else{panic!()};
        let a=tasks.iter().find(|t|t.id==child).unwrap();
        assert_eq!(a.parent_id.as_deref(),Some(other.as_str()));
        assert_eq!(a.delegation.as_ref().unwrap().parent_task_id,parent);
        assert_eq!(a.delegation.as_ref().unwrap().parent_attempt_id,run);
        Ok(())
    }
    /// Fixture uses the production archive readers and canonical envelope
    /// format; test data are synthetic, not a real provider measurement.
    fn archive_file<T:Serialize>(path:&Path,record:&T)->Result<()>{
        use std::io::Write;
        let body=serde_json::to_vec(record)?;
        let envelope=json!({"format":1,"sha256":format!("{:x}",Sha256::digest(&body)),"record":record});
        // Transcript checks canonical re-serialization, so envelope ordering
        // does not change the start receipt digest.
        let mut o=fs::OpenOptions::new();o.write(true).create_new(true);
        #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;o.mode(0o600);}
        o.open(path)?.write_all(&serde_json::to_vec(&envelope)?)?;Ok(())
    }
    #[test]
    fn persisted_turn_metrics_require_exact_attempt_profile_and_transcript_link()->Result<()>{
        let(tmp,p)=setup()?;let identity=p.snapshot()?;let mut s=store(&p)?;
        let task=s.add_task(task_spec("Metric",vec![],None))?;
        let agent=AttemptAgentReceipt{prompt_graph:None, profile_id:"fixture".into(),profile_revision:1,profile_name:"Fixture".into(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:None};
        let run=running(&mut s,&task,Some(agent.clone()))?;
        let base=tmp.path().join("archive");fs::create_dir(&base)?;
        let telemetry=TurnTelemetryStore::open(&base)?;let transcripts=TurnTranscriptStore::open(&base)?;
        let epoch=Uuid::new_v4().to_string();
        let id=Uuid::new_v4().to_string();
        let stats=TurnStatistics{tokens:CanonicalTokens{write:Some(9),..Default::default()},token_basis:TokenBasis::ObservedModelCalls,
            observed_model_calls:1,tools:ToolObservation::default(),elapsed_ms:400,average_tps:Some(22.5),
            max_tps:None,rpm:None,cache_hit_percent:None};
        let record=TurnTelemetryRecord{environment:None,id:id.clone(),local_session_id:run.clone(),session_epoch:Some(epoch.clone()),
            profile_id:agent.profile_id.clone(),profile_revision:agent.profile_revision,executable_sha256:agent.executable_sha256.clone(),
            turn:1,started_at_unix_ms:100,ended_at_unix_ms:500,outcome:TurnOutcome::Completed,config_before:TurnConfigSnapshot::default(),
            config_after:TurnConfigSnapshot::default(),context_before:None,context_after:None,cumulative_before:None,cumulative_after:None,
            cost_before:None,cost_after:None,quota_before:None,quota_after:None,quota_after_observed:false,reported_turn:None,
            model_calls:vec![],model_calls_truncated:false,statistics:stats,native_tool_timing:None};
        telemetry.append(&record)?;
        let capture=||ResearchProgressView::capture(&p,&identity.id,identity.generation,&||true,
            ||Ok((Some(telemetry.clone()),Some(transcripts.clone()))));
        let no_transcript=capture()?;
        assert!(matches!(rows(&no_transcript,ProgressPageKind::Tasks)?,ProgressRows::Tasks(t)if t[0].latest_recorded_turn.is_none()));
        let start=TranscriptStart{local_id:run.clone(),session_epoch:epoch.clone(),turn:1,
            scope:TranscriptScope{project_id:Some(identity.id.clone()),project_revision:Some(identity.generation),task_id:Some(task.clone()),task_attempt_id:Some(run.clone())},
            started_at_unix_ms:100,user_text:"RAW_PROVIDER_PROMPT_NEVER_EMIT".into()};
        let dir=base.join("turn-transcripts-v1").join(&epoch);
        let mut b=fs::DirBuilder::new();#[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;b.mode(0o700);}b.create(&dir)?;
        archive_file(&dir.join("1.start.json"),&start)?;
        let terminal=TranscriptTerminal{start_sha256:format!("{:x}",Sha256::digest(serde_json::to_vec(&start)?)),outcome:TurnOutcome::Completed,
            ended_at_unix_ms:500,assistant_text:"RAW_PROVIDER_RESPONSE_NEVER_EMIT".into(),truncated:false,telemetry_id:Some(id.clone())};
        archive_file(&dir.join("1.end.json"),&terminal)?;
        let view=capture()?;
        let ProgressRows::Tasks(tasks)=rows(&view,ProgressPageKind::Tasks)?else{panic!()};
        let actual=tasks[0].latest_recorded_turn.as_ref().context("linked turn missing")?;
        assert_eq!(actual.statistics.tokens.write,Some(9));assert_eq!(actual.telemetry_id,id);assert_eq!(actual.attempt_id,run);
        assert!(actual.statistics.max_tps.is_none());
        let aggregate=tasks[0].execution.as_ref().context("exact aggregate missing")?;
        assert_eq!(aggregate.linked_physical_turns,1);assert_eq!(aggregate.tokens.write,Some(9));
        assert_eq!(aggregate.average_wall_tps,Some(22.5));
        // Independent physical continuation, with no inferred cache bucket.
        let mut second=record.clone();second.id=Uuid::new_v4().to_string();second.turn=2;
        second.statistics.tokens.write=Some(31);second.statistics.elapsed_ms=600;
        second.statistics.average_tps=Some(31.0/0.6);
        telemetry.append(&second)?;
        let mut next_start=start.clone();next_start.turn=2;
        archive_file(&dir.join("2.start.json"),&next_start)?;
        let mut next_terminal=terminal.clone();
        next_terminal.start_sha256=format!("{:x}",Sha256::digest(serde_json::to_vec(&next_start)?));
        next_terminal.telemetry_id=Some(second.id.clone());
        archive_file(&dir.join("2.end.json"),&next_terminal)?;
        let mut third=next_start.clone();third.turn=3;
        archive_file(&dir.join("3.start.json"),&third)?;
        let multi=capture()?;
        let ProgressRows::Tasks(multi_tasks)=rows(&multi,ProgressPageKind::Tasks)?else{panic!()};
        let sum=multi_tasks[0].execution.as_ref().context("multi-turn aggregate missing")?;
        assert_eq!((sum.archived_physical_starts,sum.linked_physical_turns),(3,2));
        assert_eq!(sum.tokens.write,Some(40));assert_eq!(sum.tokens.read_cache,None);
        assert_eq!(sum.average_wall_tps,Some(40.));assert_eq!(sum.observed_model_calls,Some(2));
        let ProgressRows::Attempts(archived_attempts)=rows(&multi,ProgressPageKind::Attempts{task_id:task.clone()})?else{panic!()};
        assert_eq!(archived_attempts[0].execution.as_ref(),Some(sum));

        let wire=serde_json::to_string(&tasks)?;
        assert!(!wire.contains("RAW_PROVIDER")&&!wire.contains(base.to_str().unwrap()));
        let mut wrong_agent=agent.clone();wrong_agent.profile_revision+=1;
        assert!(actual_turn(&identity.id,identity.generation,&task,&run,&wrong_agent,&record,&transcripts).is_none());
        assert!(actual_turn(&identity.id,identity.generation,&Uuid::new_v4().to_string(),&run,&agent,&record,&transcripts).is_none());
        let mut stale=record.clone();stale.id=Uuid::new_v4().to_string();stale.session_epoch=Some(Uuid::new_v4().to_string());stale.turn=4;
        telemetry.append(&stale)?;
        let new_view=capture()?;
        assert!(matches!(rows(&new_view,ProgressPageKind::Tasks)?,ProgressRows::Tasks(t)if t[0].latest_recorded_turn.is_none()&&t[0].execution.as_ref().is_some_and(|e|e.tokens.write==Some(40))));
        // An immutable transcript with another epoch under the same run is
        // ambiguous, never count twice.
        let bad_dir=base.join("turn-transcripts-v1").join(stale.session_epoch.as_ref().unwrap());
        b.create(&bad_dir)?;
        let mut repeated=start.clone();repeated.session_epoch=stale.session_epoch.clone().unwrap();repeated.turn=4;
        archive_file(&bad_dir.join("4.start.json"),&repeated)?;
        let ambiguous=capture()?;
        assert!(matches!(rows(&ambiguous,ProgressPageKind::Tasks)?,ProgressRows::Tasks(t)if t[0].execution.is_none()));
        Ok(())
    }
    #[test]
    fn byte_bounded_pages_never_silently_truncate_rows()->Result<()>{
        let(_tmp,p)=setup()?;let mut s=store(&p)?;
        let task=s.add_task(task_spec("Many checklist entries",vec![],None))?;
        for i in 0..5{
            let item=todo(&mut s,&task,&format!("Item {i}"))?;
            mark(&mut s,&task,&item,None,TodoStatus::Invalidated,&"\u{1}".repeat(16*1024))?;
        }
        let view=open(&p)?;let mut cursor=None;let mut all=BTreeSet::new();let mut pages=0;
        loop{
            let page=view.page(request(&view,ProgressPageKind::Todos{task_id:None},32,cursor.take()),&||true)?;
            assert_eq!(page.total,5);assert!(serde_json::to_vec(&page)?.len()<=MAX_PROGRESS_PAGE_BYTES);
            let ProgressRows::Todos(items)=page.rows else{panic!()};
            for item in items{assert_eq!(item.invalidated_reason.as_ref().unwrap().len(),16*1024);assert!(all.insert(item.id));}
            pages+=1;cursor=page.next;if cursor.is_none(){break;}
        }
        assert!(pages>1);assert_eq!(all.len(),5);Ok(())
    }
}
