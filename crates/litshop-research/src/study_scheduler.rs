//! Durable local research TODO and dependency scheduler. The scheduler has no
//! authority to execute code, access literature, spawn agents, or grant tools.
//! Claims are inert, revision-fenced work intents for an independently reviewed
//! dispatcher. A new exclusive owner interrupts abandoned attempts, never replays
//! them. All task mutations (including invalidation) remain in a single SQLite
//! event journal; the in-memory task projection is disposable.
//!
//! The owner must supply an existing, private, local project control directory
//! (not its agent workspace or literature library). SQLite and OS advisory locks
//! require a cooperative local filesystem; this is not a WebDAV lock or hostile
//! same-user sandbox. Hash chains detect accidental damage, not maliciously
//! reconstructed databases. Corruption is reported, never auto-repaired/deleted.
use anyhow::{anyhow, ensure, Context, Result};
use crate::study_project::{StudyProject, StudySnapshot as ProjectSnapshot};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    sync::{Mutex, OnceLock, mpsc},
};
use uuid::Uuid;
#[path="study_board_snapshot.rs"] mod board_snapshot;
pub use board_snapshot::{read_study_board,StudyBoardSnapshot,BoardCoordinator,BoardCoordinatorText,BoardDelegation,BoardDelegationOrigin};
#[path="study_progress_replay.rs"] mod progress_replay;
#[path="study_progress_events.rs"] mod progress_events;
pub use progress_events::{ProgressEvent,ProgressEventKind};
#[path="project_coordinator.rs"] mod coordinator;
pub use coordinator::*;
#[path="study_claim_journal.rs"] mod claim_journal;
#[path="study_claim_settlement.rs"] mod claim_settlement;
#[path="study_summary_dispatch.rs"] mod summary_dispatch;
pub use summary_dispatch::{SummaryDispatchPurpose,SummaryDispatchRecord,SummaryDispatchStatus};
pub use claim_settlement::{ClaimSettlementItem,QuiescentClaimSettlementReview};
#[path="study_result_completion.rs"] mod result_completion;
pub use result_completion::ResidentResultWitness;
pub(crate) use result_completion::{read_result_completion,ResultCompletion};
#[path="study_handoff.rs"] mod handoff;
#[path="study_task_replacement.rs"] pub(crate) mod task_replacement;
pub use task_replacement::{TaskReplacementDraft,TaskReplacementReceipt,ReplacementHandoffOrigin,TaskReplacementPreview,ReplacementTaskView,ReplacementTodoView};
pub use handoff::*;
#[path="study_prompt_graph_controls.rs"] mod graph_controls;
pub use graph_controls::*;
#[path="coordinator_runtime.rs"] mod coordinator_runtime;
pub use coordinator_runtime::*;
pub(crate) use coordinator_runtime::COORDINATOR_METADATA_TASK_LIMIT;
#[cfg(test)] pub(crate) use coordinator_runtime::tests::PEER as COORDINATOR_TEST_PEER;
#[cfg(all(test,target_os="linux"))] pub(crate) use coordinator_runtime::tests::XML_GRAPH_PEER as COORDINATOR_XML_GRAPH_TEST_PEER;
pub(crate) use progress_replay::{ProgressCapture, ProgressAttempt, RecordedDelegation};

const DB: &str = "study-scheduler.sqlite3";
const LOCK: &str = ".study-scheduler.lock";
const SCHEMA: i64 = 1;
pub const MAX_STUDY_TASKS: usize = 4096;
pub const MAX_STUDY_DEPENDENCIES: usize = 64;
pub const MAX_STUDY_CONCURRENCY: usize = 32;
pub const MAX_STUDY_EVENTS: u64 = 100_000;
pub const MAX_STUDY_HISTORY_PAGE: usize = 1000;
const MAX_TEXT: usize = 16 * 1024;
const MAX_TITLE: usize = 512;
const MAX_OWNER_TASK_INPUTS:usize=2048;
const MAX_OWNER_INPUTS_PER_TASK:usize=128;

const MAX_EVENT: usize = 200 * 1024;
const MAX_JOURNAL: u64 = 512 * 1024 * 1024;
// A successfully encoded record can expand a string's control characters up to
// sixfold. MAX_EVENT also covers dependencies and the bounded event metadata.
const ZERO_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Pending,
    Claimed,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    Invalidated,
}
impl TaskStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Claimed | Self::Running)
    }
    fn retryable(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled | Self::Interrupted)
    }
    fn finishable(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSpec {
    pub title: String,
    pub prompt: String,
    /// Direct predecessors. Parent hierarchy is organizational only.
    pub dependencies: Vec<String>,
    pub parent_id: Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub prompt_config:Option<crate::prompt_framework::PromptTaskConfig>,
}
/// Owner's persistent choice for a task, never an executable grant. Both
/// catalog and role revisions must still match at review and at dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskAgentChoice {
    pub profile_id: String,
    pub profile_revision: u64,
    pub binding: Option<(String, u64)>,
}
impl TaskAgentChoice {
    fn validate(&self) -> Result<()> {
        ensure!(!self.profile_id.is_empty() && self.profile_id.len() <= 64
            && self.profile_id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            && self.profile_revision > 0, "Invalid task profile");
        if let Some((id, revision)) = &self.binding {
            ensure!(valid_id(id) && *revision > 0, "Invalid task role binding");
        }
        Ok(())
    }
    pub fn matches(&self, agent: &AttemptAgentReceipt) -> bool {
        self.profile_id == agent.profile_id && self.profile_revision == agent.profile_revision &&
            self.binding.as_ref().map(|(id, rev)| (id, rev)) ==
            agent.role.as_ref().map(|r| (&r.binding_id, &r.binding_revision))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyTask {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub dependencies: Vec<String>,
    pub parent_id: Option<String>,
    pub status: TaskStatus,
    pub revision: u64,
    pub last_output: Option<String>,
    pub active_run: Option<String>,
    /// Direct dependencies whose recorded results are not usable (including
    /// succeeded predecessors made stale by later upstream invalidation).
    pub blocked_by: Vec<String>,
    /// Current usability of a recorded success, never inferred from status
    /// alone. The original status/output remains durable historical evidence.
    /// This is scheduler dependency authority, not scientific validity.
    #[serde(default)]
    pub result_usable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_agent: Option<TaskAgentChoice>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub prompt_config:Option<crate::prompt_framework::PromptTaskConfig>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudySnapshot {
    pub title: String,
    pub goal: String,
    pub revision: u64,
    pub tasks: Vec<StudyTask>,
}
/// Read-only scheduler dashboard; current attempt times come from verified
/// append-only history, not the viewer clock. Explicit retry clears only the
/// current attempt projection; prior runs remain in the immutable journal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTimeline {
    pub created_ms: u64,
    pub updated_ms: u64,
    pub attempt_count: u64,
    pub last_run:Option<String>,
    pub last_agent:Option<AttemptAgentReceipt>,
    pub claimed_ms: Option<u64>,
    pub started_ms: Option<u64>,
    pub ended_ms: Option<u64>,
    pub invalidated_ms: Option<u64>,
    pub checkpoints: u64,
}
impl TaskTimeline {
    pub fn elapsed_ms(&self, now_ms: u64) -> Option<u64> {
        let start=self.started_ms?;
        Some(self.ended_ms.unwrap_or(now_ms).saturating_sub(start))
    }
}
/// Owner-retained input scoped to an exact scheduler attempt. This is not
/// an ACP transcript turn, tool authorization, or delivery receipt. Current
/// scheduled ACP has no negotiated unsolicited mid-turn injection, so only
/// Undelivered exists until a scheduler-specific reviewed delivery protocol.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum OwnerTaskInputDelivery { Undelivered }
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerTaskInput {
    pub id:String,
    pub project_id:String,
    pub project_generation:u64,
    pub task_id:String,
    pub task_revision:u64,
    pub attempt_id:String,
    pub text:String,
    pub sequence:u64,
    pub created_ms:u64,
    pub delivery:OwnerTaskInputDelivery,
}
#[derive(Debug,Clone,Default,PartialEq,Eq)]
pub struct OwnerTaskInputPage { pub total:usize, pub entries:Vec<OwnerTaskInput> }


/// A TODO is a checklist item within one DAG task, not a schedulable node.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum TodoStatus { Pending, Running, Done, Invalidated }
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub struct StudyTodo {
    pub id:String,
    pub task_id:String,
    pub title:String,
    pub status:TodoStatus,
    pub revision:u64,
    pub created_ms:u64,
    pub updated_ms:u64,
    pub started_ms:Option<u64>,
    pub ended_ms:Option<u64>,
    pub invalidated_ms:Option<u64>,
    /// Exact reason recorded by the immutable invalidation Status event.
    /// Old serialized projections without the field remain readable.
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub invalidated_reason:Option<String>,
}
impl StudyTodo {
    pub fn elapsed_ms(&self,now:u64)->Option<u64>{
        Some(self.ended_ms.or(self.invalidated_ms).unwrap_or(now).saturating_sub(self.started_ms?))
    }
}
/// Owner-readable projection of one exact append-only checklist event.
/// Do not infer an actor from the run association: owner actions may occur
/// while an ACP attempt is running, and old events carry no actor identity.
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum TodoHistoryChange{
    Created{title:String},
    Renamed{title:String,reason:String},
    Status{status:TodoStatus,reason:String},
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct TodoHistoryEvent{
    pub seq:u64,pub time:u64,pub task_revision:u64,pub previous_revision:Option<u64>,
    pub attempt:Option<String>,pub change:TodoHistoryChange,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct TodoHistoryPage{pub events:Vec<TodoHistoryEvent>,pub next_after:Option<u64>}
/// Retain the same read-only DB/lock identity and exact checklist projection
/// across pages. A changed item cannot silently widen an existing review.
#[derive(Clone)]
pub struct TodoHistoryReader{binding:StudyScheduleBinding,item:StudyTodo}
impl TodoHistoryReader{
    pub fn open(control:&Path,item:StudyTodo)->Result<Self>{
        ensure!(valid_id(&item.id)&&valid_id(&item.task_id)&&item.revision>0,"Invalid checklist history identity");
        Ok(Self{binding:StudyScheduleBinding::open(control)?,item})
    }
    pub fn page(&self,after:u64,limit:usize)->Result<TodoHistoryPage>{
        ensure!((1..=32).contains(&limit)&&after<=self.item.revision,"Invalid checklist history cursor");
        let view=self.binding.read_filtered(None,None,Some((&self.item,after,limit)))?;
        let more=view.events.len()>limit;
        let events=view.events.into_iter().take(limit).map(|e|{
            let action:Action=serde_json::from_value(e.payload)?;
            let (task_revision,previous_revision,attempt,change)=match action{
                Action::TodoAdd{expected_task,run,title,..}=>(expected_task,None,run,TodoHistoryChange::Created{title}),
                Action::TodoRename{expected_task,expected,run,title,reason,..}=>(expected_task,Some(expected),run,TodoHistoryChange::Renamed{title,reason}),
                Action::TodoStatus{expected_task,expected,run,status,reason,..}=>(expected_task,Some(expected),run,TodoHistoryChange::Status{status,reason}),
                _=>anyhow::bail!("Checklist history event type changed"),
            };
            Ok(TodoHistoryEvent{seq:e.seq,time:e.time,task_revision,previous_revision,attempt,change})
        }).collect::<Result<Vec<_>>>()?;
        let next_after=more.then(||events.last().expect("nonempty bounded page").seq);
        Ok(TodoHistoryPage{events,next_after})
    }
}
/// Exact independently approved owner checklist operation.
#[derive(Debug,Clone)]
pub enum StudyTodoEdit {
    Add{title:String},
    Status{id:String,expected:u64,status:TodoStatus,reason:String},
    Rename{id:String,expected:u64,title:String,reason:String},
}
pub const MAX_TODOS_PER_TASK:usize=256;
pub const MAX_STUDY_TODOS:usize=16384;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyDashboard {
    pub schedule: StudySnapshot,
    pub timelines: BTreeMap<String, TaskTimeline>,
    pub todos: Vec<StudyTodo>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub task_summaries: BTreeMap<String,crate::task_summary::TaskSummary>,
    /// Stable replay-proven generated title, separate from authored title
    /// and independent of whether the current progress overview is fresh.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub permanent_task_titles:BTreeMap<String,String>,
}
impl StudyDashboard {
    pub fn display_task_title<'a>(&'a self,task:&'a StudyTask)->&'a str{
        self.permanent_task_titles.get(&task.id).map(String::as_str).unwrap_or(task.title.as_str())
    }
    /// Exact active checklist fraction; no organizational child/task substitutes.
    pub fn progress(&self) -> (usize, usize) { self.todo_progress(None) }
    pub fn todo_progress(&self,task:Option<&str>)->(usize,usize){
        let current=self.schedule.tasks.iter().filter(|t|t.status!=TaskStatus::Invalidated).map(|t|t.id.as_str()).collect::<BTreeSet<_>>();
        self.todos.iter().filter(|t|t.status!=TodoStatus::Invalidated && current.contains(t.task_id.as_str()) && task.is_none_or(|id|t.task_id==id))
            .fold((0,0),|(done,total),t|(done+usize::from(t.status==TodoStatus::Done),total+1))
    }
    pub fn task_progress(&self)->(usize,usize){
        self.schedule.tasks.iter().filter(|t|t.status!=TaskStatus::Invalidated)
            .fold((0,0),|(done,total),t|(done+usize::from(t.result_usable),total+1))
    }

}
/// Viewing never acquires the writer lease or recovers abandoned attempts.
pub fn read_study_dashboard(control: &Path) -> Result<StudyDashboard> {
    let view=StudyScheduleBinding::open(control)?.read(None)?;
    Ok(view.state.dashboard())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudyClaim {
    pub task: StudyTask,
    pub run_id: String,
    pub dependency_outputs: Vec<(String, String)>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StudyEvent {
    pub seq: u64,
    pub task_id: Option<String>,
    pub kind: String,
    pub payload: Value,
    /// Unix milliseconds; ordering is by seq, not system clock.
    pub time: u64,
}

/// A checkpoint records a research observation, not executor state or a
/// scientific verification. Sequence and journal time are authoritative
/// append order; no agent can supply a historical timestamp or rewrite it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointStage {
    Observation,
    Milestone,
    Blocked,
    Decision,
    NextStep,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointSourceState {
    VerifiedCurrentMetadata,
    RetainedCitationOnly,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointSource {
    pub reference_id: String,
    pub reference_generation: u64,
    pub is_current_reference: bool,
    pub reference_status: crate::study_project::ReferenceStatus,
    pub literature: crate::study_project::LiteratureSnapshot,
    pub source_state: CheckpointSourceState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointSpec {
    pub project_id: String,
    pub project_generation: u64,
    pub stage: CheckpointStage,
    pub narrative: String,
    pub blockers: Vec<String>,
    pub sources: Vec<CheckpointSource>,
}
impl CheckpointSpec {
    fn validate(&self) -> Result<()> {
        ensure!(
            valid_id(&self.project_id) && self.project_generation > 0,
            "invalid checkpoint project identity"
        );
        bounded(&self.narrative, MAX_TEXT, false, "checkpoint narrative")?;
        ensure!(
            self.blockers.len() <= 16 && self.sources.len() <= 8,
            "checkpoint blocker/source limit"
        );
        ensure!(
            self.stage != CheckpointStage::Blocked || !self.blockers.is_empty(),
            "blocked checkpoint requires blocker text"
        );
        for blocker in &self.blockers {
            bounded(blocker, 1024, false, "checkpoint blocker")?;
        }
        let mut seen = BTreeSet::new();
        for source in &self.sources {
            ensure!(
                valid_id(&source.reference_id)
                    && source.reference_generation > 1
                    && source.reference_generation <= self.project_generation
                    && seen.insert((&source.reference_id, source.reference_generation)),
                "invalid or duplicate checkpoint reference identity"
            );
            source.literature.validate()?;
            ensure!(
                source.source_state != CheckpointSourceState::VerifiedCurrentMetadata
                    || (source.is_current_reference
                        && source.reference_status
                            == crate::study_project::ReferenceStatus::Attached),
                "invalid current checkpoint verification state"
            );
        }
        Ok(())
    }
}

/// Durable, non-secret identity of the owner-reviewed agent that actually
/// starts an attempt. No executable path, credentials, or permission grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptAgentReceipt{
    pub profile_id:String,
    pub profile_revision:u64,
    pub profile_name:String,
    pub executable_sha256:String,
    pub prompt_sha256:String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub role:Option<AttemptRoleReceipt>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub prompt_graph:Option<crate::prompt_framework::PromptGraphAttemptReceipt>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptRoleReceipt{
    pub project_id:String,pub project_generation:u64,
    pub binding_id:String,pub binding_revision:u64,
    pub role:crate::study_project::StudyAgentRole,pub name:String,
}
impl AttemptAgentReceipt{
    fn validate(&self)->Result<()>{
        ensure!(!self.profile_id.is_empty()&&self.profile_id.len()<=64&&self.profile_id.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'||c==b'_')&&self.profile_revision>0,"invalid reviewed agent identity");
        bounded(&self.profile_name,256,false,"agent profile name")?;
        for digest in [&self.executable_sha256,&self.prompt_sha256]{
            ensure!(digest.len()==64&&digest.bytes().all(|c|c.is_ascii_hexdigit()&&!c.is_ascii_uppercase()),"invalid reviewed agent digest");
        }
        if let Some(role)=&self.role{
            ensure!(valid_id(&role.project_id)&&valid_id(&role.binding_id)&&role.project_generation>0&&role.binding_revision>0,"invalid reviewed study role identity");
            bounded(&role.name,128,false,"study role name")?;
        }
        if let Some(graph)=&self.prompt_graph{ensure!(self.role.is_some(),"Prompt graph attempt requires registered role");graph.validate()?;}
        Ok(())
    }
}
// Persist metadata only, not tool rights, file bytes, an active lease, or
// a new artifact store. This optional field is in the existing immutable
// successful Finish transaction. Legacy events keep their exact wire shape.
const MAX_FINISH_ARTIFACT_RECEIPTS:usize=64;
const MAX_DURABLE_ARTIFACT_RECEIPTS:usize=16_384;
const MAX_FINISH_ARTIFACT_BYTES:usize=96*1024;
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompletedAttemptArtifacts{
    claim_revision:u64,project_id:String,project_generation:u64,actor_sha256:String,
    /// False if the active bounded capture had to omit entries or retained
    /// an archive-ineligible path. Never claim to cover all mutations.
    capture_complete:bool,
    receipts:Vec<litshop_plugins::acp::WorkspaceArtifactReceipt>,
}
/// Owner-local metadata from one actually committed successful attempt.
/// It identifies provenance only, not an authorization to open the original
/// workspace or any sealed attachment. No new external route is enabled.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CompletedAttemptArtifactProvenance{
    pub project_id:String,pub project_generation:u64,pub task_id:String,pub attempt_id:String,
    pub claim_revision:u64,pub finish_revision:u64,pub committed_ms:u64,pub actor_sha256:String,pub result_sha256:String,
    pub capture_complete:bool,pub receipts:Vec<litshop_plugins::acp::WorkspaceArtifactReceipt>,
}
fn artifact_actor_digest(agent:&AttemptAgentReceipt)->Result<String>{
    agent.validate()?;Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(agent)?)))
}
fn checked_artifact_ids(batch:&CompletedAttemptArtifacts,record:&TaskRecord)->Result<BTreeSet<Uuid>>{
    use litshop_plugins::acp::WorkspaceArtifactKind;
    let agent=record.timeline.last_agent.as_ref().context("Missing actual attempt actor")?;
    let role=agent.role.as_ref().context("Missing exact reviewed project actor")?;
    ensure!(record.task.status==TaskStatus::Running&&record.attempt_claim_revision==Some(batch.claim_revision)
        &&role.project_id==batch.project_id&&role.project_generation==batch.project_generation
        &&artifact_actor_digest(agent)?==batch.actor_sha256,
        "Artifact provenance differs from actual claim or actor");
    ensure!(!batch.receipts.is_empty()&&batch.receipts.len()<=MAX_FINISH_ARTIFACT_RECEIPTS
        &&serde_json::to_vec(batch)?.len()<=MAX_FINISH_ARTIFACT_BYTES,"Artifact provenance budget");
    let digest=|h:&str|h.len()==64&&h.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b));
    let mut ids=BTreeSet::new();
    for r in &batch.receipts{
        let id=Uuid::parse_str(&r.receipt_id)?;
        ensure!(!id.is_nil()&&id.to_string()==r.receipt_id&&ids.insert(id)
            &&r.project_id==batch.project_id&&r.generation==batch.project_generation&&digest(&r.sha256)
            &&r.before_sha256.as_deref().is_none_or(digest)
            &&(r.kind==WorkspaceArtifactKind::Replace)==r.before_sha256.is_some(),
            "Invalid or duplicate committed artifact identity");
        // Archive-compatible relative paths only; no credential/temp path
        // or original bytes are persisted as archive provenance.
        litshop_plugins::validate_workspace_relative_path(&r.path)?;
        crate::research_result::reviewed_path(&r.path)?;
    }
    Ok(ids)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DependencyFence {
    id: String,
    revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    ClaimAssessment { operation: claim_journal::ClaimEvent },
    Coordinator { operation: coordinator::CoordinatorEvent },
    Handoff { operation: handoff::HandoffEvent },
    TaskReplacement{operation:task_replacement::TaskReplacementEvent},
    PromptGraphPin{id:String,expected:u64,pin:SavedTaskGraphPin},
    GraphProposal{operation:graph_controls::GraphProposalEvent},
    Create {
        title: String,
        goal: String,
    },
    Add {
        id: String,
        spec: TaskSpec,
    },
    Edit {
        id: String,
        expected: u64,
        spec: TaskSpec,
    },
    OwnerPrompt { id:String, expected:u64, prompt:String },
    OwnerTaskInput { id:String, expected:u64, project_id:String, project_generation:u64, run:String, message_id:String, text:String },
    Delegate { id:String, spec:TaskSpec, parent_run:String, agent:TaskAgentChoice },
    Assign { id: String, expected: u64, agent: TaskAgentChoice },
    Claim {
        id: String,
        expected: u64,
        run: String,
        dependencies: Vec<DependencyFence>,
        #[serde(default,skip_serializing_if="Option::is_none")]
        resident_binding:Option<u64>,
    },
    Running {
        id: String,
        run: String,
        #[serde(default,skip_serializing_if="Option::is_none")]
        agent:Option<AttemptAgentReceipt>,
        #[serde(default,skip_serializing_if="is_false")]
        descriptor_reviewed:bool,
    },
    Finish {
        id: String,
        run: String,
        status: TaskStatus,
        output: String,
        #[serde(default,skip_serializing_if="Option::is_none")]
        artifacts:Option<CompletedAttemptArtifacts>,
    },
    Cancel {
        id: String,
        expected: u64,
        reason: String,
    },
    Invalidate {
        id: String,
        expected: u64,
        reason: String,
    },
    Retry {
        id: String,
        expected: u64,
        reason: String,
        #[serde(default,skip_serializing_if="Option::is_none")]
        resident_binding:Option<u64>,
    },
    Recover {
        id: String,
        run: String,
    },
    Lifecycle{
        id:String, run:String, index:u32,
        event:crate::lifecycle_tools::LifecycleEvent,
    },
    TodoAdd {
        id:String, task:String, expected_task:u64, run:Option<String>, title:String,
    },
    TodoStatus {
        id:String, task:String, expected_task:u64, run:Option<String>,
        expected:u64, status:TodoStatus, reason:String,
    },
    TodoRename {
        id:String, task:String, expected_task:u64, run:Option<String>,
        expected:u64, title:String, reason:String,
    },
    SummaryDispatch{operation:summary_dispatch::SummaryDispatchEvent},
    SummaryCommit {
        id:String,
        summary:crate::task_summary::TaskSummary,
        // Old events omit this flag and retain their original serialized
        // bytes; only new typed commits establish the permanent title.
        #[serde(default,skip_serializing_if="is_false")]
        permanent_title:bool,
        #[serde(default,skip_serializing_if="Option::is_none")]
        dispatch_id:Option<String>,
    },
    Checkpoint {
        id: String,
        expected: u64,
        observed_status: TaskStatus,
        spec: CheckpointSpec,
    },
}
impl Action {
    fn parts(&self) -> (Option<&str>, &'static str) {
        match self {
            Self::Coordinator { .. } => (None, "coordinator"),
            Self::ClaimAssessment {..}=>(None,"claim_assessment"),
            Self::Handoff { .. } => (None, "handoff"),
            Self::TaskReplacement{operation}=>(Some(operation.old()),"task_replacement"),
            Self::PromptGraphPin{id,..}=>(Some(id),"prompt_graph_pin"),
            Self::GraphProposal{..}=>(None,"graph_proposal"),
            Self::Create { .. } => (None, "create"),
            Self::Add { id, .. } => (Some(id), "add"),
            Self::Edit { id, .. } => (Some(id), "edit"),
            Self::OwnerPrompt{id,..}=>(Some(id),"owner_prompt"),
            Self::OwnerTaskInput{id,..}=>(Some(id),"owner_task_input"),
            Self::Delegate {id,..} => (Some(id),"delegate"),
            Self::Assign { id, .. } => (Some(id), "assign"),
            Self::Claim { id, .. } => (Some(id), "claim"),
            Self::Running { id, .. } => (Some(id), "running"),
            Self::Finish { id, .. } => (Some(id), "finish"),
            Self::Cancel { id, .. } => (Some(id), "cancel"),
            Self::Invalidate { id, .. } => (Some(id), "invalidate"),
            Self::Retry { id, .. } => (Some(id), "retry"),
            Self::Recover { id, .. } => (Some(id), "recover"),
            Self::Lifecycle{id,..}=>(Some(id),"lifecycle"),
            Self::TodoAdd{task,..}=>(Some(task),"todo_add"),
            Self::TodoStatus{task,..}=>(Some(task),"todo_status"),
            Self::TodoRename{task,..}=>(Some(task),"todo_rename"),
            Self::Checkpoint { id, .. } => (Some(id), "checkpoint"),
            Self::SummaryDispatch{operation}=>(Some(operation.task()),"summary_dispatch"),
            Self::SummaryCommit{id,..}=>(Some(id),"summary_commit"),
        }
    }
}
#[derive(Clone)]
struct TaskRecord {
    task: StudyTask,
    /// Immutable replay-derived legacy delegation origin; never inferred from edited parent_id.
    legacy_board_delegation:Option<board_snapshot::LegacyBoardDelegation>,
    /// Pending revision consumed by the current attempt; replay-derived.
    claim_from_revision:Option<u64>,
    /// Actual Claim sequence (not the pre-claim pending revision).
    attempt_claim_revision:Option<u64>,
    graph_pin:Option<SavedTaskGraphPin>,
    /// Replay-derived revision of the last task change other than an exact
    /// reviewed graph pin. A graph-only revision chain may retain original
    /// delegation provenance; every other task revision invalidates it.
    last_non_graph_pin_revision:u64,
    /// The exact dependency results consumed by the latest attempt. Preserved
    /// when it succeeds; reset on explicit retry. Prior fences live in history.
    consumed: Vec<DependencyFence>,
    created: u64,
    checkpoints: u64,
    last_checkpoint: Option<u64>,
    timeline: TaskTimeline,
    lifecycle_next:u32,
    descriptor_reviewed:bool,
    attempt_descriptor:Option<litshop_plugins::lifecycle_wire::TaskDescriptor>,
    permanent_descriptor_title:Option<String>,
    summary_source_revision:u64,
    summary_reports:Vec<String>,
    summary:Option<crate::task_summary::TaskSummary>,
    // Legacy journals allowed checklist edits after successful completion.
    // Replaying them must preserve bytes/history, but their old success may
    // no longer authorize new work until an explicit retry and later success.
    checklist_changed_after_success:bool,
}
#[derive(Clone, Default)]
struct Projection {
    title: String,
    goal: String,
    revision: u64,
    tasks: BTreeMap<String, TaskRecord>,
    runs: BTreeSet<String>,
    /// Compact global receipt identity fence; bounded by journal policy.
    completed_artifact_ids:BTreeSet<Uuid>,
    todos:BTreeMap<String,StudyTodo>,
    owner_task_inputs:BTreeMap<String,OwnerTaskInput>,
    coordinator: coordinator::CoordinatorProjection,
    /// Replay-derived: a legacy resident has crossed its first explicitly
    /// typed owner binding transition. All later journal actions must honor
    /// the same dedicated-task restrictions as new reservations.
    typed_resident_task:Option<String>,
    handoffs: handoff::HandoffProjection,
    replacements:task_replacement::TaskReplacementProjection,
    claims:BTreeMap<String,crate::claim_assessment::ClaimAssessmentRecord>,
    graph_proposals:BTreeMap<String,GraphProposalRecord>,
    graph_control_scope:Option<GraphControlScopeRecord>,
    summary_dispatch:summary_dispatch::SummaryDispatchProjection,
}

fn is_false(v:&bool)->bool{!*v}
fn bounded(text: &str, limit: usize, empty: bool, field: &str) -> Result<()> {
    ensure!(
        text.len() <= limit && !text.contains('\0') && (empty || !text.trim().is_empty()),
        "Invalid {field}"
    );
    Ok(())
}
fn valid_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id)
}
fn new_id() -> String {
    Uuid::new_v4().to_string()
}

impl Projection {
    fn task(&self, id: &str) -> Result<&TaskRecord> {
        self.tasks
            .get(id)
            .ok_or_else(|| anyhow!("Unknown research task"))
    }
    fn current(&self, id: &str, expected: u64) -> Result<&TaskRecord> {
        let record = self.task(id)?;
        ensure!(
            record.task.revision == expected,
            "Research task changed; review current revision"
        );
        Ok(record)
    }
    fn attempt(&self, id: &str, run: &str) -> Result<&TaskRecord> {
        let record = self.task(id)?;
        ensure!(
            record.task.status.is_active() && record.task.active_run.as_deref() == Some(run),
            "Stale or completed research attempt"
        );
        Ok(record)
    }
    /// Explicit new intent is enforced even when replaying a correctly
    /// rehashed journal. Historic pre-reservation assignments retain older
    /// replay semantics, but newly authored actions always fence either kind.
    fn resident_task(&self,id:&str,current:bool)->bool{
        self.typed_resident_task.as_deref()==Some(id)||self.coordinator.main.as_ref().is_some_and(|m|m.resident_reservation.as_ref().is_some_and(|r|r.task_id==id)||(current&&m.resident_verifier.as_ref().is_some_and(|r|r.task_id==id)))
    }
    fn validate_resident_transition(&self,id:&str,binding:Option<u64>,current:bool)->Result<()>{
        if !self.resident_task(id,current)&&binding.is_none(){return Ok(())}
        let main=self.coordinator.main.as_ref().context("Dedicated resident Coordinator missing")?;
        let resident=main.resident_verifier.as_ref().context("Dedicated resident launch/scope approval required")?;
        ensure!(binding==Some(resident.sequence)&&resident.task_id==id&&main.phase==coordinator::CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(&resident.coordinator)
            &&resident.association_revision.is_some(),"Dedicated resident transition requires exact reviewed actor and association binding");
        let t=self.task(id)?;ensure!(t.graph_pin.is_none()&&t.task.parent_id.is_none()&&t.task.dependencies.is_empty()&&t.task.assigned_agent.as_ref().is_some_and(|a|a.binding.as_ref()==Some(&(resident.target_role.binding_id.clone(),resident.target_role.binding_revision))),"Dedicated resident task structure changed");Ok(())
    }
    fn validate_spec(&self, id: &str, spec: &TaskSpec,current:bool) -> Result<()> {
        bounded(&spec.title, MAX_TITLE, false, "task title")?;
        bounded(&spec.prompt, MAX_TEXT, false, "task prompt")?;
        if let Some(config)=&spec.prompt_config{config.validate()?;}
        ensure!(
            spec.dependencies.len() <= MAX_STUDY_DEPENDENCIES,
            "Too many dependencies"
        );
        let mut unique = BTreeSet::new();
        for dep in &spec.dependencies {
            ensure!(
                dep != id && valid_id(dep) && unique.insert(dep)&&!self.resident_task(dep,current),
                "Invalid or duplicate dependency"
            );
            let record = self.task(dep)?;
            ensure!(
                record.task.status != TaskStatus::Invalidated,
                "Invalidated task cannot be a new dependency"
            );
        }
        if let Some(parent) = &spec.parent_id {
            ensure!(
                parent != id
                    && valid_id(parent)&&!self.resident_task(parent,current)
                    && self.task(parent)?.task.status != TaskStatus::Invalidated,
                "Invalid parent task"
            );
        }
        // Walk the proposed dependencies and parent chain separately; both
        // graphs must remain acyclic. Iterative traversal avoids stack overflow.
        let mut pending: Vec<&str> = spec.dependencies.iter().map(String::as_str).collect();
        let mut seen = BTreeSet::new();
        while let Some(node) = pending.pop() {
            ensure!(node != id, "Research dependency cycle");
            if seen.insert(node) {
                pending.extend(
                    self.task(node)?
                        .task
                        .dependencies
                        .iter()
                        .map(String::as_str),
                );
            }
        }
        let mut node = spec.parent_id.as_deref();
        let mut seen = BTreeSet::new();
        while let Some(parent) = node {
            ensure!(parent != id && seen.insert(parent), "Research parent cycle");
            node = self.task(parent)?.task.parent_id.as_deref();
        }
        Ok(())
    }
    /// Topologically evaluate succeeded results including transitive fences.
    /// Invalidating an upstream node never erases a downstream historical
    /// result but makes it ineligible to authorize a new claim.
    // current=false is exclusively for validating old journal transitions:
    // they used the historical dependency rule. All visible projections and
    // newly committed transitions must use the strict current rule.
    fn usable(&self, current:bool) -> BTreeSet<String> {
        let mut remaining = BTreeMap::<&str, usize>::new();
        let mut children = BTreeMap::<&str, Vec<&str>>::new();
        for (id, record) in &self.tasks {
            remaining.insert(id, record.task.dependencies.len());
            for dep in &record.task.dependencies {
                children.entry(dep).or_default().push(id);
            }
        }
        let mut ready: Vec<&str> = remaining
            .iter()
            .filter_map(|(&id, &n)| (n == 0).then_some(id))
            .collect();
        let mut usable = BTreeSet::new();
        while let Some(id) = ready.pop() {
            let record = &self.tasks[id];
            if record.task.status == TaskStatus::Succeeded
                && (!current || !record.checklist_changed_after_success)
                && record.consumed.len() == record.task.dependencies.len()
                && record
                    .consumed
                    .iter()
                    .zip(&record.task.dependencies)
                    .all(|(f, dep)| {
                        &f.id == dep
                            && usable.contains(dep)
                            && self.tasks[dep].task.revision == f.revision
                    })
            {
                usable.insert(id.to_owned());
            }
            for &child in children.get(id).into_iter().flatten() {
                let count = remaining.get_mut(child).expect("validated dependency");
                *count -= 1;
                if *count == 0 {
                    ready.push(child);
                }
            }
        }
        usable
    }
    fn fences(&self, id: &str,current:bool) -> Result<Vec<DependencyFence>> {
        let record = self.task(id)?;
        let usable = self.usable(current);
        ensure!(
            record
                .task
                .dependencies
                .iter()
                .all(|dep| usable.contains(dep)),
            "Research dependencies are not ready"
        );
        Ok(record
            .task
            .dependencies
            .iter()
            .map(|dep| DependencyFence {
                id: dep.clone(),
                revision: self.tasks[dep].task.revision,
            })
            .collect())
    }
    fn active_descendant(&self, id: &str) -> bool {
        let mut descendants = BTreeSet::from([id]);
        let mut children = BTreeMap::<&str, Vec<&str>>::new();
        for (child, record) in &self.tasks {
            for dep in &record.task.dependencies {
                children.entry(dep).or_default().push(child);
            }
        }
        let mut stack = vec![id];
        while let Some(node) = stack.pop() {
            for &child in children.get(node).into_iter().flatten() {
                if self.tasks[child].task.status.is_active() {
                    return true;
                }
                if descendants.insert(child) {
                    stack.push(child);
                }
            }
        }
        false
    }
    fn snapshot(&self) -> StudySnapshot {
        let usable = self.usable(true);
        let mut records: Vec<_> = self.tasks.values().collect();
        records.sort_unstable_by_key(|r| r.created);
        let tasks = records
            .into_iter()
            .map(|r| {
                let mut task = r.task.clone();
                task.result_usable = usable.contains(&task.id);
                task.blocked_by = task
                    .dependencies
                    .iter()
                    .filter(|dep| !usable.contains(*dep))
                    .cloned()
                    .collect();
                task
            })
            .collect();
        StudySnapshot {
            title: self.title.clone(),
            goal: self.goal.clone(),
            revision: self.revision,
            tasks,
        }
    }
    fn update(&mut self, id: &str, seq: u64, f: impl FnOnce(&mut TaskRecord)) {
        let record = self.tasks.get_mut(id).expect("validated task");
        f(record);
        record.task.revision = seq;
        record.last_non_graph_pin_revision = seq;
    }
    fn dashboard(&self) -> StudyDashboard {
        StudyDashboard { schedule:self.snapshot(), timelines:self.tasks.iter().map(|(id,record)|(id.clone(),record.timeline.clone())).collect(),
            todos:{let mut v=self.todos.values().cloned().collect::<Vec<_>>();v.sort_by_key(|t|(t.created_ms,t.id.clone()));v},
            task_summaries:self.tasks.iter().filter_map(|(id,r)|r.summary.as_ref().filter(|summary|
                summary.source.attempt_id==r.timeline.last_run&&summary.source.task_revision==r.task.revision
                &&summary.source.source_revision==r.summary_source_revision&&crate::task_summary::eligible(r.task.status)).map(|s|(id.clone(),s.clone()))).collect(),
            permanent_task_titles:self.tasks.iter().filter_map(|(id,r)|r.permanent_descriptor_title.as_ref().map(|title|(id.clone(),title.clone()))).collect() }

    }
    fn observe_time(&mut self, action:&Action,time:u64) {
        match action{
            Action::Coordinator { operation } => { self.observe_coordinator(operation,time); return; },
            Action::Handoff { operation } => { self.observe_handoff(operation,time); return; },
            Action::TaskReplacement{operation}=>{self.observe_task_replacement(operation,time);return;},
            Action::PromptGraphPin{..}|Action::SummaryDispatch{..}=>return, // configuration/derived work, not task execution time
            Action::GraphProposal{operation}=>{self.observe_graph_proposal(operation,time);return;}
            Action::OwnerTaskInput{message_id,..}=>{
                if let Some(input)=self.owner_task_inputs.get_mut(message_id){input.created_ms=time;}
                return; // no fake work time/task activity or model delivery
            },
            Action::TodoAdd{id,..}=>{if let Some(t)=self.todos.get_mut(id){t.created_ms=time;t.updated_ms=time;}},
            Action::TodoStatus{id,status,..}=>{if let Some(t)=self.todos.get_mut(id){
                t.updated_ms=time;
                match status{
                    TodoStatus::Pending=>{t.started_ms=None;t.ended_ms=None;}
                    TodoStatus::Running=>{t.started_ms=Some(time);t.ended_ms=None;}
                    TodoStatus::Done=>t.ended_ms=Some(time),
                    TodoStatus::Invalidated=>t.invalidated_ms=Some(time),
                }
            }},
            Action::TodoRename{id,..}=>{if let Some(t)=self.todos.get_mut(id){t.updated_ms=time;}},
            _=>{}
        }
        let (id,_)=action.parts();
        let Some(record)=id.and_then(|id|self.tasks.get_mut(id)) else{return;};
        if matches!(action,Action::SummaryCommit{..}){
            if let Some(summary)=record.summary.as_mut(){summary.committed_at_ms=time;}
            return;
        }
        if matches!(action,Action::Finish{status:TaskStatus::Succeeded,..})&&record.descriptor_reviewed {
            let revision=record.task.revision;
            if let Some(summary)=record.summary.as_mut().filter(|s|s.committed_at_ms==0&&s.source.task_revision==revision){
                summary.committed_at_ms=time;
            }
        }
        let t=&mut record.timeline;
        t.updated_ms=time;
        match action {
            Action::Add{..}|Action::Delegate{..}=>t.created_ms=time,
            Action::Claim{run,..}=>{
                t.attempt_count+=1;t.claimed_ms=Some(time);t.started_ms=None;t.ended_ms=None;t.last_run=Some(run.clone());t.last_agent=None;
            }
            Action::Running{agent,..}=>{t.started_ms=Some(time);t.last_agent=agent.clone();}
            Action::Retry{..}=>{
                // Pending after explicit retry has no dispatched current run.
                // A subsequent pending cancel/invalidate must not inherit
                // the completed prior run, its identity, or its timings.
                t.claimed_ms=None;t.started_ms=None;t.ended_ms=None;t.last_run=None;t.last_agent=None;
            }
            Action::Finish{..}|Action::Recover{..}=>t.ended_ms=Some(time),
            Action::Invalidate{..}=>t.invalidated_ms=Some(time),
            Action::Checkpoint{..}=>t.checkpoints=record.checkpoints,
            _=>{}
        }
    }

    fn todo_task(&mut self,task:&str,expected:u64,run:&Option<String>,current:bool)->Result<()>{
        let t=&self.current(task,expected)?.task;
        ensure!(t.status!=TaskStatus::Invalidated&&t.active_run==*run,"Checklist task or attempt changed");
        if t.status==TaskStatus::Succeeded {
            ensure!(!current,"Completed task checklist is frozen; explicitly retry the task before editing");
            self.tasks.get_mut(task).expect("checked task").checklist_changed_after_success=true;
        }
        Ok(())
    }
    fn todo_current(&self,id:&str,task:&str,expected:u64)->Result<&StudyTodo>{
        let item=self.todos.get(id).context("Unknown checklist item")?;
        ensure!(item.task_id==task&&item.revision==expected&&item.status!=TodoStatus::Invalidated,"Checklist item changed or invalidated");
        Ok(item)
    }
    fn unresolved_todos(&self,task:&str)->bool{
        self.todos.values().any(|t|t.task_id==task&&matches!(t.status,TodoStatus::Pending|TodoStatus::Running))
    }
    fn apply(&mut self, seq: u64, action: &Action,current:bool) -> Result<()> {
        ensure!(
            seq == self.revision + 1 && seq <= MAX_STUDY_EVENTS,
            "Research journal sequence mismatch/limit"
        );
        ensure!(
            matches!(action, Action::Create { .. }) == (seq == 1),
            "Missing or repeated research journal creation"
        );
        match action {
            Action::Coordinator { operation } => self.apply_coordinator(seq, operation, current)?,
            Action::Handoff { operation } => self.apply_handoff(seq, operation,current)?,
            Action::TaskReplacement{operation}=>self.apply_task_replacement(seq,operation)?,
            Action::ClaimAssessment {operation}=>self.apply_claim(seq,operation)?,
            Action::PromptGraphPin{id,expected,pin}=>{ensure!(!self.resident_task(id,current),"Dedicated resident cannot have a prompt graph pin");self.apply_graph_pin(seq,id,*expected,pin)?;},
            Action::GraphProposal{operation}=>self.apply_graph_proposal(seq,operation,current)?,
            Action::Create { title, goal } => {
                bounded(title, MAX_TITLE, false, "study title")?;
                bounded(goal, MAX_TEXT, true, "study goal")?;
                self.title = title.clone();
                self.goal = goal.clone();
            }
            Action::Add { id, spec } | Action::Delegate { id, spec, .. } => {
                let mut legacy_board_delegation=None;
                let assigned=if let Action::Delegate { agent, parent_run, .. }=action {
                    agent.validate()?;
                    let parent=spec.parent_id.as_deref().context("Missing parent task")?;
                    let record=self.attempt(parent,parent_run)?;
                    ensure!(record.task.status==TaskStatus::Running &&
                        record.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).is_some_and(|r|r.role==crate::study_project::StudyAgentRole::Coordinator),
                        "Delegation requires the exact running coordinator");
                    ensure!(agent.binding.is_some(),"Child requires a saved project role");
                    let origin=record.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).context("Missing Coordinator provenance")?;
                    legacy_board_delegation=Some(board_snapshot::LegacyBoardDelegation{parent_task_id:parent.to_owned(),
                        parent_attempt_id:parent_run.clone(),event_sequence:seq,project_id:origin.project_id.clone(),project_generation:origin.project_generation});
                    if let Some(config)=&spec.prompt_config{
                        let (binding,revision)=agent.binding.as_ref().context("Missing child binding")?;
                        config.validate_origin(&origin.project_id,origin.project_generation,parent,binding,*revision,None)?;
                    }
                    Some(agent.clone())
                }else{ensure!(spec.prompt_config.is_none(),"Prompt configuration requires reviewed delegation");None};
                ensure!(
                    valid_id(id)
                        && !self.tasks.contains_key(id)
                        && self.coordinator.main.as_ref().is_none_or(|m|m.conversation_id!=*id)
                        && self.tasks.len() < MAX_STUDY_TASKS,
                    "Invalid or excessive research task IDs"
                );
                self.validate_spec(id, spec,current)?;
                self.tasks.insert(
                    id.clone(),
                    TaskRecord {
                        task: StudyTask {
                            prompt_config:spec.prompt_config.clone(), id: id.clone(),
                            title: spec.title.clone(),
                            prompt: spec.prompt.clone(),
                            dependencies: spec.dependencies.clone(),
                            parent_id: spec.parent_id.clone(),
                            status: TaskStatus::Pending,
                            revision: seq,
                            last_output: None,
                            active_run: None,
                            blocked_by: vec![],
                            result_usable:false, assigned_agent:assigned,
                        },
                        legacy_board_delegation,
                        claim_from_revision:None,
                        attempt_claim_revision:None,
                        graph_pin:None,
                        last_non_graph_pin_revision:seq,
                        consumed: vec![],
                        created: seq,
                        checkpoints: 0,
                        last_checkpoint: None,
                        timeline: TaskTimeline::default(),
                        lifecycle_next:0,descriptor_reviewed:false,attempt_descriptor:None,permanent_descriptor_title:None,
                        summary_source_revision:0,
                        summary_reports:Vec::new(),
                        summary:None,
                        checklist_changed_after_success:false,
                    },
                );
            }
            Action::Edit { id, expected, spec } => {
                ensure!(!self.resident_task(id,current),"Dedicated resident cannot be repurposed through ordinary task editing");
                ensure!(self.replacement_target_unedited(id,*expected),"Replacement has an exact pending owner handoff; edit would strand it");
                ensure!(
                    self.current(id, *expected)?.task.status == TaskStatus::Pending,
                    "Only pending research tasks can be edited; retry or create a new task"
                );
                ensure!(spec.prompt_config.is_none(),"Raw task edit cannot change frozen prompt configuration");
                self.validate_spec(id, spec,current)?;
                self.update(id, seq, |r| {
                    r.task.title = spec.title.clone();
                    r.task.prompt = spec.prompt.clone();
                    r.task.dependencies = spec.dependencies.clone();
                    r.task.parent_id = spec.parent_id.clone();
                });
            }
            Action::OwnerPrompt{id,expected,prompt}=>{
                ensure!(!self.resident_task(id,current),"Dedicated resident prompt requires its owner launch review");
                ensure!(self.replacement_target_unedited(id,*expected),"Replacement has an exact pending owner handoff; edit would strand it");
                let task=&self.current(id,*expected)?.task;
                ensure!(task.status==TaskStatus::Pending&&task.active_run.is_none(),"Only an exact pending task can accept a saved owner prompt");
                bounded(prompt,MAX_TEXT,false,"owner task prompt")?;
                ensure!(task.prompt!=*prompt,"Owner task prompt has not changed");
                // Only prompt and revision change. Parent, dependencies, role,
                // task route, existing claims and sibling attempts stay intact.
                self.update(id,seq,|r|r.task.prompt=prompt.clone());
            }
            Action::OwnerTaskInput{id,expected,project_id,project_generation,run,message_id,text}=>{
                let task=&self.current(id,*expected)?.task;
                ensure!(task.status==TaskStatus::Running&&task.active_run.as_deref()==Some(run.as_str()),"Owner input belongs to a stale or nonrunning task attempt");
                bounded(text,MAX_TEXT,false,"retained owner task input")?;
                ensure!(valid_id(project_id)&&*project_generation>0&&valid_id(message_id)&&valid_id(run)
                    &&!self.owner_task_inputs.contains_key(message_id)&&self.owner_task_inputs.len()<MAX_OWNER_TASK_INPUTS
                    &&self.owner_task_inputs.values().filter(|m|m.task_id==*id).count()<MAX_OWNER_INPUTS_PER_TASK,
                    "Invalid or excessive retained owner input");
                self.owner_task_inputs.insert(message_id.clone(),OwnerTaskInput{id:message_id.clone(),
                    project_id:project_id.clone(),project_generation:*project_generation,task_id:id.clone(),
                    task_revision:*expected,attempt_id:run.clone(),text:text.clone(),sequence:seq,created_ms:0,
                    delivery:OwnerTaskInputDelivery::Undelivered});
                // Deliberately no task revision/output, role, scope or queue
                // transition. This is owner evidence retained but not sent.
            }
            Action::Assign { id, expected, agent } => {
                ensure!(!self.resident_task(id,current),"Dedicated resident cannot be reassigned through ordinary task editing");
                ensure!(self.replacement_target_unedited(id,*expected),"Replacement has an exact pending owner handoff; edit would strand it");
                agent.validate()?;
                let task = &self.current(id, *expected)?.task;
                ensure!(task.status == TaskStatus::Pending, "Only a pending task can be assigned");
                ensure!(task.assigned_agent.as_ref() != Some(agent), "Agent already assigned");
                self.update(id, seq, |r| r.task.assigned_agent = Some(agent.clone()));
            }
            Action::Claim {
                id,
                expected,
                run,
                dependencies,resident_binding,
            } => {
                self.validate_resident_transition(id,*resident_binding,current)?;
                ensure!(
                    self.current(id, *expected)?.task.status == TaskStatus::Pending,
                    "Research task not pending"
                );
                ensure!(
                    valid_id(run)
                        && !self.runs.contains(run)
                        && self
                            .tasks
                            .values()
                            .filter(|r| r.task.status.is_active())
                            .count()
                            < MAX_STUDY_CONCURRENCY,
                    "Invalid attempt or concurrency limit"
                );
                ensure!(
                    &self.fences(id,current)? == dependencies,
                    "Research dependency result changed"
                );
                if resident_binding.is_some(){self.typed_resident_task=Some(id.clone());}
                self.runs.insert(run.clone());
                self.update(id, seq, |r| {
                    r.task.status = TaskStatus::Claimed;
                    r.task.active_run = Some(run.clone());
                    r.claim_from_revision=Some(*expected);
                    r.attempt_claim_revision=Some(seq);
                    r.consumed = dependencies.clone();
                    r.lifecycle_next=0;r.descriptor_reviewed=false;r.attempt_descriptor=None;
                });
            }
            Action::Running { id, run, agent, descriptor_reviewed } => {
                if self.resident_task(id,current){let m=self.coordinator.main.as_ref().and_then(|m|m.resident_verifier.as_ref()).context("Missing reviewed resident binding")?;ensure!(!*descriptor_reviewed&&agent.as_ref().is_some_and(|a|a.prompt_graph.is_none()&&a.role.as_ref()==Some(&m.target_role)),"Resident attempt cannot use ordinary task lifecycle or graph");}
                ensure!(!*descriptor_reviewed||agent.as_ref().and_then(|a|a.role.as_ref()).is_some(),"Same-actor descriptor needs exact saved role");
                if let Some(agent)=agent{agent.validate()?;}
                ensure!(self.coordinator.main.is_none()||agent.as_ref().and_then(|a|a.role.as_ref()).is_none_or(|r|r.role!=crate::study_project::StudyAgentRole::Coordinator),
                    "Research uses a distinct main Coordinator; a child cannot claim that role");
                if let Some(choice) = &self.attempt(id, run)?.task.assigned_agent {
                    ensure!(agent.as_ref().is_some_and(|a| choice.matches(a)), "Launch does not match the assigned task profile");
                }
                ensure!(
                    self.attempt(id, run)?.task.status == TaskStatus::Claimed,
                    "Attempt was already started"
                );
                if current {
                    ensure!(self.attempt(id,run)?.consumed==self.fences(id,true)?,
                        "Research dependency result changed before dispatch");
                }
                self.update(id, seq, |r| {r.task.status = TaskStatus::Running;r.descriptor_reviewed=*descriptor_reviewed;});
            }
            Action::Finish {
                id,
                run,
                status,
                output,artifacts,
            } => {
                let record = self.attempt(id, run)?;
                ensure!(!self.resident_task(id,current)||*status!=TaskStatus::Succeeded,"Persistent verifier cannot complete as one-shot success");
                ensure!(
                    status.finishable()
                        && (*status != TaskStatus::Succeeded
                            || record.task.status == TaskStatus::Running),
                    "Invalid research attempt completion"
                );
                bounded(output, MAX_TEXT, true, "task output")?;
                if *status == TaskStatus::Succeeded {
                    ensure!(!self.unresolved_todos(id),"Unfinished checklist items prevent task completion");
                    ensure!(
                        record.consumed == self.fences(id,current)?,
                        "Research dependencies changed during attempt"
                    );
                }
                let descriptor=if *status==TaskStatus::Succeeded&&record.descriptor_reviewed{
                    record.attempt_descriptor.as_ref().zip(record.timeline.last_agent.as_ref()).and_then(|(d,a)|{
                        let role=a.role.as_ref()?;
                        (record.permanent_descriptor_title.as_ref().is_none_or(|title|title==&d.title)).then(||crate::task_summary::TaskSummary{
                            source:crate::task_summary::SummarySource{project_id:role.project_id.clone(),project_generation:role.project_generation,
                                task_id:id.clone(),task_revision:seq,source_revision:seq,attempt_id:Some(run.clone())},
                            profile:crate::task_summary::TaskSummaryProfile{profile_id:a.profile_id.clone(),profile_revision:a.profile_revision},
                            title:d.title.clone(),overview:d.summary.clone(),committed_at_ms:0
                        })
                    })
                }else{None};
                if let Some(s)=&descriptor{s.validate()?;}
                if let Some(batch)=artifacts{
                    ensure!(*status==TaskStatus::Succeeded,"Artifact provenance cannot be attached to an uncompleted result");
                    let ids=checked_artifact_ids(batch,record)?;
                    ensure!(self.completed_artifact_ids.len()+ids.len()<=MAX_DURABLE_ARTIFACT_RECEIPTS
                        &&ids.is_disjoint(&self.completed_artifact_ids),"Repeated or over-budget committed artifact identity");
                    self.completed_artifact_ids.extend(ids);
                }
                self.update(id, seq, |r| {
                    r.task.status = *status;
                    r.task.last_output = Some(output.clone());
                    r.task.active_run = None;
                    if let Some(summary)=descriptor{
                        r.permanent_descriptor_title.get_or_insert_with(||summary.title.clone());r.summary=Some(summary);
                    }
                });
            }
            Action::Cancel {
                id,
                expected,
                reason,
            } => {
                ensure!(!self.resident_task(id,current),"Dedicated resident cannot be cancelled as an ordinary pending task");
                let status = self.current(id, *expected)?.task.status;
                bounded(reason, MAX_TEXT, false, "cancel reason")?;
                // An active worker must first acknowledge termination via
                // finish(token, Cancelled). Otherwise cancellation could free
                // a slot while the previous external execution remains live.
                ensure!(status == TaskStatus::Pending, "Only pending tasks can cancel directly; running attempts require worker termination acknowledgement");
                self.update(id, seq, |r| r.task.status = TaskStatus::Cancelled);
            }
            Action::Invalidate {
                id,
                expected,
                reason,
            } => {
                ensure!(!self.resident_task(id,current),"Dedicated resident cannot be invalidated through ordinary task editing");
                let status = self.current(id, *expected)?.task.status;
                bounded(reason, MAX_TEXT, false, "invalidation reason")?;
                ensure!(
                    !status.is_active()
                        && status != TaskStatus::Invalidated
                        && !self.active_descendant(id),
                    "Cannot invalidate active attempt or prerequisite of active work"
                );
                self.update(id, seq, |r| r.task.status = TaskStatus::Invalidated);
            }
            Action::Retry {
                id,
                expected,
                reason,resident_binding,
            } => {
                self.validate_resident_transition(id,*resident_binding,current)?;
                ensure!(resident_binding.is_none_or(|binding|binding.checked_add(1)==Some(seq)),"Resident retry must immediately follow its new owner-reviewed renewal event");
                let status = self.current(id, *expected)?.task.status;
                bounded(reason, MAX_TEXT, false, "retry reason")?;
                // A succeeded task can be explicitly rerun only if no active
                // dependents consume it. This makes downstream results stale
                // until their own explicit rerun, never silently replayed.
                ensure!(
                    (status.retryable() || status == TaskStatus::Succeeded)
                        && !self.active_descendant(id),
                    "Research task cannot be retried"
                );
                if resident_binding.is_some(){self.typed_resident_task=Some(id.clone());}
                self.update(id, seq, |r| {
                    r.task.status = TaskStatus::Pending;
                    r.task.last_output = None;
                    r.task.active_run = None;
                    r.claim_from_revision=None;
                    r.attempt_claim_revision=None;
                    r.consumed.clear();
                    r.checklist_changed_after_success=false;
                });
            }
            Action::Lifecycle{id,run,index,event}=>{
                ensure!(!self.resident_task(id,current),"Dedicated tool-free resident cannot publish ordinary lifecycle receipts");
                let record=self.attempt(id,run)?;
                ensure!(record.task.status==TaskStatus::Running&&record.lifecycle_next==*index&&*index<128,"Lifecycle event is stale or out of order");
                ensure!(serde_json::to_vec(event)?.len()<=32*1024,"Lifecycle event exceeds journal budget");
                if let crate::lifecycle_tools::LifecycleEvent::Descriptor{value}=event{
                    value.validate()?;
                    ensure!(record.descriptor_reviewed&&record.attempt_descriptor.is_none(),"Descriptor tool not reviewed or duplicate");
                    ensure!(record.permanent_descriptor_title.as_ref().is_none_or(|t|t==&value.title),"Permanent task title differs");
                    self.tasks.get_mut(id).expect("checked task").attempt_descriptor=Some(value.clone());
                }
                self.tasks.get_mut(id).expect("checked task").lifecycle_next+=1;
            }
            Action::TodoAdd{id,task,expected_task,run,title}=>{
                self.todo_task(task,*expected_task,run,current)?;
                bounded(title,MAX_TITLE,false,"checklist item")?;
                ensure!(valid_id(id)&&!self.todos.contains_key(id)&&self.todos.len()<MAX_STUDY_TODOS&&self.todos.values().filter(|x|x.task_id==*task).count()<MAX_TODOS_PER_TASK,"Checklist limit or duplicate ID");
                self.todos.insert(id.clone(),StudyTodo{id:id.clone(),task_id:task.clone(),title:title.clone(),status:TodoStatus::Pending,revision:seq,created_ms:0,updated_ms:0,started_ms:None,ended_ms:None,invalidated_ms:None,invalidated_reason:None});
            }
            Action::TodoStatus{id,task,expected_task,run,expected,status,reason}=>{
                self.todo_task(task,*expected_task,run,current)?;
                let old=self.todo_current(id,task,*expected)?.status;
                bounded(reason,MAX_TEXT,false,"checklist update reason")?;
                ensure!(old!=*status && match(old,status){
                    (_,TodoStatus::Invalidated)=>true,
                    (TodoStatus::Pending,TodoStatus::Running|TodoStatus::Done)=>true,
                    (TodoStatus::Running,TodoStatus::Pending|TodoStatus::Done)=>true,
                    (TodoStatus::Done,TodoStatus::Pending)=>true,
                    _=>false,
                },"Invalid checklist transition");
                let item=self.todos.get_mut(id).expect("checked item");item.status=*status;item.revision=seq;
                // Project only the exact invalidation reason; ordinary
                // start/done/reopen reasons remain in the append-only history.
                if *status==TodoStatus::Invalidated{item.invalidated_reason=Some(reason.clone());}
            }
            Action::TodoRename{id,task,expected_task,run,expected,title,reason}=>{
                self.todo_task(task,*expected_task,run,current)?;
                self.todo_current(id,task,*expected)?;
                bounded(title,MAX_TITLE,false,"checklist title")?;bounded(reason,MAX_TEXT,false,"checklist rename reason")?;
                let item=self.todos.get_mut(id).expect("checked item");item.title=title.clone();item.revision=seq;
            }
            Action::Checkpoint {
                id,
                expected,
                observed_status,
                spec,
            } => {
                let current = self.current(id, *expected)?;
                ensure!(
                    current.task.status == *observed_status,
                    "checkpoint task status differs"
                );
                spec.validate()?;
                // Never update task revision, attempts, consumed dependency
                // fences, last output or execution status for a checkpoint.
                let record = self.tasks.get_mut(id).context("checkpoint task missing")?;
                record.checkpoints = record
                    .checkpoints
                    .checked_add(1)
                    .context("checkpoint count overflow")?;
                record.last_checkpoint = Some(seq);
            }
            Action::SummaryDispatch{operation}=>self.apply_summary_dispatch(seq,operation)?,
            Action::SummaryCommit{id,summary,permanent_title,dispatch_id}=>{
                summary.validate()?;
                let record=self.task(id)?;
                if *permanent_title{
                    summary.validate_new()?;
                    ensure!(record.permanent_descriptor_title.as_ref().is_none_or(|title|title==&summary.title),"Permanent task title differs");
                }else{
                    // Historical loose summaries never established a stable
                    // title. They cannot be inserted by a current writer, or
                    // downgrade a task after a new-format title is committed.
                    ensure!(!current&&record.permanent_descriptor_title.is_none(),"Legacy summary cannot change permanent task metadata");
                }
                ensure!(!record.descriptor_reviewed&&crate::task_summary::eligible(record.task.status)&&summary.committed_at_ms==0
                    &&summary.source.task_id==*id&&summary.source.task_revision==record.task.revision
                    &&summary.source.source_revision==record.summary_source_revision
                    &&summary.source.attempt_id==record.timeline.last_run,
                    "task summary source changed");
                ensure!(record.summary.as_ref().is_none_or(|s|s.source.source_revision<summary.source.source_revision),
                    "duplicate or obsolete task summary");
                self.settle_summary_commit(seq,summary,dispatch_id.as_deref(),*permanent_title)?;
                let record=self.tasks.get_mut(id).expect("checked task");
                if *permanent_title{record.permanent_descriptor_title.get_or_insert_with(||summary.title.clone());}
                record.summary=Some(summary.clone());
            },
            Action::Recover { id, run } => {
                self.attempt(id, run)?;
                self.update(id, seq, |r| {
                    r.task.status = TaskStatus::Interrupted;
                    r.task.active_run = None;
                });
            }
        }
        // Summary commits are derived output, not a new summary signal
        // and not a dependency/result or task-revision mutation.
        if !matches!(action,Action::OwnerTaskInput{..}|Action::SummaryCommit{..}|Action::SummaryDispatch{..}|Action::PromptGraphPin{..}|Action::Lifecycle{event:
            crate::lifecycle_tools::LifecycleEvent::Question{..}|crate::lifecycle_tools::LifecycleEvent::Answer{..}
            |crate::lifecycle_tools::LifecycleEvent::QuestionDenied{..}|crate::lifecycle_tools::LifecycleEvent::QuestionInterrupted{..},..}) {
            if let Some(record)=action.parts().0.and_then(|id|self.tasks.get_mut(id)){
                record.summary_source_revision=seq;
                let report=match action{
                    Action::Retry{..}|Action::Claim{..}=>{record.summary_reports.clear();None},
                    Action::Checkpoint{spec,..}=>Some(spec.narrative.as_str()),
                    Action::Finish{output,..}=>Some(output.as_str()),
                    Action::Lifecycle{event,..}=>match event{
                        crate::lifecycle_tools::LifecycleEvent::Phase{report}=>Some(report.report.as_str()),
                        crate::lifecycle_tools::LifecycleEvent::Completion{report}=>Some(report.report.as_str()),
                        _=>None,
                    },
                    _=>None,
                };
                if let Some(report)=report{
                    if record.summary_reports.len()==4{record.summary_reports.remove(0);}
                    record.summary_reports.push(summary_excerpt(report,768));
                }
            }
        }
        self.revision = seq;
        Ok(())
    }
}
fn summary_excerpt(text:&str, max:usize)->String{
    let mut end=text.len().min(max);
    while !text.is_char_boundary(end){end-=1;}
    text[..end].chars().filter(|c|!c.is_control()||*c=='\n').collect()
}


fn millis() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}
fn hash(seq: u64, time: u64, previous: &str, body: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"litshop-study-journal-v1\0");
    h.update(seq.to_be_bytes());
    h.update(time.to_be_bytes());
    h.update(previous.as_bytes());
    h.update(body.as_bytes());
    format!("{:x}", h.finalize())
}
#[derive(Clone, PartialEq, Eq)]
struct Head {
    seq: u64,
    digest: String,
    bytes: u64,
}
impl Default for Head {
    fn default() -> Self {
        Self {
            seq: 0,
            digest: ZERO_HASH.into(),
            bytes: 0,
        }
    }
}

fn safe_dir(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_dir() && !metadata.file_type().is_symlink(),
        "Invalid scheduler control directory"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Scheduler control directory is a reparse point"
        );
    }
    Ok(path.canonicalize()?)
}
fn safe_file(path: &Path, required: bool) -> Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if !required && e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "Unexpected scheduler control file type"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            metadata.nlink() == 1,
            "Linked scheduler control file is not allowed"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Reparse scheduler control file is not allowed"
        );
    }
    Ok(())
}
// Bind the live lock and DB to physical file identities as well as paths.
// This catches accidental directory/lock replacement, without claiming to
// defend against a hostile local process with equivalent filesystem authority.
pub(crate) fn file_identity(file: &File) -> Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        ensure!(
            m.is_file() && m.nlink() == 1,
            "Invalid linked scheduler file"
        );
        Ok((m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
                FILE_ATTRIBUTE_REPARSE_POINT,
            },
        };
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) } != 0
                && info.nNumberOfLinks == 1
                && info.dwFileAttributes
                    & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
                    == 0,
            "Invalid linked scheduler file"
        );
        Ok((
            info.dwVolumeSerialNumber as u64,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        ))
    }
    #[cfg(not(any(unix, windows)))]
    anyhow::bail!("Scheduler file identity is unavailable")
}
pub(crate) fn path_identity(path: &Path) -> Result<(u64, u64)> {
    safe_file(path, true)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    file_identity(&opts.open(path)?)
}
fn open_connection(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(std::time::Duration::from_millis(500))?;
    connection.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;",
    )?;
    let mode: String = connection.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    ensure!(
        mode.eq_ignore_ascii_case("delete"),
        "Unsupported scheduler journal mode"
    );
    Ok(connection)
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

// Explicit unlock after SQLite drops also releases the advisory lock if a
// concurrently forked child briefly inherited a copy before exec. On crash,
// the operating system closes the process's handles instead.
struct Lease(File);
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Owns an exclusive scheduler lease for its whole lifetime. Multiple local
/// workers may coordinate via one StudyStore behind a Mutex; opening a second
/// writer is rejected immediately. No lease timeout can steal a live owner.
pub struct StudyStore {
    root: PathBuf,
    connection: Connection,
    // Dropped after connection so the next owner cannot race DB shutdown.
    _lease: Lease,
    lock_id: (u64, u64),
    db_id: (u64, u64),
    state: Projection,
    head: Head,
    faulted: bool,
    // Journal is portable history; a copied/reopened scope is not a live
    // local owner grant. The selected scope is activated only by Apply.
    active_graph_scope_revision:Option<u64>,
}
impl StudyStore {
    pub fn create(control_dir: &Path, title: &str, goal: &str) -> Result<Self> {
        // Reject malformed inputs before touching the project.
        let initial = Action::Create {
            title: title.into(),
            goal: goal.into(),
        };
        Projection::default().apply(1, &initial,true)?;
        Self::connect(control_dir, Some(initial), true)
    }
    /// Acquire the existing idle scheduler for an exact archive copy. Do not
    /// run crash recovery or re-dispatch any attempt as a side effect of export.
    pub(crate) fn archive_quiescent(control_dir:&Path)->Result<Self>{
        let store=Self::connect(control_dir,None,false)?;
        ensure!(!store.state.tasks.values().any(|r|r.task.active_run.is_some())
            && !store.state.coordinator.main.as_ref().is_some_and(|m|m.phase.is_open()),
            "Stop the running research before archiving");
        Ok(store)
    }
    /// Copy from the scheduler's retained checked identity, under its
    /// exclusive lifetime lease. A changed file, head or lock invalidates
    /// the entire larger archive rather than producing a partial DB.
    pub(crate) fn archive_sqlite<T>(&self,copy:impl FnOnce(&mut File)->Result<T>)->Result<T>{
        self.healthy()?;
        let p=self.root.join(DB);
        let mut file=File::open(&p)?;
        ensure!(file_identity(&file)?==self.db_id && self.read_head()?==self.head,"scheduler snapshot changed");
        let result=copy(&mut file)?;
        self.healthy()?;
        ensure!(file_identity(&file)?==self.db_id && self.read_head()?==self.head,"scheduler snapshot changed");
        Ok(result)
    }
    pub fn open(control_dir: &Path) -> Result<Self> {
        let mut store = Self::connect(control_dir, None, true)?;
        let mut actions: Vec<_> = store
            .state
            .tasks
            .values()
            .filter_map(|record| {
                record.task.active_run.as_ref().map(|run| Action::Recover {
                    id: record.task.id.clone(),
                    run: run.clone(),
                })
            })
            .collect();
        // The previous owner can no longer hold the lock. An attempt may have
        // performed an irreversible effect before its receipt was committed;
        // require explicit retry and a fresh review, never automatically claim.
        if let Some(main)=store.state.coordinator.main.as_ref().filter(|m|m.phase.is_open()) {
            actions.push(Action::Coordinator {operation: coordinator::CoordinatorEvent::Recover {expected:main.revision} });
        }
        // Exclusive owner recovery records any unresolved summary intent as
        // uncertain. It never resends the original model request. Read-only
        // inspection and archive copy do not run this recovery.
        actions.extend(store.state.recover_summary_dispatches());
        store.append(actions)?;
        Ok(store)
    }
    fn connect(control_dir: &Path, initial: Option<Action>, allow_recovery: bool) -> Result<Self> {
        let root = safe_dir(control_dir)?;
        let db = root.join(DB);
        let lock_path = root.join(LOCK);
        safe_file(&lock_path, false)?;
        let mut opts = OpenOptions::new();
        opts.read(true)
            .write(true)
            .create(allow_recovery)
            .truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let lease = opts.open(&lock_path)?;
        safe_file(&lock_path, true)?;
        lease
            .try_lock()
            .map_err(|e| anyhow!("Research scheduler already owned or lock unavailable: {e:?}"))?;
        let lease = Lease(lease);
        let lock_id = file_identity(&lease.0)?;
        ensure!(
            path_identity(&lock_path)? == lock_id,
            "Scheduler lease path changed"
        );
        // WAL databases are not used by this component. Never adopt/mutate an
        // unexpected sidecar. A SQLite rollback journal may legitimately exist
        // after a crash and SQLite must recover it while holding the lease.
        for suffix in ["-wal", "-shm"] {
            let path = root.join(format!("{DB}{suffix}"));
            ensure!(
                matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "Unexpected scheduler WAL state"
            );
        }
        let journal = root.join(format!("{DB}-journal"));
        safe_file(&journal, false)?;
        if !allow_recovery {
            ensure!(
                matches!(fs::symlink_metadata(&journal),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "Scheduler requires explicit owner recovery; reviewed TODO edit denied"
            );
        }
        if let Some(initial) = initial {
            ensure!(
                matches!(fs::symlink_metadata(&db), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "Research scheduler already exists"
            );
            ensure!(
                matches!(fs::symlink_metadata(root.join(format!("{DB}-journal"))), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                "Unexpected scheduler journal"
            );
            // Stage the complete, already committed database under a unique
            // temporary name. The final pathname is never an empty schema or
            // incomplete Create. A crash can leave an unpublished temp file,
            // which is never silently adopted or used as the real journal.
            let staged = tempfile::Builder::new()
                .prefix(".study-init-")
                .suffix(".sqlite3")
                .tempfile_in(&root)?
                .into_temp_path();
            let mut connection = open_connection(&staged)?;
            let now = millis()?;
            let body = serde_json::to_string(&initial)?;
            ensure!(
                body.len() <= MAX_EVENT,
                "Research creation event exceeds limit"
            );
            let digest = hash(1, now, ZERO_HASH, &body);
            let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch("CREATE TABLE scheduler_head(id INTEGER PRIMARY KEY CHECK(id=1), seq INTEGER NOT NULL, digest TEXT NOT NULL, bytes INTEGER NOT NULL);
                CREATE TABLE scheduler_events(seq INTEGER PRIMARY KEY, time INTEGER NOT NULL, body TEXT NOT NULL, previous TEXT NOT NULL, digest TEXT NOT NULL);
                CREATE TRIGGER scheduler_no_update BEFORE UPDATE ON scheduler_events BEGIN SELECT RAISE(ABORT,'immutable scheduler journal'); END;
                CREATE TRIGGER scheduler_no_delete BEFORE DELETE ON scheduler_events BEGIN SELECT RAISE(ABORT,'immutable scheduler journal'); END;
                PRAGMA user_version=1;")?;
            tx.execute(
                "INSERT INTO scheduler_events VALUES(1,?1,?2,?3,?4)",
                params![now, body, ZERO_HASH, digest],
            )?;
            tx.execute(
                "INSERT INTO scheduler_head VALUES(1,1,?1,?2)",
                params![digest, body.len() as u64],
            )?;
            tx.commit()?;
            connection.close().map_err(|(_, e)| e)?;
            OpenOptions::new().write(true).open(&staged)?.sync_all()?;
            ensure!(
                path_identity(&lock_path)? == lock_id,
                "Scheduler lease path changed before creation"
            );
            staged.persist_noclobber(&db).map_err(|e| e.error)?;
            sync_dir(&root)?;
        }
        let db_id = path_identity(&db)?;
        let connection = open_connection(&db)?;
        ensure!(
            path_identity(&db)? == db_id,
            "Scheduler DB path changed while opening"
        );
        let mut store = Self {
            root,
            connection,
            _lease: lease,
            lock_id,
            db_id,
            state: Projection::default(),
            head: Head::default(),
            faulted: false,
            active_graph_scope_revision:None,
        };
        store.load()?;
        Ok(store)
    }
    fn load(&mut self) -> Result<()> {
        let (state, head) = load_projection(&self.connection)?;
        self.state = state;
        self.head = head;
        Ok(())
    }
    fn read_head(&self) -> Result<Head> {
        read_head(&self.connection)
    }
    fn healthy(&self) -> Result<()> {
        ensure!(
            !self.faulted,
            "Scheduler write outcome uncertain; close and reopen to validate journal"
        );
        ensure!(
            safe_dir(&self.root)? == self.root,
            "Scheduler control directory changed"
        );
        ensure!(
            path_identity(&self.root.join(DB))? == self.db_id
                && path_identity(&self.root.join(LOCK))? == self.lock_id
                && file_identity(&self._lease.0)? == self.lock_id,
            "Scheduler control file identity changed"
        );
        let head = self.read_head()?;
        ensure!(
            head.seq == self.head.seq
                && head.digest == self.head.digest
                && head.bytes == self.head.bytes,
            "Research journal changed outside its exclusive owner"
        );
        Ok(())
    }
    fn append(&mut self, actions: Vec<Action>) -> Result<()> {
        self.append_guarded(actions, &|| true)
    }
    fn append_guarded(&mut self, actions: Vec<Action>, guard: &dyn Fn() -> bool) -> Result<()> {
        self.healthy()?;
        ensure!(guard(), "Reviewed scheduler edit revoked");
        if actions.is_empty() {
            return Ok(());
        }
        let mut next = self.state.clone();
        let mut head = self.head.clone();
        let mut rows = Vec::with_capacity(actions.len());
        for action in actions {
            let previous = head.digest.clone();
            let seq = head.seq + 1;
            next.apply(seq, &action,true)?;
            let body = serde_json::to_string(&action)?;
            ensure!(
                body.len() <= MAX_EVENT && head.bytes + body.len() as u64 <= MAX_JOURNAL,
                "Research journal full; no history was removed"
            );
            let time = millis()?;
            next.observe_time(&action,time);
            let digest = hash(seq, time, &previous, &body);
            head = Head {
                seq,
                digest: digest.clone(),
                bytes: head.bytes + body.len() as u64,
            };
            rows.push((seq, time, body, previous, digest));
        }
        // Reserve enough journal capacity for terminal/recovery records for
        // every live attempt. A rejected claim never consumes a scheduler slot.
        let active = next
            .tasks
            .values()
            .filter(|r| r.task.status.is_active())
            .count() as u64 + u64::from(next.coordinator.main.as_ref().is_some_and(|m|m.phase.is_open()));
        let open_claims=next.open_claim_count();
        let open_summaries=next.open_summary_dispatches();
        ensure!(
            head.seq + active + open_claims + open_summaries <= MAX_STUDY_EVENTS
                && head.bytes + active * MAX_EVENT as u64 + open_claims * claim_settlement::CLAIM_RETIRE_EVENT_BYTES
                    + open_summaries * summary_dispatch::SUMMARY_SETTLE_EVENT_BYTES <= MAX_JOURNAL,
            "Research journal capacity reserved for attempt completion"
        );
        let mut denied = false;
        let result = (|| -> Result<()> {
            let tx = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (seq, time, body, previous, digest) in rows {
                tx.execute(
                    "INSERT INTO scheduler_events VALUES(?1,?2,?3,?4,?5)",
                    params![seq, time, body, previous, digest],
                )?;
            }
            let updated = tx.execute("UPDATE scheduler_head SET seq=?1,digest=?2,bytes=?3 WHERE id=1 AND seq=?4 AND digest=?5 AND bytes=?6", params![head.seq,head.digest,head.bytes,self.head.seq,self.head.digest,self.head.bytes])?;
            ensure!(updated == 1, "Research journal head changed");
            if !guard() {
                tx.rollback()?;
                denied = true;
                anyhow::bail!("Reviewed scheduler edit revoked before durable commit");
            }
            tx.commit()?;
            sync_dir(&self.root)?;
            Ok(())
        })();
        // After an uncertain I/O/commit outcome the current projection must
        // never be used to dispatch work. Preserve bytes and re-open to recover.
        if result.is_err() && !denied {
            self.faulted = true;
        }
        result?;
        self.state = next;
        self.head = head;
        Ok(())
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn snapshot(&self) -> Result<StudySnapshot> {
        self.healthy()?;
        Ok(self.state.snapshot())
    }
    /// In-memory hint ONLY to skip redundant host observation work. This
    /// is not a journal/path health witness. A consumer publishing new
    /// observations must take the normal verified `snapshot()` first.
    pub(crate) fn observation_revision_hint(&self)->Option<u64>{
        (!self.faulted).then_some(self.state.revision)
    }
    /// Internal group admission check against the same verified scheduler
    /// projection used for candidate selection. Caller supplies the original
    /// delegation journal sequence plus the exact currently observed task
    /// revision; the latter remains the actual scheduler claim fence.
    pub(crate) fn delegation_revision_matches(&self,id:&str,revision:u64,delegation_sequence:u64)->bool{
        !self.faulted&&self.state.tasks.get(id).is_some_and(|r|r.task.revision==revision
            &&r.last_non_graph_pin_revision==delegation_sequence)
    }
    pub fn dashboard(&self) -> Result<StudyDashboard> {
        self.healthy()?;
        Ok(self.state.dashboard())
    }
    /// Copy the exact attempt-local append-only control observations. The
    /// scheduler is the sole writer; callbacks never modify the journal.
    pub fn record_lifecycle(&mut self,id:&str,run:&str,snapshot:&crate::lifecycle_tools::LifecycleSnapshot)->Result<()>{
        self.healthy()?;
        ensure!(snapshot.binding.task.as_deref()==Some(id)&&snapshot.binding.attempt==run&&snapshot.binding.conversation==run,
            "Lifecycle report belongs to another attempt");
        let active=self.state.attempt(id,run)?;
        if snapshot.events.iter().any(|e|matches!(e,crate::lifecycle_tools::LifecycleEvent::Descriptor{..})){
            ensure!(active.descriptor_reviewed&&active.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).is_some_and(|r|snapshot.binding.project.as_deref()==Some(r.project_id.as_str())),
                "Descriptor source project or role changed");
        }
        let next=active.lifecycle_next as usize;
        ensure!(next<=snapshot.events.len()&&snapshot.events.len()<=128,"Lifecycle history changed");
        let actions=snapshot.events.iter().enumerate().skip(next).map(|(index,event)|Action::Lifecycle{id:id.into(),run:run.into(),index:index as u32,event:event.clone()}).collect::<Vec<_>>();
        self.append(actions)
    }
    /// A lifecycle report is an untrusted proposal. Exact current checklist
    /// and dependency IDs must match the journal; no model statement marks
    /// items complete or authorizes the scheduler to dispatch successors.
    pub fn validate_completion_claim(&self,task:&str,run:&str,checklist:&[(String,bool)],dependencies:&[(String,bool)])->Result<()>{
        self.healthy()?;
        let record=self.state.attempt(task,run)?;
        ensure!(record.task.status==TaskStatus::Running,"Task is not running");
        let expected=self.state.todos.values().filter(|item|item.task_id==task&&item.status!=TodoStatus::Invalidated)
            .map(|item|(item.id.as_str(),item.status==TodoStatus::Done)).collect::<BTreeMap<_,_>>();
        let reported=checklist.iter().map(|(id,done)|(id.as_str(),*done)).collect::<BTreeMap<_,_>>();
        ensure!(reported.len()==checklist.len()&&reported==expected&&expected.values().all(|done|*done),
            "Completion checklist differs or remains incomplete");
        let expected_deps=record.task.dependencies.iter().map(|id|(id.as_str(),true)).collect::<BTreeMap<_,_>>();
        let reported_deps=dependencies.iter().map(|(id,done)|(id.as_str(),*done)).collect::<BTreeMap<_,_>>();
        ensure!(reported_deps.len()==dependencies.len()&&reported_deps==expected_deps&&record.consumed==self.state.fences(task,true)?,
            "Completion dependency claim differs or is stale");
        Ok(())
    }
    pub fn unresolved_todos(&self,task:&str)->Result<bool>{
        self.healthy()?;self.state.task(task)?;Ok(self.state.unresolved_todos(task))
    }
    pub fn apply_owner_todo(&mut self,project:&StudyProject,expected_project:&ProjectSnapshot,expected_schedule:u64,task:&str,expected_task:u64,run:Option<String>,edit:StudyTodoEdit,guard:&dyn Fn()->bool)->Result<Option<String>>{
        ensure!(self.root==project.root().join("schedule"),"Checklist review belongs to a different schedule");
        project.try_with_reviewed_snapshot(expected_project,||match edit {
            StudyTodoEdit::Add{title}=>self.add_todo(expected_schedule,task,expected_task,run,&title,guard).map(Some),
            StudyTodoEdit::Status{id,expected,status,reason}=>self.set_todo_status(expected_schedule,task,expected_task,run,&id,expected,status,&reason,guard).map(|_|None),
            StudyTodoEdit::Rename{id,expected,title,reason}=>self.rename_todo(expected_schedule,task,expected_task,run,&id,expected,&title,&reason,guard).map(|_|None),
        })
    }
    pub fn add_todo(&mut self,expected_schedule:u64,task:&str,expected_task:u64,run:Option<String>,title:&str,guard:&dyn Fn()->bool)->Result<String>{
        ensure!(self.head.seq==expected_schedule,"Checklist review expired");
        let id=new_id();
        self.append_guarded(vec![Action::TodoAdd{id:id.clone(),task:task.into(),expected_task,run,title:title.into()}],guard)?;
        Ok(id)
    }
    pub fn set_todo_status(&mut self,expected_schedule:u64,task:&str,expected_task:u64,run:Option<String>,id:&str,expected:u64,status:TodoStatus,reason:&str,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(self.head.seq==expected_schedule,"Checklist review expired");
        self.append_guarded(vec![Action::TodoStatus{id:id.into(),task:task.into(),expected_task,run,expected,status,reason:reason.into()}],guard)
    }
    pub fn rename_todo(&mut self,expected_schedule:u64,task:&str,expected_task:u64,run:Option<String>,id:&str,expected:u64,title:&str,reason:&str,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(self.head.seq==expected_schedule,"Checklist review expired");
        self.append_guarded(vec![Action::TodoRename{id:id.into(),task:task.into(),expected_task,run,expected,title:title.into(),reason:reason.into()}],guard)
    }
    pub fn add_task(&mut self, spec: TaskSpec) -> Result<String> {
        let id = new_id();
        self.append(vec![Action::Add {
            id: id.clone(),
            spec,
        }])?;
        Ok(id)
    }
    /// Stamp a role preference and profile revision once, with the new task in
    /// the same SQLite transaction. No existing journal record is rewritten.
    pub fn add_task_for_role(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,registry:&litshop_plugins::agent_profiles::AgentRegistry,role:crate::study_project::StudyAgentRole,spec:TaskSpec)->Result<String>{
        ensure!(self.root==project.root().join("schedule"),"Wrong study schedule");
        let routes=project.role_routing()?;
        let assignment=routes.new_assignment(snapshot,registry,role)?;
        let id=new_id();let mut actions=vec![Action::Add{id:id.clone(),spec}];
        if let Some(agent)=assignment{actions.push(Action::Assign{id:id.clone(),expected:self.head.seq+1,agent})}
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(actions,&||project.role_routing().is_ok_and(|r|r.revision==routes.revision)))?;
        Ok(id)
    }
    pub fn assign_agent(&mut self, id: &str, expected_revision: u64, agent: TaskAgentChoice) -> Result<()> {
        self.append(vec![Action::Assign { id: id.into(), expected: expected_revision, agent }])
    }
    /// Save only an exact Pending task's instruction. Unlike graph editing,
    /// a sibling/coordinator running is not a reason to deny this local
    /// revision-fenced owner action; claiming remains entirely separate.
    pub fn save_owner_prompt(&mut self, project:&StudyProject, expected_project:&ProjectSnapshot,
        id:&str, expected_revision:u64, prompt:&str, guard:&dyn Fn()->bool)->Result<()> {
        ensure!(self.root==project.root().join("schedule"),"Owner prompt belongs to another project schedule");
        project.try_with_reviewed_snapshot(expected_project,||{
            self.append_guarded(vec![Action::OwnerPrompt{id:id.into(),expected:expected_revision,prompt:prompt.into()}],guard)
        })
    }
    /// Persist unpublished owner input for a specific live run. No native
    /// tool or ACP transport can read/drain this inbox or claim delivery.
    pub fn retain_owner_task_input(&mut self,project:&StudyProject,expected_project:&ProjectSnapshot,
        id:&str,expected_revision:u64,run:&str,text:&str,guard:&dyn Fn()->bool)->Result<String>{
        ensure!(self.root==project.root().join("schedule"),"Owner input belongs to another project schedule");
        let message_id=new_id();
        project.try_with_reviewed_snapshot(expected_project,||self.append_guarded(vec![Action::OwnerTaskInput{
            id:id.into(),expected:expected_revision,project_id:expected_project.id.clone(),project_generation:expected_project.generation,
            run:run.into(),message_id:message_id.clone(),text:text.into(),
        }],guard))?;
        Ok(message_id)
    }
    /// Owner presentation only, bounded latest rows in chronological order.
    /// Attempt and delivery provenance survives retry/reopen without replay.
    pub fn recent_owner_task_inputs(&self,id:&str,limit:usize)->Result<OwnerTaskInputPage>{
        self.healthy()?;self.state.task(id)?;
        ensure!((1..=32).contains(&limit),"Invalid owner inbox page limit");
        let mut rows=self.state.owner_task_inputs.values().filter(|m|m.task_id==id).collect::<Vec<_>>();
        rows.sort_by_key(|m|m.sequence);
        Ok(OwnerTaskInputPage{total:rows.len(),entries:rows.into_iter().rev().take(limit).rev().cloned().collect()})
    }
    pub fn edit_task(&mut self, id: &str, expected_revision: u64, spec: TaskSpec) -> Result<()> {
        self.append(vec![Action::Edit {
            id: id.into(),
            expected: expected_revision,
            spec,
        }])
    }
    pub fn invalidate(&mut self, id: &str, expected_revision: u64, reason: &str) -> Result<()> {
        self.append(vec![Action::Invalidate {
            id: id.into(),
            expected: expected_revision,
            reason: reason.into(),
        }])
    }
    pub fn retry(&mut self, id: &str, expected_revision: u64, reason: &str) -> Result<()> {
        self.append(vec![Action::Retry {
            id: id.into(),
            expected: expected_revision,resident_binding:None,
            reason: reason.into(),
        }])
    }
    pub fn cancel(&mut self, id: &str, expected_revision: u64, reason: &str) -> Result<()> {
        self.append(vec![Action::Cancel {
            id: id.into(),
            expected: expected_revision,
            reason: reason.into(),
        }])
    }
    /// Claim only exact caller-reviewed pending revisions. Batch claims commit
    /// atomically in creation order. No dependency becomes ready on claim.
    /// `max_active` counts claimed+running globally across the shared TODO.
    pub fn claim_ready(
        &mut self,
        max_active: usize,
        allowed: &BTreeMap<String, u64>,
    ) -> Result<Vec<StudyClaim>> {
        self.claim_ready_guarded(max_active,allowed,&||true)
    }
    /// Same exact normal scheduler claim; group native approval may supply
    /// a live owner/Coordinator scope guard checked inside durable commit.
    pub(crate) fn claim_ready_guarded(&mut self,max_active:usize,allowed:&BTreeMap<String,u64>,guard:&dyn Fn()->bool)->Result<Vec<StudyClaim>>{
        self.claim_ready_with_resident(max_active,allowed,None,guard)
    }
    pub(crate) fn claim_resident_ready_guarded(&mut self,max_active:usize,id:&str,revision:u64,binding:u64,guard:&dyn Fn()->bool)->Result<Vec<StudyClaim>>{
        ensure!(self.state.resident_task(id,true),"No dedicated resident task");
        self.state.validate_resident_transition(id,Some(binding),true)?;
        self.claim_ready_with_resident(max_active,&BTreeMap::from([(id.to_owned(),revision)]),Some((id,binding)),guard)
    }
    fn claim_ready_with_resident(&mut self,max_active:usize,allowed:&BTreeMap<String,u64>,resident:Option<(&str,u64)>,guard:&dyn Fn()->bool)->Result<Vec<StudyClaim>>{
        self.healthy()?;
        ensure!(
            max_active > 0
                && max_active <= MAX_STUDY_CONCURRENCY
                && allowed.len() <= MAX_STUDY_TASKS,
            "Invalid scheduler claim budget"
        );
        ensure!(
            allowed.keys().all(|id| valid_id(id)),
            "Invalid task approval ID"
        );
        let active = self
            .state
            .tasks
            .values()
            .filter(|r| r.task.status.is_active())
            .count();
        let slots = max_active.saturating_sub(active);
        let ready = self.state.usable(true);
        let mut selected: Vec<_> = self
            .state
            .tasks
            .values()
            .filter(|r| {
                r.task.status == TaskStatus::Pending
                    && (if self.state.resident_task(&r.task.id,true){resident.is_some_and(|(id,_)|id==r.task.id)}else{resident.is_none()})
                    && allowed.get(&r.task.id) == Some(&r.task.revision)
                    && r.task.dependencies.iter().all(|dep| ready.contains(dep))
            })
            .collect();
        selected.sort_unstable_by_key(|r| r.created);
        let actions: Vec<_> = selected
            .into_iter()
            .take(slots)
            .map(|r| {
                let id = r.task.id.clone();
                Ok(Action::Claim {
                    dependencies: self.state.fences(&id,true)?,
                    id,
                    expected: r.task.revision,
                    run: new_id(),resident_binding:resident.map(|(_,sequence)|sequence),
                })
            })
            .collect::<Result<_>>()?;
        let identifiers: Vec<_> = actions
            .iter()
            .filter_map(|a| match a {
                Action::Claim { id, run, .. } => Some((id.clone(), run.clone())),
                _ => None,
            })
            .collect();
        self.append_guarded(actions,guard)?;
        Ok(identifiers
            .into_iter()
            .map(|(id, run_id)| {
                let task = self.state.tasks[&id].task.clone();
                let dependency_outputs = task
                    .dependencies
                    .iter()
                    .map(|dep| {
                        (
                            dep.clone(),
                            self.state.tasks[dep]
                                .task
                                .last_output
                                .clone()
                                .expect("successful dependency output"),
                        )
                    })
                    .collect();
                StudyClaim {
                    task,
                    run_id,
                    dependency_outputs,
                }
            })
            .collect())
    }
    /// Persist before external dispatch. A second call with the same token is
    /// rejected; a caller that crashes after this commit cannot auto-replay.
    pub fn mark_running(&mut self, id: &str, run_id: &str) -> Result<()> {
        self.mark_running_with_agent(id,run_id,None)
    }
    pub fn mark_running_with_agent(&mut self,id:&str,run_id:&str,agent:Option<AttemptAgentReceipt>)->Result<()>{
        self.mark_running_with_agent_descriptor(id,run_id,agent,false)
    }
    pub(crate) fn mark_running_with_agent_descriptor(&mut self,id:&str,run_id:&str,agent:Option<AttemptAgentReceipt>,descriptor_reviewed:bool)->Result<()>{
        if let Some(agent)=&agent{agent.validate()?;}
        self.append(vec![Action::Running{id:id.into(),run:run_id.into(),agent,descriptor_reviewed}])
    }
    pub(crate) fn permanent_task_descriptor_title(&self,id:&str)->Result<Option<String>>{
        self.healthy()?;Ok(self.state.task(id)?.permanent_descriptor_title.clone())
    }
    /// Completion requires the exact live attempt token. Cancellation of
    /// running external work must be confirmed by the executor/owner first.
    pub fn finish(
        &mut self,
        id: &str,
        run_id: &str,
        status: TaskStatus,
        output: &str,
    ) -> Result<()> {
        self.append(vec![Action::Finish {
            id: id.into(),
            run: run_id.into(),
            status,
            output: output.into(),artifacts:None,
        }])
    }
    /// A candidate successful result must still have the reviewed authority
    /// at the actual journal publication fence. False means the transaction
    /// was not committed; the owner may record Interrupted instead. I/O or
    /// rollback failures remain errors, never pretend a result was rejected.
    pub fn finish_success_guarded(
        &mut self, id: &str, run_id: &str, output: &str, guard: &dyn Fn() -> bool,
    ) -> Result<bool> {
        self.finish_success_guarded_with_artifacts(id,run_id,output,None,guard)
    }
    /// Prepare metadata only from the actual already-captured dispatch
    /// journal. No write yet, so invalid/over-budget capture can be omitted
    /// without retrying an uncertain terminal transaction.
    pub(crate) fn prepare_completed_attempt_artifacts(&self,id:&str,run:&str,claim_revision:u64,
        receipts:Vec<litshop_plugins::acp::WorkspaceArtifactReceipt>,capture_complete:bool)->Result<CompletedAttemptArtifacts>{
        self.healthy()?;let r=self.state.attempt(id,run)?;
        let agent=r.timeline.last_agent.as_ref().context("Missing exact actor")?;
        let role=agent.role.as_ref().context("No registered project actor")?;
        let batch=CompletedAttemptArtifacts{claim_revision,project_id:role.project_id.clone(),project_generation:role.project_generation,
            actor_sha256:artifact_actor_digest(agent)?,capture_complete,receipts};
        let ids=checked_artifact_ids(&batch,r)?;
        ensure!(ids.is_disjoint(&self.state.completed_artifact_ids)
            &&self.state.completed_artifact_ids.len()+ids.len()<=MAX_DURABLE_ARTIFACT_RECEIPTS,"Repeated or over-budget committed artifact identity");
        Ok(batch)
    }
    pub(crate) fn finish_success_guarded_with_artifacts(
        &mut self,id:&str,run_id:&str,output:&str,artifacts:Option<CompletedAttemptArtifacts>,guard:&dyn Fn()->bool,
    )->Result<bool>{
        let denied = std::cell::Cell::new(false);
        let checked = || {
            let allowed = guard();
            if !allowed { denied.set(true); }
            allowed
        };
        match self.append_guarded(vec![Action::Finish {
            id:id.into(), run:run_id.into(), status:TaskStatus::Succeeded, output:output.into(),artifacts,
        }], &checked) {
            Ok(()) => Ok(true),
            Err(_) if denied.get() => { self.healthy()?; Ok(false) },
            Err(error) => Err(error),
        }
    }
    /// Snapshot only this task's committed progress; no other task transcript,
    /// prompts, full source documents, credentials or tool payloads.
    pub fn summary_input(&self,project:&StudyProject,expected:&ProjectSnapshot,task:&str)
        ->Result<Option<crate::task_summary::SummaryInput>>{
        use crate::task_summary::{SummaryInput,SummarySource,SummaryStats,SummaryTodo};
        self.healthy()?;
        ensure!(self.root==project.root().join("schedule"),"summary project changed");
        project.try_with_reviewed_snapshot(expected,||{
            let r=self.state.task(task)?;
            if r.descriptor_reviewed||!crate::task_summary::eligible(r.task.status)||r.timeline.last_run.is_none(){return Ok(None)}
            let mut todos=self.state.todos.values().filter(|t|t.task_id==task&&t.status!=TodoStatus::Invalidated).collect::<Vec<_>>();
            let done=todos.iter().filter(|t|t.status==TodoStatus::Done).count();
            let count=todos.len();todos.sort_by_key(|t|(t.status==TodoStatus::Done,t.updated_ms));
            let todo_projection=todos.into_iter().take(12).map(|t|SummaryTodo{title:summary_excerpt(&t.title,128),status:t.status}).collect();
            Ok(Some(SummaryInput{
                source:SummarySource{project_id:expected.id.clone(),project_generation:expected.generation,
                    task_id:task.into(),task_revision:r.task.revision,source_revision:r.summary_source_revision,
                    attempt_id:r.timeline.last_run.clone()},
                authored_title:summary_excerpt(&r.task.title,128),permanent_title:r.permanent_descriptor_title.clone(),status:r.task.status,recent_reports:r.summary_reports.clone(),todos:todo_projection,
                stats:SummaryStats{todos_total:count,todos_done:done,checkpoint_count:r.checkpoints,attempt_count:r.timeline.attempt_count,
                    started_ms:r.timeline.started_ms,ended_ms:r.timeline.ended_ms},
            }))
        })
    }
    pub fn task_summary(&self,task:&str)->Result<Option<crate::task_summary::TaskSummary>>{
        self.healthy()?;let r=self.state.task(task)?;
        Ok(r.summary.as_ref().filter(|s|s.source.attempt_id==r.timeline.last_run&&r.task.status!=TaskStatus::Invalidated).cloned())
    }
    /// Commit via existing hash-chained SQLite writer. Caller revalidates
    /// selected profile, consent and session authority at the transaction fence.
    pub fn commit_task_summary(&mut self,project:&StudyProject,expected:&ProjectSnapshot,candidate:crate::task_summary::SummaryCandidate,
        guard:&dyn Fn()->bool)->Result<()>{
        // Existing owner-reviewed candidate import seam (not the managed
        // provider dispatch path). A reserved source cannot bypass its receipt.
        self.commit_summary_candidate(project,expected,candidate,None,guard)
    }
    pub(crate) fn commit_dispatched_task_summary(&mut self,project:&StudyProject,expected:&ProjectSnapshot,candidate:crate::task_summary::SummaryCandidate,
        dispatch:&SummaryDispatchRecord,guard:&dyn Fn()->bool)->Result<()>{
        self.commit_summary_candidate(project,expected,candidate,Some(dispatch.id.clone()),guard)
    }
    fn commit_summary_candidate(&mut self,project:&StudyProject,expected:&ProjectSnapshot,candidate:crate::task_summary::SummaryCandidate,
        dispatch_id:Option<String>,guard:&dyn Fn()->bool)->Result<()>{
        let summary=candidate.into_summary();
        ensure!(self.root==project.root().join("schedule")&&summary.source.project_id==expected.id
            &&summary.source.project_generation==expected.generation,"summary project changed");
        project.try_with_reviewed_snapshot(expected,||self.append_guarded(vec![Action::SummaryCommit{id:summary.source.task_id.clone(),summary,permanent_title:true,dispatch_id}],guard))
    }

    pub fn history(&self, after: u64, limit: usize) -> Result<Vec<StudyEvent>> {
        self.healthy()?;
        read_history(&self.connection, &self.head, after, limit)
    }
}

fn load_projection(connection: &Connection) -> Result<(Projection, Head)> {
    load_projection_observing(connection, |_,_,_|Ok(()))
}
/// Same verified chain replay for an optional read-only application
/// projection. The observer sees only successfully applied journal events.
fn load_projection_observing(connection: &Connection, mut observe:impl FnMut(&Action,u64,u64)->Result<()>) -> Result<(Projection, Head)> {
    let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version == SCHEMA, "Unsupported scheduler schema");
    let check: String = connection.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    ensure!(
        check == "ok",
        "Research scheduler database integrity check failed"
    );
    // Reject arbitrary replacement schema or additional executable objects.
    let objects: Vec<(String, String)> = connection
        .prepare(
            "SELECT type,name FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    ensure!(
        objects
            == [
                ("table".into(), "scheduler_events".into()),
                ("table".into(), "scheduler_head".into()),
                ("trigger".into(), "scheduler_no_delete".into()),
                ("trigger".into(), "scheduler_no_update".into())
            ],
        "Unexpected scheduler schema"
    );
    let head = read_head(connection)?;
    ensure!(
        head.seq > 0 && head.seq <= MAX_STUDY_EVENTS && head.bytes <= MAX_JOURNAL,
        "Invalid scheduler journal head"
    );
    let (count, total, max): (u64, u64, u64) = connection.query_row("SELECT count(*),coalesce(sum(length(CAST(body AS BLOB))),0),coalesce(max(length(CAST(body AS BLOB))),0) FROM scheduler_events", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    ensure!(
        count == head.seq && total == head.bytes && max <= MAX_EVENT as u64,
        "Scheduler journal length mismatch"
    );
    let mut state = Projection::default();
    let mut verified = Head::default();
    let mut statement = connection
        .prepare("SELECT seq,time,body,previous,digest FROM scheduler_events ORDER BY seq")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let seq: u64 = row.get(0)?;
        let time: u64 = row.get(1)?;
        let body: String = row.get(2)?;
        let previous: String = row.get(3)?;
        let digest: String = row.get(4)?;
        ensure!(
            seq == verified.seq + 1
                && previous == verified.digest
                && body.len() <= MAX_EVENT
                && digest == hash(seq, time, &previous, &body),
            "Research journal checksum/sequence mismatch at event {seq}"
        );
        let action: Action =
            serde_json::from_str(&body).context("Invalid research journal action")?;
        state
            .apply(seq, &action,false)
            .with_context(|| format!("Invalid research journal transition at event {seq}"))?;
        state.observe_time(&action,time);
        observe(&action,seq,time)?;
        verified.seq = seq;
        verified.digest = digest;
        verified.bytes += body.len() as u64;
    }
    ensure!(
        verified.seq == head.seq && verified.digest == head.digest && verified.bytes == head.bytes,
        "Research journal head mismatch"
    );
    drop(rows);
    drop(statement);
    Ok((state, verified))
}

fn read_head(connection: &Connection) -> Result<Head> {
    let count: u64 =
        connection.query_row("SELECT count(*) FROM scheduler_head", [], |r| r.get(0))?;
    ensure!(count == 1, "Invalid scheduler journal head count");
    Ok(connection.query_row(
        "SELECT seq,digest,bytes FROM scheduler_head WHERE id=1",
        [],
        |r| {
            Ok(Head {
                seq: r.get(0)?,
                digest: r.get(1)?,
                bytes: r.get(2)?,
            })
        },
    )?)
}

fn read_history(
    connection: &Connection,
    head: &Head,
    after: u64,
    limit: usize,
) -> Result<Vec<StudyEvent>> {
    ensure!(
        limit > 0 && limit <= MAX_STUDY_HISTORY_PAGE,
        "Invalid scheduler history page size"
    );
    if after >= head.seq {
        return Ok(vec![]);
    }
    let mut previous = if after == 0 {
        ZERO_HASH.to_owned()
    } else {
        connection.query_row(
            "SELECT digest FROM scheduler_events WHERE seq=?1",
            [after],
            |r| r.get(0),
        )?
    };
    let mut current = after;
    let mut statement = connection.prepare("SELECT seq,time,body,previous,digest FROM scheduler_events WHERE seq>?1 ORDER BY seq LIMIT ?2")?;
    let mut rows = statement.query(params![after, limit as u64])?;
    let mut result = Vec::new();
    let mut page_bytes = 0usize;
    while let Some(row) = rows.next()? {
        let seq: u64 = row.get(0)?;
        let time: u64 = row.get(1)?;
        let body: String = row.get(2)?;
        let prev: String = row.get(3)?;
        let digest: String = row.get(4)?;
        ensure!(
            seq == current + 1
                && prev == previous
                && body.len() <= MAX_EVENT
                && digest == hash(seq, time, &prev, &body),
            "Research history is damaged"
        );
        page_bytes = page_bytes
            .checked_add(body.len())
            .context("Research history page overflow")?;
        ensure!(
            page_bytes <= 16 * 1024 * 1024,
            "Research history page too large; request a smaller page"
        );
        let action: Action = serde_json::from_str(&body)?;
        let (task_id, kind) = action.parts();
        let mut payload=serde_json::to_value(&action)?;
        if matches!(&action,Action::Finish{..}){if let Some(object)=payload.as_object_mut(){object.remove("artifacts");}}
        result.push(StudyEvent {
            seq,
            time,
            task_id: task_id.map(str::to_owned),
            kind: kind.into(),
            payload,
        });
        current = seq;
        previous = digest;
    }
    ensure!(
        result.len() as u64 == (head.seq - after).min(limit as u64)
            && (current != head.seq || previous == head.digest),
        "Research history is incomplete"
    );
    Ok(result)
}

// A read-only identity binding never owns or creates the scheduler lease.
// It can observe a consistent committed SQLite snapshot while a live board
// owns the exclusive writer, without triggering abandoned-attempt recovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StudyScheduleBinding {
    root: PathBuf,
    db_id: (u64, u64),
    lock_id: (u64, u64),
}
pub(crate) struct StudyScheduleView {
    binding: StudyScheduleBinding,
    state: Projection,
    head: Head,
    pub(crate) events: Vec<StudyEvent>,
}
#[derive(Clone, Debug)]
pub(crate) enum TodoEdit {
    Delegate {spec:TaskSpec,agent:TaskAgentChoice,parent_run:String},
    Add(TaskSpec),
    Update {
        id: String,
        expected: u64,
        spec: TaskSpec,
    },
    Invalidate {
        id: String,
        expected: u64,
        reason: String,
    },
    Checkpoint {
        id: String,
        expected: u64,
        spec: CheckpointSpec,
    },
}
pub(crate) struct StudyScheduleEdit {
    binding: StudyScheduleBinding,
    head: Head,
    action: Action,
    owner: Value,
    live_endpoint: Option<LiveEndpoint>,
}
/// Explicit owner-selected project and historic exact completion identity.
/// The dispatch generation is part of the original actor, and may predate
/// the current project generation. This returns only the immutable private
/// journal receipt, never permission to open a path or attachment.
pub fn read_completed_attempt_artifact_provenance(project:&StudyProject,expected:&ProjectSnapshot,
    dispatch_generation:u64,task:&str,run:&str,claim_revision:u64,finish_revision:u64,
    owner_approved:bool,current:&dyn Fn()->bool)->Result<Option<CompletedAttemptArtifactProvenance>>{
    ensure!(owner_approved&&current()&&dispatch_generation>0&&dispatch_generation<=expected.generation,
        "Explicit archived attempt selection required");
    let result=project.try_with_reviewed_snapshot(expected,||{
        StudyScheduleBinding::open(&project.root().join("schedule"))?.completed_artifact_provenance(
            &expected.id,dispatch_generation,task,run,claim_revision,finish_revision,current)
    })?;
    ensure!(current(),"Archived attempt read canceled");Ok(result)
}
/// Resolve an archive's exact successful finish row. Older sealed files
/// never contained their actual claim sequence or dispatch generation, so
/// derive them from the unique replay-verified run instead of guessing or
/// turning renderer input into authority. Missing historical metadata is
/// reported as None; do not infer a task file from group evidence.
pub(crate) fn resolve_archived_attempt_artifact_provenance(project:&StudyProject,expected:&ProjectSnapshot,
    archived_generation:u64,task:&str,run:&str,finish_revision:u64,
    owner_approved:bool,current:&dyn Fn()->bool)->Result<Option<CompletedAttemptArtifactProvenance>>{
    ensure!(owner_approved&&current()&&archived_generation>0&&archived_generation<=expected.generation,
        "Explicit archived attempt selection required");
    let result=project.try_with_reviewed_snapshot(expected,||{
        StudyScheduleBinding::open(&project.root().join("schedule"))?.completed_artifact_provenance_lookup(
            &expected.id,archived_generation,None,task,run,None,finish_revision,current)
    })?;
    ensure!(current(),"Archived attempt read canceled");Ok(result)
}
impl StudyScheduleBinding{
    fn completed_artifact_provenance(&self,project_id:&str,generation:u64,task:&str,run:&str,claim_revision:u64,
        finish_revision:u64,current:&dyn Fn()->bool)->Result<Option<CompletedAttemptArtifactProvenance>>{
        self.completed_artifact_provenance_lookup(project_id,generation,Some(generation),task,run,Some(claim_revision),finish_revision,current)
    }
    fn completed_artifact_provenance_lookup(&self,project_id:&str,max_generation:u64,dispatch_generation:Option<u64>,
        task:&str,run:&str,expected_claim:Option<u64>,finish_revision:u64,current:&dyn Fn()->bool)
        ->Result<Option<CompletedAttemptArtifactProvenance>>{
        ensure!(current()&&valid_id(project_id)&&valid_id(task)&&valid_id(run)&&max_generation>0&&finish_revision>1
            &&expected_claim.is_none_or(|claim|claim>0&&claim<finish_revision),"Invalid completed artifact scope");
        let mut connection=self.read_only_connection()?;
        let tx=connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let mut found=None;let mut matched=false;let mut actual_claim=None;
        let (_,head)=load_projection_observing(&tx,|action,seq,time|{
            ensure!(current(),"Archived attempt read canceled");
            if let Action::Claim{id,run:actual,..}=action{
                if actual==run{
                    ensure!(id==task&&seq<finish_revision&&actual_claim.is_none()&&expected_claim.is_none_or(|claim|claim==seq),
                        "Completed claim identity differs");
                    actual_claim=Some(seq);
                }
            }
            if seq!=finish_revision{return Ok(())}
            let Action::Finish{id,run:actual,status:TaskStatus::Succeeded,output,artifacts,..}=action else{
                anyhow::bail!("Selected revision is not a successful completion")
            };
            ensure!(id==task&&actual==run&&time>0&&actual_claim.is_some(),"Completed attempt identity differs");
            matched=true;
            if let Some(batch)=artifacts{
                ensure!(batch.project_id==project_id&&batch.project_generation<=max_generation
                    &&dispatch_generation.is_none_or(|g|g==batch.project_generation)&&actual_claim==Some(batch.claim_revision),
                    "Completed artifact scope differs");
                found=Some(CompletedAttemptArtifactProvenance{project_id:project_id.into(),project_generation:batch.project_generation,task_id:task.into(),
                    attempt_id:run.into(),claim_revision:batch.claim_revision,finish_revision,committed_ms:time,actor_sha256:batch.actor_sha256.clone(),
                    result_sha256:format!("{:x}",Sha256::digest(output.as_bytes())),capture_complete:batch.capture_complete,receipts:batch.receipts.clone()});
            }
            Ok(())
        })?;
        ensure!(actual_claim.is_some()&&matched&&head.seq>=finish_revision&&current(),"Completed attempt revision unavailable");
        tx.commit()?;self.current()?;ensure!(current(),"Archived attempt read canceled");Ok(found)
    }
}
impl StudyScheduleBinding {
    pub(crate) fn open(control: &Path) -> Result<Self> {
        let root = safe_dir(control)?;
        let binding = Self {
            db_id: path_identity(&root.join(DB))?,
            lock_id: path_identity(&root.join(LOCK))?,
            root,
        };
        binding.current()?;
        Ok(binding)
    }
    pub(crate) fn current(&self) -> Result<()> {
        ensure!(
            safe_dir(&self.root)? == self.root
                && path_identity(&self.root.join(DB))? == self.db_id
                && path_identity(&self.root.join(LOCK))? == self.lock_id,
            "Reviewed scheduler identity changed"
        );
        for suffix in ["-wal", "-shm"] {
            ensure!(
                matches!(fs::symlink_metadata(self.root.join(format!("{DB}{suffix}"))),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "Unexpected scheduler WAL state"
            );
        }
        safe_file(&self.root.join(format!("{DB}-journal")), false)?;
        Ok(())
    }
    pub(crate) fn read(&self, history: Option<(u64, usize)>) -> Result<StudyScheduleView> {
        self.read_filtered(history, None, None)
    }
    pub(crate) fn read_checkpoints(
        &self,
        task_id: &str,
        after: u64,
        limit: usize,
    ) -> Result<StudyScheduleView> {
        ensure!(
            valid_id(task_id) && (1..=32).contains(&limit),
            "invalid checkpoint cursor"
        );
        self.read_filtered(None, Some((task_id, after, limit)), None)
    }
    fn read_filtered(
        &self,
        history: Option<(u64, usize)>,
        checkpoints: Option<(&str, u64, usize)>,
        todo: Option<(&StudyTodo,u64,usize)>,
    ) -> Result<StudyScheduleView> {
        let mut connection = self.read_only_connection()?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let (state, head) = load_projection(&tx)?;
        let events = if let Some((item,after,limit))=todo{
            ensure!(state.todos.get(&item.id)==Some(item),"Checklist item changed; reopen history");
            let matches=|action:&Action|matches!(action,
                Action::TodoAdd{id,task,..}|Action::TodoStatus{id,task,..}|Action::TodoRename{id,task,..}
                if id==&item.id&&task==&item.task_id);
            if after>0{
                let body:String=tx.query_row("SELECT body FROM scheduler_events WHERE seq=?1",[after],|r|r.get(0))?;
                ensure!(matches(&serde_json::from_str(&body)?),"Checklist history cursor belongs to another event");
            }
            // load_projection already verified the entire chain in this same
            // read snapshot. SQL narrows to this immutable item and task.
            let mut statement=tx.prepare("SELECT seq,time,body FROM scheduler_events WHERE seq>?1 AND seq<=?2 AND json_extract(body,'$.task')=?3 AND json_extract(body,'$.id')=?4 AND json_extract(body,'$.kind') IN ('todo_add','todo_status','todo_rename') ORDER BY seq LIMIT ?5")?;
            let mut rows=statement.query(params![after,item.revision,&item.task_id,&item.id,(limit+1) as u64])?;
            let mut out=vec![];
            while let Some(row)=rows.next()?{
                let seq:u64=row.get(0)?;let time:u64=row.get(1)?;let body:String=row.get(2)?;
                let action:Action=serde_json::from_str(&body)?;
                ensure!(matches(&action),"Checklist history selection differs");
                let (_,kind)=action.parts();
                out.push(StudyEvent{seq,time,task_id:Some(item.task_id.clone()),kind:kind.into(),payload:serde_json::to_value(&action)?});
            }
            ensure!(after==item.revision||!out.is_empty(),"Checklist history is incomplete");
            if out.len()<=limit&&after<item.revision{
                ensure!(out.last().is_some_and(|e|e.seq==item.revision),"Checklist history terminal revision is missing");
            }
            out
        } else if let Some((id, after, limit)) = checkpoints {
            // Full chain already replayed in the same SQLite snapshot. A
            // targeted bounded page skips unrelated historical task events.
            let mut statement=tx.prepare("SELECT seq,time,body FROM scheduler_events WHERE seq>?1 AND json_extract(body,'$.kind')='checkpoint' AND json_extract(body,'$.id')=?2 ORDER BY seq LIMIT ?3")?;
            let mut rows = statement.query(params![after, id, (limit + 1) as u64])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let seq: u64 = row.get(0)?;
                let time: u64 = row.get(1)?;
                let body: String = row.get(2)?;
                let action: Action = serde_json::from_str(&body)?;
                ensure!(
                    matches!(&action,Action::Checkpoint{id:task,..} if task==id),
                    "checkpoint history selection differs"
                );
                out.push(StudyEvent {
                    seq,
                    time,
                    task_id: Some(id.into()),
                    kind: "checkpoint".into(),
                    payload: serde_json::to_value(action)?,
                });
            }
            out
        } else if let Some((after, limit)) = history {
            read_history(&tx, &head, after, limit)?
        } else {
            vec![]
        };
        tx.commit()?;
        self.current()?;
        Ok(StudyScheduleView {
            binding: self.clone(),
            state,
            head,
            events,
        })
    }
    /// Hold the scheduler writer's existing lifetime lease, and verify its
    /// journal without recovery or auto-dispatch. Drop the SQLite read handle
    /// before an offline relocation begins.
    pub(crate) fn relocation_fence(&self) -> Result<File> {
        self.current()?;
        let path=self.root.join(LOCK);
        let file=OpenOptions::new().read(true).write(true).open(&path)?;
        ensure!(file_identity(&file)?==self.lock_id,"scheduler lease changed");
        file.try_lock().map_err(|_|anyhow!("research scheduler is still in use"))?;
        self.current()?;
        ensure!(matches!(fs::symlink_metadata(self.root.join(format!("{DB}-journal"))),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "scheduler requires explicit recovery before relocation");
        let view=self.read(None)?;
        ensure!(!view.state.tasks.values().any(|r|r.task.status.is_active())
            && !view.state.coordinator.main.as_ref().is_some_and(|m|m.phase.is_open()),
            "research has active or interrupted attempts requiring recovery");
        Ok(file)
    }
    pub(crate) fn open_idle_for_review(&self) -> Result<StudyStore> {
        self.current()?;
        let store = StudyStore::connect(&self.root, None, false)?;
        ensure!(
            store.db_id == self.db_id && store.lock_id == self.lock_id,
            "Reviewed scheduler identity changed"
        );
        ensure!(!store.state.tasks.values().any(|record|record.task.status.is_active()),"Unfinished scheduler attempts require explicit owner recovery; no TODO edit dispatched");
        Ok(store)
    }
}
impl StudyScheduleView {
    pub(crate) fn usable_results(&self) -> BTreeSet<String> { self.state.usable(true) }
    pub(crate) fn snapshot(&self) -> StudySnapshot {
        self.state.snapshot()
    }
    pub(crate) fn checkpoint_summary(&self, id: &str) -> Result<(u64, Option<u64>)> {
        let record = self.state.task(id)?;
        Ok((record.checkpoints, record.last_checkpoint))
    }
    pub(crate) fn stamp(&self) -> (u64, String) {
        (self.head.seq, self.head.digest.clone())
    }
    pub(crate) fn prepare_edit(
        &self,
        expected_schedule: u64,
        edit: TodoEdit,
    ) -> Result<StudyScheduleEdit> {
        ensure!(
            self.head.seq == expected_schedule,
            "Scheduler revision changed; refresh TODO"
        );
        let action = match edit {
            TodoEdit::Delegate{spec,agent,parent_run}=>Action::Delegate{id:new_id(),spec,agent,parent_run},
            TodoEdit::Add(spec) => Action::Add { id: new_id(), spec },
            TodoEdit::Update { id, expected, spec } => Action::Edit { id, expected, spec },
            TodoEdit::Invalidate {
                id,
                expected,
                reason,
            } => Action::Invalidate {
                id,
                expected,
                reason,
            },
            TodoEdit::Checkpoint { id, expected, spec } => {
                let observed_status = self.state.current(&id, expected)?.task.status;
                Action::Checkpoint {
                    id,
                    expected,
                    observed_status,
                    spec,
                }
            }
        };
        let (id, kind) = action.parts();
        let target = id.context("TODO edit task identity")?;
        let previous = self.state.snapshot();
        let before = previous.tasks.iter().find(|t| t.id == target);
        let mut next = self.state.clone();
        next.apply(self.head.seq + 1, &action,true)?;
        let proposed = next.snapshot();
        let after = proposed
            .tasks
            .iter()
            .find(|t| t.id == target)
            .context("reviewed TODO target missing")?;
        let previous_by_id = previous
            .tasks
            .iter()
            .map(|t| (t.id.as_str(), t))
            .collect::<BTreeMap<_, _>>();
        // Even a previously blocked dependent may become permanently
        // unusable after invalidating its prerequisite. Show every transitive
        // dependency affected by the changed plan, not just status changes.
        let mut reverse = BTreeMap::<&str, Vec<&str>>::new();
        for task in &proposed.tasks {
            for dep in &task.dependencies {
                reverse
                    .entry(dep.as_str())
                    .or_default()
                    .push(task.id.as_str());
            }
        }
        let mut descendants = BTreeSet::new();
        let mut pending = if kind == "checkpoint" {
            vec![]
        } else {
            vec![target]
        };
        while let Some(id) = pending.pop() {
            if let Some(children) = reverse.get(id) {
                for child in children {
                    if descendants.insert(*child) {
                        pending.push(*child);
                    }
                }
            }
        }
        let affected=proposed.tasks.iter().filter(|t|t.id!=target).filter_map(|task|{
            let old=previous_by_id.get(task.id.as_str())?;
            let depends=descendants.contains(task.id.as_str());
            (depends||old.blocked_by!=task.blocked_by||old.status!=task.status||old.result_usable!=task.result_usable).then(||serde_json::json!({"id":task.id,"title":task.title,
                  "depends_on_changed_task":depends,"before_blocked_by":old.blocked_by,"after_blocked_by":task.blocked_by,"before_status":old.status,"after_status":task.status,"before_result_usable":old.result_usable,"after_result_usable":task.result_usable}))
        }).collect::<Vec<_>>();
        let live_endpoint = if matches!(kind,"checkpoint"|"delegate") {
            let route = live_writers().lock().map_err(|_| anyhow!("Scheduler writer registry unavailable"))?
                .get(&self.binding.root).cloned();
            ensure!(route.as_ref().is_none_or(|e|e.binding == self.binding),"Live scheduler identity changed");
            route
        } else { None };
        ensure!(kind!="delegate"||live_endpoint.is_some(),"Delegation requires a live study owner");
        let owner = serde_json::json!({"operation":kind,"expected_schedule_revision":self.head.seq,
            "before":before,"after":after,"affected_tasks":affected,"event":serde_json::to_value(&action)?,
            "append_only":true,"does_not_execute_or_retry":true,"writer":if live_endpoint.is_some(){"live_board"}else{"idle"}});
        Ok(StudyScheduleEdit {
            binding: self.binding.clone(),
            head: self.head.clone(),
            action,
            owner,
            live_endpoint,
        })
    }
}
pub(crate) struct StudyScheduleCommit {
    pub(crate) task: StudyTask,
    pub(crate) schedule_revision: u64,
    pub(crate) event_seq: u64,
    pub(crate) kind: &'static str,
    pub(crate) checkpoint_count: u64,
}
impl StudyScheduleEdit {
    pub(crate) fn owner_scope(&self) -> &Value {
        &self.owner
    }
    pub(crate) fn supports_live_writer(&self) -> bool {
        matches!(self.action, Action::Checkpoint { .. }|Action::Delegate {..})
    }
    pub(crate) fn apply_reviewed(mut self, project: &StudyProject, snapshot: &ProjectSnapshot, guard: &dyn Fn() -> bool) -> Result<StudyScheduleCommit> {
        // The route is pinned before the owner reviews the edit; closing
        // that board never silently converts the approval to an idle edit.
        if let Some(endpoint) = self.live_endpoint.take() {
            ensure!(self.supports_live_writer() && endpoint.binding == self.binding, "Live scheduler identity changed");
            return endpoint.submit(self, project.clone(), snapshot.clone(), guard);
        }
        project.with_reviewed_snapshot(snapshot, || self.apply_idle(guard))
    }
    pub(crate) fn apply_idle(self, guard: &dyn Fn() -> bool) -> Result<StudyScheduleCommit> {
        ensure!(guard(), "Reviewed TODO edit revoked");
        let mut store = self.binding.open_idle_for_review()?;
        self.apply(&mut store, guard)
    }
    fn apply(
        self,
        store: &mut StudyStore,
        guard: &dyn Fn() -> bool,
    ) -> Result<StudyScheduleCommit> {
        ensure!(guard(), "Reviewed TODO edit revoked");
        self.binding.current()?;
        store.healthy()?;
        ensure!(
            store.root == self.binding.root
                && store.db_id == self.binding.db_id
                && store.lock_id == self.binding.lock_id
                && store.head.seq == self.head.seq
                && store.head.digest == self.head.digest
                && store.head.bytes == self.head.bytes,
            "Reviewed scheduler head changed; no edit applied"
        );
        let (id, kind) = self.action.parts();
        let id = id.context("Reviewed TODO task missing")?.to_owned();
        store.append_guarded(vec![self.action], guard)?;
        let task = store
            .state
            .snapshot()
            .tasks
            .into_iter()
            .find(|t| t.id == id)
            .context("Committed TODO task missing")?;
        let checkpoint_count = store.state.task(&id)?.checkpoints;
        Ok(StudyScheduleCommit {
            task,
            schedule_revision: store.head.seq,
            event_seq: store.head.seq,
            kind,
            checkpoint_count,
        })
    }
}

// In-process routing only. The board retains the actual OS lock, database
// connection and mutable projection. The queue conveys a consumed exact
// reviewed edit, never a second writer, file path, or executable closure.
#[derive(Clone)]
struct LiveEndpoint {
    binding: StudyScheduleBinding,
    token: String,
    tx: mpsc::SyncSender<LiveRequest>,
}
struct LiveRequest {
    edit: StudyScheduleEdit,
    project: StudyProject,
    snapshot: ProjectSnapshot,
    replies: mpsc::SyncSender<LiveReply>,
}
enum LiveReply {
    Fence(mpsc::SyncSender<bool>),
    Done(Result<StudyScheduleCommit>),
}
fn live_writers() -> &'static Mutex<BTreeMap<PathBuf, LiveEndpoint>> {
    static WRITERS: OnceLock<Mutex<BTreeMap<PathBuf, LiveEndpoint>>> = OnceLock::new();
    WRITERS.get_or_init(|| Mutex::new(BTreeMap::new()))
}
impl LiveEndpoint {
    fn submit(&self, edit: StudyScheduleEdit, project: StudyProject, snapshot: ProjectSnapshot, guard: &dyn Fn() -> bool) -> Result<StudyScheduleCommit> {
        ensure!(guard(), "Reviewed checkpoint revoked");
        let (replies, receive) = mpsc::sync_channel(1);
        self.tx.try_send(LiveRequest { edit, project, snapshot, replies }).map_err(|_| anyhow!("Live scheduler unavailable or checkpoint queue full; refresh before retry"))?;
        // The caller retains its exact source/turn guard. The board owns
        // the short project lock and asks this worker at each commit fence.
        // Dropping the receiver denies all further fences. No fallback/replay.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match receive.recv_timeout(Duration::from_millis(100)) {
                Ok(LiveReply::Fence(answer)) => {
                    let _ = answer.try_send(Instant::now() < deadline && guard());
                }
                Ok(LiveReply::Done(result)) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline && guard() => continue,
                Err(_) => anyhow::bail!("Live checkpoint cancelled or scheduler closed; inspect journal before retry"),
            }
        }
    }
}
/// Scoped registration owned by the board with the existing StudyStore.
/// This is a routing handle, not an independent authority to edit the store.
pub struct LiveCheckpointWriter {
    binding: StudyScheduleBinding,
    token: String,
    rx: mpsc::Receiver<LiveRequest>,
}
impl LiveCheckpointWriter {
    pub fn register(store: &StudyStore) -> Result<Self> {
        store.healthy()?;
        let binding = StudyScheduleBinding::open(store.root())?;
        ensure!(binding.db_id == store.db_id && binding.lock_id == store.lock_id, "Scheduler identity changed");
        let token = new_id();
        let (tx, rx) = mpsc::sync_channel(8);
        let mut registry = live_writers().lock().map_err(|_| anyhow!("Scheduler writer registry unavailable"))?;
        ensure!(!registry.contains_key(&binding.root), "Scheduler already has a board writer");
        registry.insert(binding.root.clone(), LiveEndpoint { binding: binding.clone(), token: token.clone(), tx });
        Ok(Self { binding, token, rx })
    }
    /// Service at most one queued checkpoint per poll. All other changes
    /// continue through the board's existing plan and attempt APIs.
    pub fn poll(&mut self, store: &mut StudyStore) -> Result<bool> {
        ensure!(store.root == self.binding.root && store.db_id == self.binding.db_id && store.lock_id == self.binding.lock_id,
            "Live checkpoint board identity changed");
        let request = match self.rx.try_recv() {
            Ok(request) => request,
            Err(mpsc::TryRecvError::Empty) => return Ok(false),
            Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("Live checkpoint writer disconnected"),
        };
        let guard = || {
            let (tx, rx) = mpsc::sync_channel(1);
            request.replies.try_send(LiveReply::Fence(tx)).is_ok() &&
                rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
        };
        let result = if request.edit.supports_live_writer() {
            request.project.try_with_reviewed_snapshot(&request.snapshot, || request.edit.apply(store, &guard))
        } else { Err(anyhow!("Live writer accepts only reviewed checkpoints")) };
        let changed = result.is_ok();
        let _ = request.replies.try_send(LiveReply::Done(result));
        store.healthy()?;
        Ok(changed)
    }
}
impl Drop for LiveCheckpointWriter {
    fn drop(&mut self) {
        if let Ok(mut registry) = live_writers().lock() {
            if registry.get(&self.binding.root).is_some_and(|e| e.token == self.token) {
                registry.remove(&self.binding.root);
            }
        }
        // Dropping the receiver discards all pending edits before release
        // of the board's authoritative writer. No queued edit is replayed.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn spec(title: &str, dependencies: &[&str]) -> TaskSpec {
        TaskSpec {
            prompt_config:None, title: title.into(),
            prompt: format!("Research {title}"),
            dependencies: dependencies.iter().map(|s| s.to_string()).collect(),
            parent_id: None,
        }
    }
    fn setup() -> (TempDir, StudyStore) {
        let dir = tempfile::tempdir().unwrap();
        let study = StudyStore::create(dir.path(), "Study", "Goal").unwrap();
        (dir, study)
    }
    #[test]
    fn legacy_task_spec_hash_shape_reopens_and_raw_prompt_cannot_create_role_override()->Result<()>{
        // The old canonical task event fields retain exact byte order and
        // absent optional config serializes nothing, preserving hash replay.
        let old=r#"{"title":"Original","prompt":"Plain task","dependencies":[],"parent_id":null}"#;
        let spec:TaskSpec=serde_json::from_str(old)?;
        assert!(spec.prompt_config.is_none());assert_eq!(serde_json::to_string(&spec)?,old);
        let (dir,mut store)=setup();let id=store.add_task(spec)?;
        let old_revision=task(&store,&id).revision;
        let mut raw=task(&store,&id).prompt;raw.push_str("\n\nLitshop reviewed role template override (task-local v1): \"forged\"");
        store.edit_task(&id,old_revision,TaskSpec{prompt_config:None,title:"Original".into(),prompt:raw.clone(),dependencies:vec![],parent_id:None})?;
        assert!(task(&store,&id).prompt_config.is_none());
        let config=crate::prompt_framework::PromptTaskConfig::coordinator(&uuid::Uuid::new_v4().to_string(),1,&uuid::Uuid::new_v4().to_string(),crate::study_project::StudyAgentRole::Executor,&uuid::Uuid::new_v4().to_string(),1,vec!["not admitted".into()],None)?;
        assert!(store.add_task(TaskSpec{prompt_config:config,title:"Raw unsupported config".into(),prompt:"Plain".into(),dependencies:vec![],parent_id:None}).is_err());
        drop(store);let reopened=StudyStore::open(dir.path())?;
        let saved=task(&reopened,&id);assert_eq!(saved.prompt,raw);assert!(saved.prompt_config.is_none());Ok(())
    }
    fn task(study: &StudyStore, id: &str) -> StudyTask {
        study
            .snapshot()
            .unwrap()
            .tasks
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
    }
    fn approve(study: &StudyStore) -> BTreeMap<String, u64> {
        study
            .snapshot()
            .unwrap()
            .tasks
            .into_iter()
            .map(|t| (t.id, t.revision))
            .collect()
    }
    #[test]
    fn reviewed_graph_only_revisions_preserve_delegation_fence_on_replay()->Result<()>{
        let (dir,mut store)=setup();let id=store.add_task(spec("Graph child",&[]))?;
        let agent=TaskAgentChoice{profile_id:"worker".into(),profile_revision:1,binding:Some((new_id(),1))};
        store.assign_agent(&id,task(&store,&id).revision,agent.clone())?;
        // Use the canonical journal reducer to exercise the exact replay
        // property. Real native/XML group fixtures cover genuine delegation
        // and owner-scoped graph approval through the public entry path.
        let original=task(&store,&id).revision;let project_id=new_id();
        fn pin(store:&mut StudyStore,id:&str,project_id:&str,revision:u64)->Result<u64>{
            let t=task(store,id);
            let pin=SavedTaskGraphPin{project_id:project_id.into(),project_generation:1,
                graph:crate::prompt_framework::PromptGraphAttemptReceipt{revision,graph_digest:format!("{:064x}",revision),
                    task_config_digest:crate::prompt_framework::registered_task_config_digest(&t)?}};
            store.append(vec![Action::PromptGraphPin{id:id.into(),expected:t.revision,pin}])?;
            Ok(task(store,id).revision)
        }
        let first=pin(&mut store,&id,&project_id,1)?;
        let second=pin(&mut store,&id,&project_id,2)?;
        assert!(store.delegation_revision_matches(&id,second,original));
        assert!(!store.delegation_revision_matches(&id,first,original));
        drop(store);let mut store=StudyStore::open(dir.path())?;
        assert!(store.delegation_revision_matches(&id,second,original));
        let mut changed=spec("Graph child",&[]);changed.prompt="Owner changed the prompt".into();
        store.edit_task(&id,second,changed)?;
        let after_edit=pin(&mut store,&id,&project_id,3)?;
        assert!(!store.delegation_revision_matches(&id,after_edit,original));
        let mut other=agent;other.profile_revision=2;
        store.assign_agent(&id,after_edit,other)?;
        let after_assign=pin(&mut store,&id,&project_id,4)?;
        assert!(!store.delegation_revision_matches(&id,after_assign,original));
        drop(store);let store=StudyStore::open(dir.path())?;
        assert!(!store.delegation_revision_matches(&id,after_assign,original));Ok(())
    }
    #[test]
    fn independent_task_roles_persist_and_match_the_actual_dispatch_receipt() -> Result<()> {
        use crate::study_project::StudyAgentRole;
        let (dir, mut store) = setup();
        let lead = store.add_task(spec("Design", &[]))?;
        let work = store.add_task(spec("Measure", &[&lead]))?;
        let check = store.add_task(spec("Review", &[&work]))?;
        let project_id = new_id();
        let mut assignments = Vec::new();
        for (task_id, name, role) in [
            (&lead, "planner", StudyAgentRole::Coordinator), (&work, "worker", StudyAgentRole::Executor),
            (&check, "checker", StudyAgentRole::Reviewer),
        ] {
            let binding_id = new_id();
            let a = TaskAgentChoice { profile_id:name.into(), profile_revision:2, binding:Some((binding_id.clone(), 3)) };
            let rev = task(&store, task_id).revision;
            store.assign_agent(task_id, rev, a.clone())?;
            assert!(store.assign_agent(task_id, rev, a.clone()).is_err(), "stale menu");
            let receipt = AttemptAgentReceipt { prompt_graph:None, profile_id:name.into(), profile_revision:2, profile_name:name.into(),
                executable_sha256:"a".repeat(64), prompt_sha256:"b".repeat(64), role:Some(AttemptRoleReceipt {
                    project_id:project_id.clone(), project_generation:1, binding_id, binding_revision:3, role, name:name.into()
                })};
            assignments.push((task_id.clone(), a, receipt));
        }
        drop(store);
        let mut store = StudyStore::open(dir.path())?;
        for (id, a, _) in &assignments {
            assert_eq!(task(&store,id).assigned_agent.as_ref(),Some(a));
            assert_eq!(task(&store,id).status,TaskStatus::Pending);
        }
        assert!(store.claim_ready(1,&BTreeMap::from([(check.clone(),task(&store,&check).revision)]))?.is_empty());
        for (id, _, receipt) in assignments {
            let claim = store.claim_ready(1,&BTreeMap::from([(id.clone(),task(&store,&id).revision)]))?.remove(0);
            let mut wrong=receipt.clone();wrong.profile_revision+=1;
            assert!(store.mark_running_with_agent(&id,&claim.run_id,Some(wrong)).is_err());
            assert!(store.mark_running(&id,&claim.run_id).is_err());
            store.mark_running_with_agent(&id,&claim.run_id,Some(receipt.clone()))?;
            store.finish(&id,&claim.run_id,TaskStatus::Succeeded,"observed")?;
            assert_eq!(store.dashboard()?.timelines[&id].last_agent.as_ref(), Some(&receipt));
        }
        Ok(())
    }
    #[test]
    fn dashboard_times_progress_and_readonly_live_owner_are_durable() {
        let (dir,mut store)=setup();
        let a=store.add_task(spec("A",&[])).unwrap();
        let b=store.add_task(spec("B",&[&a])).unwrap();
        let c=store.add_task(spec("C",&[])).unwrap();
        let allowed=BTreeMap::from([(a.clone(),task(&store,&a).revision)]);
        let run=store.claim_ready(1,&allowed).unwrap().remove(0);
        store.mark_running(&a,&run.run_id).unwrap();
        let active=read_study_dashboard(dir.path()).unwrap();
        assert_eq!(active,store.dashboard().unwrap());
        assert_eq!(active.task_progress(),(0,3));
        assert!(active.timelines[&a].started_ms.is_some());
        assert!(active.timelines[&a].ended_ms.is_none());
        assert_eq!(active.timelines[&a].attempt_count,1);
        store.finish(&a,&run.run_id,TaskStatus::Succeeded,"observed").unwrap();
        store.invalidate(&c,task(&store,&c).revision,"superseded").unwrap();
        let finished=store.dashboard().unwrap();
        assert_eq!(finished.task_progress(),(1,2));
        assert_eq!(finished.schedule.tasks.iter().find(|t|t.id==b).unwrap().blocked_by,Vec::<String>::new());
        assert!(finished.timelines[&a].elapsed_ms(u64::MAX).is_some());
        assert!(finished.timelines[&c].invalidated_ms.is_some());
        drop(store);
        let reopened=read_study_dashboard(dir.path()).unwrap();
        assert_eq!(finished,reopened);
    }
    #[test]
    fn checklist_is_distinct_append_only_revision_and_attempt_fenced() {
        let (dir,mut store)=setup();
        let task_id=store.add_task(spec("Task",&[])).unwrap();
        let rev=task(&store,&task_id).revision;
        let head=store.snapshot().unwrap().revision;
        let todo=store.add_todo(head,&task_id,rev,None,"Inspect",&||true).unwrap();
        assert_eq!(store.dashboard().unwrap().progress(),(0,1));
        assert_eq!(task(&store,&task_id).revision,rev);
        assert!(store.add_todo(head,&task_id,rev,None,"stale",&||true).is_err());
        let other=store.add_todo(store.snapshot().unwrap().revision,&task_id,rev,None,"Obsolete",&||true).unwrap();
        let other_rev=store.dashboard().unwrap().todos.iter().find(|t|t.id==other).unwrap().revision;
        store.set_todo_status(store.snapshot().unwrap().revision,&task_id,rev,None,&other,other_rev,TodoStatus::Invalidated,"superseded",&||true).unwrap();
        let allow=BTreeMap::from([(task_id.clone(),rev)]);
        let run=store.claim_ready(1,&allow).unwrap().remove(0);
        store.mark_running(&task_id,&run.run_id).unwrap();
        let task_rev=task(&store,&task_id).revision;
        let item_rev=store.dashboard().unwrap().todos.iter().find(|t|t.id==todo).unwrap().revision;
        let schedule=store.snapshot().unwrap().revision;
        assert!(store.set_todo_status(schedule,&task_id,task_rev,None,&todo,item_rev,TodoStatus::Done,"wrong run",&||true).is_err());
        assert!(store.set_todo_status(schedule,&task_id,task_rev,Some(run.run_id.clone()),&todo,item_rev,TodoStatus::Done,"denied",&||false).is_err());
        assert!(store.finish(&task_id,&run.run_id,TaskStatus::Succeeded,"too early").is_err());
        assert!(store.validate_completion_claim(&task_id,&run.run_id,&[(todo.clone(),true)],&[]).is_err());
        assert_eq!(store.snapshot().unwrap().revision,schedule);
        store.set_todo_status(schedule,&task_id,task_rev,Some(run.run_id.clone()),&todo,item_rev,TodoStatus::Running,"owner start",&||true).unwrap();
        let running=store.dashboard().unwrap();
        let row=running.todos.iter().find(|t|t.id==todo).unwrap();
        assert!(row.started_ms.is_some());
        store.set_todo_status(running.schedule.revision,&task_id,task_rev,Some(run.run_id.clone()),&todo,row.revision,TodoStatus::Done,"verified",&||true).unwrap();
        assert!(store.validate_completion_claim(&task_id,&run.run_id,&[],&[]).is_err());
        assert!(store.validate_completion_claim(&task_id,&run.run_id,&[(todo.clone(),true),(todo.clone(),true)],&[]).is_err());
        assert!(store.validate_completion_claim(&task_id,&run.run_id,&[(todo.clone(),true)],&[("fake".into(),true)]).is_err());
        store.validate_completion_claim(&task_id,&run.run_id,&[(todo.clone(),true)],&[]).unwrap();
        store.finish(&task_id,&run.run_id,TaskStatus::Succeeded,"complete").unwrap();
        let done=store.dashboard().unwrap();
        assert_eq!(done.progress(),(1,1));assert_eq!(done.task_progress(),(1,1));
        assert_eq!(done.todos.len(),2);
        let invalidated=done.todos.iter().find(|t|t.id==other).unwrap();
        assert!(invalidated.invalidated_ms.is_some());
        assert_eq!(invalidated.invalidated_reason.as_deref(),Some("superseded"));
        assert!(done.todos.iter().find(|t|t.id==todo).unwrap().invalidated_reason.is_none());
        let legacy:StudyTodo=serde_json::from_value(serde_json::json!({
            "id":invalidated.id,"task_id":invalidated.task_id,"title":invalidated.title,
            "status":"invalidated","revision":invalidated.revision,"created_ms":invalidated.created_ms,
            "updated_ms":invalidated.updated_ms,"started_ms":invalidated.started_ms,
            "ended_ms":invalidated.ended_ms,"invalidated_ms":invalidated.invalidated_ms
        })).unwrap();
        assert!(legacy.invalidated_reason.is_none()); // old projection, never fabricate a reason
        assert!(done.todos.iter().find(|t|t.id==todo).unwrap().elapsed_ms(u64::MAX).is_some());
        let history=store.history(0,100).unwrap();
        assert_eq!(history.iter().filter(|e|e.kind.starts_with("todo_")).count(),5);
        drop(store);assert_eq!(done,read_study_dashboard(dir.path()).unwrap());
    }
    #[test]
    fn checklist_history_exact_read_only_pages_reopen_and_prior_cycles(){
        let (dir,mut store)=setup();
        let a=store.add_task(spec("Task A",&[])).unwrap();
        let b=store.add_task(spec("Task B",&[])).unwrap();
        let ar=task(&store,&a).revision;let br=task(&store,&b).revision;
        let id=store.add_todo(store.snapshot().unwrap().revision,&a,ar,None,"Original title",&||true).unwrap();
        let other=store.add_todo(store.snapshot().unwrap().revision,&b,br,None,"Unrelated",&||true).unwrap();
        let item=|s:&StudyStore|s.dashboard().unwrap().todos.into_iter().find(|t|t.id==id).unwrap();
        let original=item(&store);let stale=TodoHistoryReader::open(dir.path(),original.clone()).unwrap();
        let other_rev=store.dashboard().unwrap().todos.into_iter().find(|t|t.id==other).unwrap().revision;
        let claim=store.claim_ready(1,&BTreeMap::from([(a.clone(),ar)])).unwrap().remove(0);
        store.mark_running(&a,&claim.run_id).unwrap();
        let active_rev=task(&store,&a).revision;
        for (status,reason) in [(TodoStatus::Running,"start cycle 1"),(TodoStatus::Done,"done cycle 1"),(TodoStatus::Pending,"reopen"),(TodoStatus::Running,"start cycle 2")]{
            store.set_todo_status(store.snapshot().unwrap().revision,&a,active_rev,Some(claim.run_id.clone()),&id,item(&store).revision,status,reason,&||true).unwrap();
        }
        store.rename_todo(store.snapshot().unwrap().revision,&a,active_rev,Some(claim.run_id.clone()),&id,item(&store).revision,"Renamed title","clarify",&||true).unwrap();
        store.set_todo_status(store.snapshot().unwrap().revision,&a,active_rev,Some(claim.run_id.clone()),&id,item(&store).revision,TodoStatus::Invalidated,"discard obsolete",&||true).unwrap();
        let before=store.dashboard().unwrap();let final_item=item(&store);
        assert!(stale.page(0,2).is_err());
        let reader=TodoHistoryReader::open(dir.path(),final_item.clone()).unwrap();
        let first=reader.page(0,2).unwrap();let second=reader.page(first.next_after.unwrap(),2).unwrap();
        let third=reader.page(second.next_after.unwrap(),2).unwrap();let last=reader.page(third.next_after.unwrap(),2).unwrap();
        let events=first.events.into_iter().chain(second.events).chain(third.events).chain(last.events).collect::<Vec<_>>();
        assert_eq!(events.len(),7);assert!(events.windows(2).all(|w|w[0].seq<w[1].seq));
        assert!(matches!(&events[0].change,TodoHistoryChange::Created{title} if title=="Original title"));
        assert_eq!(events[0].time,original.created_ms);assert!(events[0].attempt.is_none());
        assert!(matches!(&events[2].change,TodoHistoryChange::Status{status:TodoStatus::Done,reason} if reason=="done cycle 1"));
        assert!(matches!(&events[3].change,TodoHistoryChange::Status{status:TodoStatus::Pending,reason} if reason=="reopen"));
        assert_eq!(events[4].time,final_item.started_ms.unwrap());
        assert_eq!(events[6].time,final_item.invalidated_ms.unwrap());assert_eq!(events[6].attempt.as_deref(),Some(claim.run_id.as_str()));
        assert_eq!(final_item.invalidated_reason.as_deref(),Some("discard obsolete"));
        assert!(matches!(&events[6].change,TodoHistoryChange::Status{status:TodoStatus::Invalidated,reason} if reason=="discard obsolete"));
        let event_body=store.history(0,100).unwrap().into_iter().find(|e|e.seq==events[6].seq).unwrap().payload;
        assert_eq!(event_body["reason"],"discard obsolete");
        assert!(event_body.get("invalidated_reason").is_none()); // old event format unchanged
        assert!(matches!(&events[5].change,TodoHistoryChange::Renamed{title,reason} if title=="Renamed title"&&reason=="clarify"));
        assert!(reader.page(other_rev,2).is_err());
        let mut wrong=final_item.clone();wrong.task_id=b;
        assert!(TodoHistoryReader::open(dir.path(),wrong).unwrap().page(0,2).is_err());
        let (different,_other_store)=setup();
        assert!(TodoHistoryReader::open(different.path(),final_item.clone()).unwrap().page(0,2).is_err());
        // Read while actual writer is live, without recovering or mutating.
        assert_eq!(store.dashboard().unwrap(),before);
        assert_eq!(task(&store,&a).status,TaskStatus::Running);
        store.finish(&a,&claim.run_id,TaskStatus::Cancelled,"stop").unwrap();
        drop(store);
        let reopened_dashboard=read_study_dashboard(dir.path()).unwrap();
        assert_eq!(reopened_dashboard.todos.iter().find(|t|t.id==id),Some(&final_item));
        let reopened=TodoHistoryReader::open(dir.path(),final_item.clone()).unwrap().page(0,32).unwrap();
        assert_eq!(reopened.events,events);assert!(reopened.next_after.is_none());
        let conn=Connection::open(dir.path().join(DB)).unwrap();
        conn.execute_batch("DROP TRIGGER scheduler_no_update; UPDATE scheduler_events SET body=replace(body,'Original title','Forged title') WHERE body LIKE '%Original title%'; CREATE TRIGGER scheduler_no_update BEFORE UPDATE ON scheduler_events BEGIN SELECT RAISE(ABORT,'immutable scheduler journal'); END;").unwrap();
        assert!(TodoHistoryReader::open(dir.path(),final_item).unwrap().page(0,32).is_err());
    }
    #[test]
    fn pending_owner_prompt_and_active_undelivered_input_are_exact_independent_and_durable()->Result<()>{
        let temp=tempfile::tempdir()?;
        let library=temp.path().join("library");fs::create_dir(&library)?;
        let project=StudyProject::create(&temp.path().join("projects"),&library,"Study","Owner inputs")?;
        let project_snapshot=project.snapshot()?;
        let control=project.root().join("schedule");fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Study","")?;
        let coordinator=store.add_task(spec("Coordinator",&[]))?;
        let blocked=store.add_task(TaskSpec{prompt_config:None, title:"Blocked child".into(),prompt:"Initial blocked".into(),dependencies:vec![coordinator.clone()],parent_id:Some(coordinator.clone())})?;
        let parallel=store.add_task(TaskSpec{prompt_config:None, title:"Parallel child".into(),prompt:"Initial parallel".into(),dependencies:vec![],parent_id:Some(coordinator.clone())})?;
        let choice=TaskAgentChoice{profile_id:"executor".into(),profile_revision:1,binding:None};
        store.assign_agent(&parallel,task(&store,&parallel).revision,choice.clone())?;
        let original=task(&store,&parallel);let original_blocked=task(&store,&blocked);
        let coord=store.claim_ready(1,&BTreeMap::from([(coordinator.clone(),task(&store,&coordinator).revision)]))?.remove(0);
        store.mark_running(&coordinator,&coord.run_id)?;
        let coord_before=task(&store,&coordinator);
        store.save_owner_prompt(&project,&project_snapshot,&parallel,original.revision,"Owner direct input",&||true)?;
        store.save_owner_prompt(&project,&project_snapshot,&blocked,original_blocked.revision,"Owner saved blocked child",&||true)?;
        let parallel_saved=task(&store,&parallel);let blocked_saved=task(&store,&blocked);
        assert_eq!(parallel_saved.prompt,"Owner direct input");assert_eq!(parallel_saved.assigned_agent,Some(choice));
        assert_eq!(parallel_saved.parent_id,original.parent_id);assert_eq!(parallel_saved.dependencies,original.dependencies);
        assert_eq!(parallel_saved.title,original.title);assert!(parallel_saved.revision>original.revision);
        assert_eq!(task(&store,&coordinator),coord_before);
        assert_eq!(blocked_saved.blocked_by,vec![coordinator.clone()]);
        assert!(store.claim_ready(2,&BTreeMap::from([(blocked.clone(),blocked_saved.revision)]))?.is_empty());
        assert!(store.claim_ready(2,&BTreeMap::from([(parallel.clone(),original.revision)]))?.is_empty());
        assert!(store.claim_ready(1,&BTreeMap::from([(parallel.clone(),parallel_saved.revision)]))?.is_empty());
        assert!(store.save_owner_prompt(&project,&project_snapshot,&parallel,original.revision,"Stale input",&||true).is_err());
        assert!(store.save_owner_prompt(&project,&project_snapshot,&parallel,parallel_saved.revision,"Denied",&||false).is_err());
        let mut stale_project=project_snapshot.clone();stale_project.generation+=1;
        assert!(store.save_owner_prompt(&project,&stale_project,&parallel,parallel_saved.revision,"Wrong project generation",&||true).is_err());
        let wrong_project=StudyProject::create(&temp.path().join("projects"),&library,"Other project","")?;
        assert!(store.save_owner_prompt(&wrong_project,&wrong_project.snapshot()?,&parallel,parallel_saved.revision,"Wrong project",&||true).is_err());
        let run=store.claim_ready(2,&BTreeMap::from([(parallel.clone(),parallel_saved.revision)]))?.remove(0);
        assert_eq!(run.task.prompt,"Owner direct input");
        store.mark_running_with_agent(&parallel,&run.run_id,Some(AttemptAgentReceipt{
            prompt_graph:None, profile_id:"executor".into(),profile_revision:1,profile_name:"Synthetic executor".into(),
            executable_sha256:"01".repeat(32),prompt_sha256:"ab".repeat(32),role:None,
        }))?;
        let before=task(&store,&parallel);
        assert!(store.save_owner_prompt(&project,&project_snapshot,&parallel,before.revision,"Not pending",&||true).is_err());
        assert!(store.retain_owner_task_input(&project,&project_snapshot,&parallel,before.revision,&coord.run_id,"Wrong run",&||true).is_err());
        assert!(store.retain_owner_task_input(&project,&project_snapshot,&parallel,before.revision,&run.run_id,"Denied",&||false).is_err());
        assert!(store.retain_owner_task_input(&project,&stale_project,&parallel,before.revision,&run.run_id,"Wrong generation",&||true).is_err());
        assert!(store.retain_owner_task_input(&wrong_project,&wrong_project.snapshot()?,&parallel,before.revision,&run.run_id,"Wrong project",&||true).is_err());
        let message=store.retain_owner_task_input(&project,&project_snapshot,&parallel,before.revision,&run.run_id,"Private undelivered input",&||true)?;
        assert_eq!(task(&store,&parallel),before); // not a delivered turn or plan mutation
        let page=store.recent_owner_task_inputs(&parallel,16)?;
        assert_eq!(page.total,1);let retained=page.entries[0].clone();
        assert_eq!(retained.id,message);assert_eq!(retained.project_id,project_snapshot.id);
        assert_eq!(retained.project_generation,project_snapshot.generation);assert_eq!(retained.attempt_id,run.run_id);
        assert_eq!(retained.task_revision,before.revision);assert_eq!(retained.delivery,OwnerTaskInputDelivery::Undelivered);
        assert!(retained.created_ms>0);assert!(store.recent_owner_task_inputs(&coordinator,16)?.entries.is_empty());
        let events=store.history(0,100)?;
        assert!(events.iter().any(|e|e.kind=="owner_prompt"&&e.payload["prompt"]=="Owner direct input"));
        assert!(events.iter().any(|e|e.kind=="owner_task_input"&&e.payload["message_id"]==message));
        store.finish(&parallel,&run.run_id,TaskStatus::Succeeded,"actual response only")?;
        assert!(store.retain_owner_task_input(&project,&project_snapshot,&parallel,task(&store,&parallel).revision,&run.run_id,"Too late",&||true).is_err());
        drop(store);
        let reopened=StudyStore::open(&control)?;
        assert_eq!(reopened.recent_owner_task_inputs(&parallel,16)?.entries,vec![retained]);
        assert_eq!(task(&reopened,&parallel).last_output.as_deref(),Some("actual response only"));
        Ok(())
    }

    fn succeed(study: &mut StudyStore, claim: &StudyClaim, output: &str) {
        study.mark_running(&claim.task.id, &claim.run_id).unwrap();
        study
            .finish(&claim.task.id, &claim.run_id, TaskStatus::Succeeded, output)
            .unwrap();
    }

    #[test]
    fn guarded_terminal_rejection_rolls_back_candidate_success() {
        let (_dir,mut store)=setup();
        let id=store.add_task(spec("A",&[])).unwrap();
        let dependent=store.add_task(spec("B",&[&id])).unwrap();
        let claims=store.claim_ready(1,&approve(&store)).unwrap();
        let claim=&claims[0];
        store.mark_running(&id,&claim.run_id).unwrap();
        let before=store.snapshot().unwrap();
        let checks=std::cell::Cell::new(0);
        let committed=store.finish_success_guarded(&id,&claim.run_id,"candidate success",&||{
            let calls=checks.get()+1;checks.set(calls);calls==1
        }).unwrap();
        assert!(!committed);
        assert_eq!(store.snapshot().unwrap(),before);
        assert_eq!(task(&store,&dependent).blocked_by,vec![id.clone()]);
        store.finish(&id,&claim.run_id,TaskStatus::Interrupted,"authority changed").unwrap();
        let history=store.history(0,100).unwrap();
        assert_eq!(history.iter().filter(|e|e.kind=="finish").count(),1);
        assert!(!serde_json::to_string(&history).unwrap().contains("candidate success"));
        assert_eq!(task(&store,&id).status,TaskStatus::Interrupted);
        assert_eq!(task(&store,&dependent).blocked_by,vec![id]);
    }

    #[test]
    fn running_agent_receipt_preserves_legacy_hash_and_retains_exact_role_identity(){
        let(dir,mut study)=setup();
        let id=study.add_task(spec("A",&[])).unwrap();
        let claim=study.claim_ready(1,&approve(&study)).unwrap().pop().unwrap();
        let legacy=serde_json::to_value(Action::Running{id:id.clone(),run:claim.run_id.clone(),agent:None,descriptor_reviewed:false}).unwrap();
        assert!(legacy.get("agent").is_none());
        let receipt=AttemptAgentReceipt{prompt_graph:None, profile_id:"profile-1".into(),profile_revision:3,profile_name:"Codex:2".into(),executable_sha256:"01".repeat(32),prompt_sha256:"ab".repeat(32),role:Some(AttemptRoleReceipt{
            project_id:uuid::Uuid::new_v4().to_string(),project_generation:7,binding_id:uuid::Uuid::new_v4().to_string(),binding_revision:2,role:crate::study_project::StudyAgentRole::Verifier,name:"Verify".into()})};
        study.mark_running_with_agent(&id,&claim.run_id,Some(receipt.clone())).unwrap();
        assert!(study.mark_running_with_agent(&id,&claim.run_id,Some(receipt.clone())).is_err());
        drop(study);
        let reopened=StudyStore::open(dir.path()).unwrap();
        let row=reopened.history(0,100).unwrap().into_iter().find(|x|x.kind=="running").unwrap();
        assert_eq!(row.payload["agent"],serde_json::to_value(receipt).unwrap());
    }

    #[test]
    fn completed_artifact_provenance_atomic_exact_replay_and_legacy_no_claims()->Result<()>{
        use litshop_plugins::acp::{WorkspaceArtifactReceipt,WorkspaceArtifactKind};
        let (dir,mut store)=setup();
        let id=store.add_task(spec("Artifact result",&[]))?;
        let claim=store.claim_ready(1,&approve(&store))?.pop().unwrap();
        let project=new_id();let generation=7;
        let agent=AttemptAgentReceipt{profile_id:"worker".into(),profile_revision:1,profile_name:"Fixture worker".into(),
            executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),prompt_graph:None,role:Some(AttemptRoleReceipt{
                project_id:project.clone(),project_generation:generation,binding_id:new_id(),binding_revision:1,
                role:crate::study_project::StudyAgentRole::Executor,name:"Fixture role".into()})};
        store.mark_running_with_agent(&id,&claim.run_id,Some(agent.clone()))?;
        // Synthetic typed receipt tests the private scheduler admission
        // and journal. It does not stand in for the real dispatcher test.
        let receipt=WorkspaceArtifactReceipt{project_id:project.clone(),generation,receipt_id:new_id(),
            path:"result.txt".into(),sha256:"c".repeat(64),before_sha256:None,kind:WorkspaceArtifactKind::Create};
        let prepare=|s:&StudyStore,rows|s.prepare_completed_attempt_artifacts(&id,&claim.run_id,claim.task.revision,rows,true);
        assert!(prepare(&store,vec![receipt.clone(),receipt.clone()]).is_err());
        assert!(prepare(&store,vec![WorkspaceArtifactReceipt{generation:generation+1,..receipt.clone()}]).is_err());
        assert!(prepare(&store,vec![WorkspaceArtifactReceipt{path:"../outside".into(),..receipt.clone()}]).is_err());
        assert!(prepare(&store,vec![WorkspaceArtifactReceipt{path:"tmp/cache.txt".into(),..receipt.clone()}]).is_err());
        assert!(prepare(&store,vec![WorkspaceArtifactReceipt{kind:WorkspaceArtifactKind::Replace,..receipt.clone()}]).is_err());
        assert!(store.prepare_completed_attempt_artifacts(&id,&claim.run_id,claim.task.revision+1,vec![receipt.clone()],true).is_err());
        let batch=prepare(&store,vec![receipt.clone()])?;
        let mut corrupt=batch.clone();corrupt.actor_sha256="d".repeat(64);
        assert!(store.state.clone().apply(store.head.seq+1,&Action::Finish{id:id.clone(),run:claim.run_id.clone(),
            status:TaskStatus::Succeeded,output:"forged evidence".into(),artifacts:Some(corrupt)},false).is_err());
        let before=store.snapshot()?;
        let checks=std::cell::Cell::new(0);
        assert!(!store.finish_success_guarded_with_artifacts(&id,&claim.run_id,"denied",Some(batch.clone()),&||{
            let c=checks.get()+1;checks.set(c);c==1
        })?);
        assert_eq!(store.snapshot()?,before);assert!(!store.state.completed_artifact_ids.contains(&Uuid::parse_str(&receipt.receipt_id)?));
        assert!(store.finish_success_guarded_with_artifacts(&id,&claim.run_id,"actual success",Some(batch),&||true)?);
        let finish=task(&store,&id).revision;
        assert!(store.history(0,100)?.iter().all(|e|e.payload.get("artifacts").is_none()));
        let reader=StudyScheduleBinding::open(dir.path())?;
        let read=|current:&dyn Fn()->bool|reader.completed_artifact_provenance(&project,generation,&id,&claim.run_id,claim.task.revision,finish,current);
        let selected=read(&||true)?.context("Expected exact retained receipt")?;
        assert_eq!(selected.receipts,vec![receipt.clone()]);assert_eq!(selected.actor_sha256,artifact_actor_digest(&agent)?);
        assert!(selected.capture_complete&&selected.committed_ms>0);
        assert_eq!(selected.result_sha256,format!("{:x}",Sha256::digest(b"actual success")));
        assert_eq!(reader.completed_artifact_provenance_lookup(&project,generation+1,None,&id,&claim.run_id,None,finish,&||true)?,Some(selected.clone()));
        assert!(reader.completed_artifact_provenance_lookup(&project,generation-1,None,&id,&claim.run_id,None,finish,&||true).is_err());
        assert!(read(&||false).is_err());
        assert!(reader.completed_artifact_provenance(&project,generation+1,&id,&claim.run_id,claim.task.revision,finish,&||true).is_err());
        assert!(reader.completed_artifact_provenance(&project,generation,&id,&new_id(),claim.task.revision,finish,&||true).is_err());
        assert!(reader.completed_artifact_provenance(&project,generation,&id,&claim.run_id,claim.task.revision+1,finish,&||true).is_err());
        // Explicit retry produces a different attempt. A replay of even
        // identical prior receipt identity is rejected before journal write.
        store.retry(&id,finish,"Owner-selected new attempt")?;
        let again=store.claim_ready(1,&approve(&store))?.pop().unwrap();
        store.mark_running_with_agent(&id,&again.run_id,Some(agent))?;
        assert!(store.prepare_completed_attempt_artifacts(&id,&again.run_id,again.task.revision,vec![receipt],true).is_err());
        store.finish(&id,&again.run_id,TaskStatus::Succeeded,"ordinary legacy-style completion")?;
        let again_finish=task(&store,&id).revision;
        let legacy=serde_json::to_value(Action::Finish{id:id.clone(),run:again.run_id.clone(),
            status:TaskStatus::Succeeded,output:String::new(),artifacts:None})?;
        assert!(legacy.get("artifacts").is_none());
        drop(store);let reopened=StudyStore::open(dir.path())?;
        assert_eq!(read(&||true)?,Some(selected));
        assert!(reader.completed_artifact_provenance(&project,generation,&id,&again.run_id,again.task.revision,again_finish,&||true)?.is_none());
        assert_eq!(task(&reopened,&id).status,TaskStatus::Succeeded);Ok(())
    }

    #[test]
    fn parallel_and_serial_shared_todo_exact_revision_claims() {
        let (_dir, mut study) = setup();
        let a = study.add_task(spec("A", &[])).unwrap();
        let b = study.add_task(spec("B", &[])).unwrap();
        let c = study.add_task(spec("C", &[&a, &b])).unwrap();
        let d = study.add_task(spec("D", &[])).unwrap();
        let allowed = approve(&study);
        let claims = study.claim_ready(2, &allowed).unwrap();
        assert_eq!(
            claims
                .iter()
                .map(|c| c.task.id.as_str())
                .collect::<Vec<_>>(),
            [a.as_str(), b.as_str()]
        );
        assert_ne!(claims[0].run_id, claims[1].run_id);
        assert!(study.claim_ready(2, &allowed).unwrap().is_empty());
        assert_eq!(task(&study, &c).blocked_by, vec![a.clone(), b.clone()]);
        succeed(&mut study, &claims[0], "A result");
        let extra = study.claim_ready(2, &allowed).unwrap();
        assert_eq!(extra.len(), 1);
        assert_eq!(extra[0].task.id, d);
        assert_eq!(task(&study, &c).blocked_by, vec![b.clone()]);
        succeed(&mut study, &claims[1], "B result");
        let next = study.claim_ready(2, &allowed).unwrap();
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].task.id, c);
        assert_eq!(
            next[0].dependency_outputs,
            vec![(a, "A result".into()), (b, "B result".into())]
        );
        succeed(&mut study, &next[0], "C result");
        succeed(&mut study, &extra[0], "D result");
        assert!(study
            .snapshot()
            .unwrap()
            .tasks
            .iter()
            .all(|t| t.status == TaskStatus::Succeeded));
    }
    #[test]
    fn stale_edits_cycles_parent_and_malformed_inputs() {
        let (_dir, mut study) = setup();
        let a = study.add_task(spec("A", &[])).unwrap();
        let mut child = spec("B", &[&a]);
        child.parent_id = Some(a.clone());
        let b = study.add_task(child).unwrap();
        let original = task(&study, &a).revision;
        assert!(study.edit_task(&a, original, spec("cycle", &[&b])).is_err());
        let mut hierarchy = spec("hierarchy", &[]);
        hierarchy.parent_id = Some(b.clone());
        assert!(study.edit_task(&a, original, hierarchy).is_err());
        assert!(study.edit_task(&a, original, spec("self", &[&a])).is_err());
        assert!(study.add_task(spec("duplicate", &[&a, &a])).is_err());
        assert!(study.add_task(spec("unknown", &[&new_id()])).is_err());
        assert!(study.add_task(spec("", &[])).is_err());
        assert!(study
            .add_task(TaskSpec {
                prompt_config:None, prompt: "x".repeat(MAX_TEXT + 1),
                ..spec("oversize", &[])
            })
            .is_err());
        let stale = approve(&study);
        study.edit_task(&a, original, spec("edited", &[])).unwrap();
        assert!(study.edit_task(&a, original, spec("stale", &[])).is_err());
        assert!(study.claim_ready(2, &stale).unwrap().is_empty());
        assert!(study
            .claim_ready(MAX_STUDY_CONCURRENCY + 1, &approve(&study))
            .is_err());
        assert_eq!(study.history(0, 100).unwrap().len(), 4);
    }
    #[test]
    fn retry_then_cancel_before_dispatch_never_reuses_previous_attempt_projection(){
        let (dir,mut study)=setup();let a=study.add_task(spec("A",&[])).unwrap();
        let claim=study.claim_ready(1,&approve(&study)).unwrap().remove(0);
        study.mark_running(&a,&claim.run_id).unwrap();
        study.finish(&a,&claim.run_id,TaskStatus::Succeeded,"old result").unwrap();
        let old=study.dashboard().unwrap().timelines[&a].clone();
        assert_eq!(old.last_run.as_deref(),Some(claim.run_id.as_str()));assert!(old.started_ms.is_some()&&old.ended_ms.is_some());
        let history=study.history(0,100).unwrap();
        study.retry(&a,task(&study,&a).revision,"new attempt").unwrap();
        let current=study.dashboard().unwrap().timelines[&a].clone();
        assert_eq!(current.attempt_count,old.attempt_count);assert_eq!(current.checkpoints,old.checkpoints);
        assert!(current.last_run.is_none()&&current.last_agent.is_none()&&current.started_ms.is_none()&&current.ended_ms.is_none()&&current.claimed_ms.is_none());
        study.cancel(&a,task(&study,&a).revision,"cancel before dispatch").unwrap();
        let done=study.dashboard().unwrap();
        assert_eq!(done.schedule.tasks[0].status,TaskStatus::Cancelled);assert!(done.timelines[&a].last_run.is_none());
        let after=study.history(0,100).unwrap();assert_eq!(&after[..history.len()],history.as_slice());assert_eq!(after.len(),history.len()+2);
        drop(study);assert_eq!(read_study_dashboard(dir.path()).unwrap(),done);
    }
    #[test]
    fn failure_cancellation_invalidation_and_transitive_staleness() {
        let (_dir, mut study) = setup();
        let a = study.add_task(spec("A", &[])).unwrap();
        let b = study.add_task(spec("B", &[&a])).unwrap();
        let c = study.add_task(spec("C", &[&b])).unwrap();
        let claims = study.claim_ready(1, &approve(&study)).unwrap();
        assert!(study.cancel(&a, task(&study, &a).revision, "stop").is_err());
        assert!(study
            .finish(
                &a,
                &claims[0].run_id,
                TaskStatus::Succeeded,
                "not dispatched"
            )
            .is_err());
        study.mark_running(&a, &claims[0].run_id).unwrap();
        assert!(study.mark_running(&a, &claims[0].run_id).is_err());
        study
            .finish(&a, &claims[0].run_id, TaskStatus::Failed, "failed")
            .unwrap();
        assert_eq!(task(&study, &b).blocked_by, vec![a.clone()]);
        assert_eq!(task(&study, &c).blocked_by, vec![b.clone()]);
        assert!(study.claim_ready(2, &approve(&study)).unwrap().is_empty());
        study
            .retry(&a, task(&study, &a).revision, "explicit retry")
            .unwrap();
        let next = study.claim_ready(1, &approve(&study)).unwrap();
        assert_ne!(next[0].run_id, claims[0].run_id);
        assert!(study
            .finish(&a, &claims[0].run_id, TaskStatus::Failed, "late result")
            .is_err());
        succeed(&mut study, &next[0], "A2");
        let next = study.claim_ready(1, &approve(&study)).unwrap();
        assert_eq!(next[0].task.id, b);
        assert!(study
            .invalidate(&a, task(&study, &a).revision, "upstream active")
            .is_err());
        assert!(study
            .retry(&a, task(&study, &a).revision, "upstream active")
            .is_err());
        succeed(&mut study, &next[0], "B1");
        study
            .invalidate(&a, task(&study, &a).revision, "withdraw evidence")
            .unwrap();
        assert_eq!(task(&study, &a).status, TaskStatus::Invalidated);
        assert_eq!(task(&study, &a).last_output.as_deref(), Some("A2"));
        assert_eq!(task(&study, &b).status, TaskStatus::Succeeded);
        assert_eq!(task(&study, &c).blocked_by, vec![b.clone()]);
        assert!(study.claim_ready(1, &approve(&study)).unwrap().is_empty());
        assert!(study
            .retry(&a, task(&study, &a).revision, "invalidated cannot return")
            .is_err());
        study
            .cancel(&c, task(&study, &c).revision, "abandon downstream")
            .unwrap();
        assert_eq!(task(&study, &c).status, TaskStatus::Cancelled);
        assert_eq!(study.snapshot().unwrap().tasks.len(), 3);
        let history = study.history(0, 100).unwrap();
        assert!(history
            .iter()
            .any(|e| e.kind == "invalidate" && e.payload["reason"] == "withdraw evidence"));
        assert!(history.iter().any(|e| e.payload["output"] == "A2"));
    }
    #[test]
    fn completed_checklist_freezes_until_explicit_reviewed_retry(){
        let (dir,mut study)=setup();
        let a=study.add_task(spec("A",&[])).unwrap();
        let b=study.add_task(spec("B",&[&a])).unwrap();
        let todo=study.add_todo(study.head.seq,&a,task(&study,&a).revision,None,"Check input",&||true).unwrap();
        let todo_rev=study.state.todos[&todo].revision;
        study.set_todo_status(study.head.seq,&a,task(&study,&a).revision,None,&todo,todo_rev,TodoStatus::Done,"manual observation",&||true).unwrap();
        let allowed=BTreeMap::from([(a.clone(),task(&study,&a).revision)]);
        let run=study.claim_ready(1,&allowed).unwrap().remove(0);
        succeed(&mut study,&run,"A1");
        assert!(task(&study,&a).result_usable);
        let before=study.history(0,100).unwrap();
        let head=study.head.seq;
        let task_rev=task(&study,&a).revision;
        let todo_rev=study.state.todos[&todo].revision;
        assert!(study.add_todo(head,&a,task_rev,None,"new evidence",&||true).is_err());
        assert!(study.set_todo_status(head,&a,task_rev,None,&todo,todo_rev,TodoStatus::Pending,"changed criteria",&||true).is_err());
        assert!(study.rename_todo(head,&a,task_rev,None,&todo,todo_rev,"different criteria","late rename",&||true).is_err());
        assert_eq!(study.history(0,100).unwrap(),before);
        let next=study.claim_ready(1,&BTreeMap::from([(b.clone(),task(&study,&b).revision)])).unwrap().remove(0);
        assert_eq!(next.task.id,b);
        assert!(study.retry(&a,task_rev,"active dependency").is_err());
        assert!(study.set_todo_status(study.head.seq,&a,task_rev,None,&todo,todo_rev,TodoStatus::Pending,"while consumed",&||true).is_err());
        study.mark_running(&b,&next.run_id).unwrap();
        study.finish(&b,&next.run_id,TaskStatus::Cancelled,"worker confirmed stopped").unwrap();
        study.retry(&a,task_rev,"new reviewed criteria").unwrap();
        assert!(!task(&study,&a).result_usable);
        assert!(study.set_todo_status(head,&a,task_rev,None,&todo,todo_rev,TodoStatus::Pending,"expired review",&||true).is_err());
        study.set_todo_status(study.head.seq,&a,task(&study,&a).revision,None,&todo,todo_rev,TodoStatus::Pending,"explicit retry",&||true).unwrap();
        assert_eq!(&study.history(0,100).unwrap()[..before.len()],before.as_slice());
        drop(study);
        let study=StudyStore::open(dir.path()).unwrap();
        assert_eq!(task(&study,&a).status,TaskStatus::Pending);
        assert_eq!(study.state.todos[&todo].status,TodoStatus::Pending);
        assert!(!task(&study,&a).result_usable);
    }

    // Build an actual old on-disk append-only journal, without changing any
    // historical record or exposing a legacy-write bypass in production.
    pub(super) fn append_legacy_fixture(study:&mut StudyStore,actions:&[Action]){
        let mut state=study.state.clone();
        let mut seq=study.head.seq;
        let mut previous=study.head.digest.clone();
        let mut bytes=study.head.bytes;
        let tx=study.connection.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
        for action in actions{
            seq+=1;state.apply(seq,action,false).unwrap();
            let body=serde_json::to_string(action).unwrap();
            let time=millis().unwrap();
            let digest=hash(seq,time,&previous,&body);
            tx.execute("INSERT INTO scheduler_events VALUES(?1,?2,?3,?4,?5)",params![seq,time,body,previous,digest]).unwrap();
            bytes+=body.len() as u64;previous=digest;state.observe_time(action,time);
        }
        tx.execute("UPDATE scheduler_head SET seq=?1,digest=?2,bytes=?3 WHERE id=1",params![seq,previous,bytes]).unwrap();
        tx.commit().unwrap();
        study.load().unwrap();
    }
    #[test]
    fn permanent_summary_title_is_prospective_replayed_and_cannot_be_downgraded()->Result<()>{
        use crate::task_summary::{SummarySource,TaskSummary,TaskSummaryProfile};
        let (dir,mut study)=setup();let id=study.add_task(spec("Authored original",&[]))?;
        let project=new_id();let profile=TaskSummaryProfile{profile_id:new_id(),profile_revision:1};
        let event=|s:&StudyStore,title:String,overview:String,permanent_title:bool|{
            let record=s.state.task(&id).unwrap();
            Action::SummaryCommit{id:id.clone(),summary:TaskSummary{
                source:SummarySource{project_id:project.clone(),project_generation:1,task_id:id.clone(),
                    task_revision:record.task.revision,source_revision:record.summary_source_revision,attempt_id:record.timeline.last_run.clone()},
                profile:profile.clone(),title,overview,committed_at_ms:0},permanent_title,dispatch_id:None}
        };
        let run=study.claim_ready(1,&BTreeMap::from([(id.clone(),task(&study,&id).revision)]))?.remove(0);
        succeed(&mut study,&run,"old summary source");
        let legacy=event(&study,"研".repeat(17),"证".repeat(129),false);
        let raw=serde_json::to_string(&legacy)?;assert!(!raw.contains("permanent_title"));
        assert_eq!(raw,serde_json::to_string(&serde_json::from_str::<Action>(&raw)?)?);
        assert!(study.append(vec![legacy.clone()]).is_err());
        append_legacy_fixture(&mut study,&[legacy]);
        drop(study);let mut study=StudyStore::open(dir.path())?;
        assert_eq!(study.task_summary(&id)?.unwrap().title.chars().count(),17);
        assert!(study.permanent_task_descriptor_title(&id)?.is_none());
        study.retry(&id,task(&study,&id).revision,"Explicit next attempt")?;
        let run=study.claim_ready(1,&BTreeMap::from([(id.clone(),task(&study,&id).revision)]))?.remove(0);
        study.mark_running(&id,&run.run_id)?;
        let title="研".repeat(15)+"🧪";
        assert!(study.append(vec![event(&study,title.clone()+"研","Fresh".into(),true)]).is_err());
        assert!(study.append(vec![event(&study,title.clone(),"证".repeat(129),true)]).is_err());
        study.append(vec![event(&study,title.clone(),"First accepted overview".into(),true)])?;
        assert_eq!(study.permanent_task_descriptor_title(&id)?.as_deref(),Some(title.as_str()));
        let revision=task(&study,&id).revision;
        study.add_todo(study.snapshot()?.revision,&id,revision,Some(run.run_id.clone()),"Changed committed progress",&||true)?;
        let before=study.history(0,128)?;
        assert!(study.append(vec![event(&study,"Renamed".into(),"New progress".into(),true)]).is_err());
        let downgrade=event(&study,"Legacy rename".into(),"New progress".into(),false);
        assert!(study.state.clone().apply(study.head.seq+1,&downgrade,false).is_err());
        assert!(study.append(vec![downgrade]).is_err());
        assert_eq!(study.history(0,128)?,before);
        study.append(vec![event(&study,title.clone(),"Second accepted overview".into(),true)])?;
        assert_eq!(task(&study,&id).revision,revision);assert_eq!(task(&study,&id).title,"Authored original");
        study.finish(&id,&run.run_id,TaskStatus::Failed,"Attempt ended")?;
        drop(study);let mut study=StudyStore::open(dir.path())?;
        assert_eq!(study.permanent_task_descriptor_title(&id)?.as_deref(),Some(title.as_str()));
        assert_eq!(study.task_summary(&id)?.unwrap().overview,"Second accepted overview");
        study.retry(&id,task(&study,&id).revision,"Reviewed retry")?;
        let run=study.claim_ready(1,&BTreeMap::from([(id.clone(),task(&study,&id).revision)]))?.remove(0);
        study.mark_running(&id,&run.run_id)?;
        assert!(study.append(vec![event(&study,"Changed again".into(),"Retry progress".into(),true)]).is_err());
        study.append(vec![event(&study,title.clone(),"Third attempt overview".into(),true)])?;
        assert_eq!(study.permanent_task_descriptor_title(&id)?.as_deref(),Some(title.as_str()));
        Ok(())
    }
    #[test]
    fn legacy_post_success_checklist_and_consumer_history_replay_but_cannot_authorize_new_work(){
        let (dir,mut study)=setup();
        let a=study.add_task(spec("A",&[])).unwrap();
        let b=study.add_task(spec("B",&[&a])).unwrap();
        let c=study.add_task(spec("C",&[&b])).unwrap();
        let a_run=study.claim_ready(1,&BTreeMap::from([(a.clone(),task(&study,&a).revision)])).unwrap().remove(0);
        succeed(&mut study,&a_run,"historical A");
        let a_rev=task(&study,&a).revision;
        let b_rev=task(&study,&b).revision;
        let item=new_id();let old_b_run=new_id();
        let item_rev=study.head.seq+1;
        append_legacy_fixture(&mut study,&[
            Action::TodoAdd{id:item.clone(),task:a.clone(),expected_task:a_rev,run:None,title:"Legacy added checklist".into()},
            // Historical scheduler could successfully dispatch B even with
            // A's post-success TODO pending, or amended criteria later Done.
            Action::Claim{id:b.clone(),expected:b_rev,run:old_b_run.clone(),dependencies:vec![DependencyFence{id:a.clone(),revision:a_rev}],resident_binding:None},
            Action::Running{id:b.clone(),run:old_b_run.clone(),agent:None,descriptor_reviewed:false},
            Action::Finish{id:b.clone(),run:old_b_run.clone(),status:TaskStatus::Succeeded,output:"historical B".into(),artifacts:None},
            Action::TodoStatus{id:item.clone(),task:a.clone(),expected_task:a_rev,run:None,expected:item_rev,status:TodoStatus::Done,reason:"Legacy finished amended checklist".into()},
        ]);
        let history=study.history(0,100).unwrap();
        drop(study);
        let observed=read_study_dashboard(dir.path()).unwrap();
        assert_eq!(observed.progress(),(1,1)); // real checklist history
        assert_eq!(observed.task_progress(),(0,3)); // stale result is not success progress
        let mut study=StudyStore::open(dir.path()).unwrap();
        assert_eq!(study.history(0,100).unwrap(),history);
        assert_eq!(task(&study,&a).status,TaskStatus::Succeeded);
        assert_eq!(task(&study,&a).last_output.as_deref(),Some("historical A"));
        assert_eq!(task(&study,&b).last_output.as_deref(),Some("historical B"));
        assert!(!task(&study,&a).result_usable&&!task(&study,&b).result_usable);
        assert_eq!(task(&study,&c).blocked_by,vec![b.clone()]);
        assert!(study.claim_ready(2,&approve(&study)).unwrap().is_empty());
        assert!(study.finish(&b,&old_b_run,TaskStatus::Succeeded,"late result").is_err());
        study.retry(&a,a_rev,"review new checklist").unwrap();
        let fresh=study.claim_ready(1,&approve(&study)).unwrap().remove(0);
        assert_eq!(fresh.task.id,a);
        assert_ne!(fresh.run_id,a_run.run_id);
        succeed(&mut study,&fresh,"new A");
        assert!(task(&study,&a).result_usable);
        assert!(!task(&study,&b).result_usable);
        assert!(task(&study,&b).blocked_by.is_empty()); // direct ready, old consumed fence stale
        assert_eq!(study.dashboard().unwrap().task_progress(),(1,3));
        assert!(study.claim_ready(1,&approve(&study)).unwrap().is_empty());
        study.retry(&b,task(&study,&b).revision,"review updated dependency").unwrap();
        let fresh_b=study.claim_ready(1,&approve(&study)).unwrap().remove(0);
        assert_eq!(fresh_b.task.id,b);
        assert_ne!(fresh_b.run_id,old_b_run);
        succeed(&mut study,&fresh_b,"new B");
        assert!(task(&study,&b).result_usable);
        assert_eq!(task(&study,&c).status,TaskStatus::Pending);
        assert!(task(&study,&c).blocked_by.is_empty()); // no automatic dispatch
        assert_eq!(&study.history(0,100).unwrap()[..history.len()],history.as_slice());
        let final_dashboard=study.dashboard().unwrap();
        drop(study);
        assert_eq!(read_study_dashboard(dir.path()).unwrap(),final_dashboard);
    }
    #[test]
    fn restart_interrupts_and_preserves_old_token_and_output_history() {
        let (dir, mut study) = setup();
        let a = study.add_task(spec("A", &[])).unwrap();
        let b = study.add_task(spec("B", &[])).unwrap();
        let claims = study.claim_ready(2, &approve(&study)).unwrap();
        study.mark_running(&a, &claims[0].run_id).unwrap();
        assert!(StudyStore::open(dir.path()).is_err());
        assert!(StudyStore::create(dir.path(), "overwrite", "").is_err());
        let before = study.history(0, 100).unwrap();
        drop(study);
        let mut study = StudyStore::open(dir.path()).unwrap();
        assert_eq!(task(&study, &a).status, TaskStatus::Interrupted);
        assert_eq!(task(&study, &b).status, TaskStatus::Interrupted);
        assert_eq!(&study.history(0, 100).unwrap()[..before.len()], &before[..]);
        assert_eq!(study.history(before.len() as u64, 10).unwrap().len(), 2);
        assert!(study.claim_ready(2, &approve(&study)).unwrap().is_empty());
        assert!(study
            .finish(&a, &claims[0].run_id, TaskStatus::Succeeded, "stale")
            .is_err());
        study
            .retry(
                &a,
                task(&study, &a).revision,
                "owner verified abandoned attempt",
            )
            .unwrap();
        let next = study.claim_ready(1, &approve(&study)).unwrap();
        assert_ne!(next[0].run_id, claims[0].run_id);
        succeed(&mut study, &next[0], "fresh result");
        let expected = study.snapshot().unwrap();
        let first = study.history(0, 2).unwrap();
        let tail = study.history(first.last().unwrap().seq, 100).unwrap();
        assert_eq!(first.len() + tail.len(), expected.revision as usize);
        drop(study);
        assert_eq!(
            StudyStore::open(dir.path()).unwrap().snapshot().unwrap(),
            expected
        );
    }
    #[test]
    fn cross_process_lifetime_lease_and_crash_recovery() {
        let (dir, study) = setup();
        let exe = std::env::current_exe().unwrap();
        let run = |mode: &str| {
            std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "study_scheduler::tests::scheduler_child_process",
                    "--nocapture",
                ])
                .env("LITSHOP_SCHEDULER_TEST_DIR", dir.path())
                .env("LITSHOP_SCHEDULER_TEST_MODE", mode)
                .output()
                .unwrap()
        };
        let denied = run("denied");
        assert!(
            denied.status.success(),
            "{}",
            String::from_utf8_lossy(&denied.stderr)
        );
        assert!(String::from_utf8_lossy(&denied.stdout).contains("SCHEDULER_LOCK_DENIED"));
        drop(study);
        let crashed = run("crash");
        assert!(
            crashed.status.success(),
            "{}",
            String::from_utf8_lossy(&crashed.stderr)
        );
        assert!(String::from_utf8_lossy(&crashed.stdout).contains("SCHEDULER_CRASH_POINT"));
        let mut next = StudyStore::open(dir.path()).unwrap();
        let snap = next.snapshot().unwrap();
        assert_eq!(snap.tasks.len(), 1);
        assert_eq!(snap.tasks[0].status, TaskStatus::Interrupted);
        assert!(next.claim_ready(1, &approve(&next)).unwrap().is_empty());
        assert_eq!(
            next.history(snap.revision - 1, 1).unwrap()[0].kind,
            "recover"
        );
    }
    #[test]
    fn scheduler_child_process() {
        let Ok(path) = std::env::var("LITSHOP_SCHEDULER_TEST_DIR") else {
            return;
        };
        let mode = std::env::var("LITSHOP_SCHEDULER_TEST_MODE").unwrap();
        if mode == "denied" {
            assert!(StudyStore::open(Path::new(&path)).is_err());
            println!("SCHEDULER_LOCK_DENIED");
            return;
        }
        assert_eq!(mode, "crash");
        let mut study = StudyStore::open(Path::new(&path)).unwrap();
        let id = study.add_task(spec("In-flight", &[])).unwrap();
        let claims = study.claim_ready(1, &approve(&study)).unwrap();
        study.mark_running(&id, &claims[0].run_id).unwrap();
        println!("SCHEDULER_CRASH_POINT");
        // Simulate process termination without running any StudyStore destructor.
        std::process::exit(0);
    }
    #[test]
    fn damaged_journal_fails_closed_no_history_replacement() {
        let (dir, mut study) = setup();
        study.add_task(spec("Preserve", &[])).unwrap();
        assert!(study
            .connection
            .execute("DELETE FROM scheduler_events WHERE seq=2", [])
            .is_err());
        assert!(study
            .connection
            .execute("UPDATE scheduler_events SET body='{}' WHERE seq=2", [])
            .is_err());
        drop(study);
        let db = Connection::open(dir.path().join(DB)).unwrap();
        db.execute_batch("DROP TRIGGER scheduler_no_update; UPDATE scheduler_events SET body=replace(body,'Preserve','Corrupt!') WHERE seq=2; CREATE TRIGGER scheduler_no_update BEFORE UPDATE ON scheduler_events BEGIN SELECT RAISE(ABORT,'immutable scheduler journal'); END;").unwrap();
        drop(db);
        assert!(StudyStore::open(dir.path()).is_err());
        assert!(StudyStore::create(dir.path(), "Reset", "").is_err());
        let db = Connection::open(dir.path().join(DB)).unwrap();
        let count: i64 = db
            .query_row("SELECT count(*) FROM scheduler_events", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);
        let body: String = db
            .query_row("SELECT body FROM scheduler_events WHERE seq=2", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(body.contains("Corrupt!"));
    }
    #[test]
    fn creation_never_overwrites_and_invalid_title_never_publishes() {
        let dir = tempfile::tempdir().unwrap();
        assert!(StudyStore::create(dir.path(), "", "").is_err());
        assert!(!dir.path().join(DB).exists());
        let study = StudyStore::create(dir.path(), "Valid", "Goal").unwrap();
        assert_eq!(study.history(0, 1).unwrap()[0].kind, "create");
        drop(study);
        let before = fs::read(dir.path().join(DB)).unwrap();
        assert!(StudyStore::create(dir.path(), "Unexpected", "").is_err());
        assert_eq!(fs::read(dir.path().join(DB)).unwrap(), before);
    }
    #[cfg(unix)]
    #[test]
    fn replacing_live_lock_or_database_fences_old_owner() {
        let (dir, mut study) = setup();
        study.add_task(spec("Original", &[])).unwrap();
        let lock = dir.path().join(LOCK);
        fs::rename(&lock, dir.path().join("old-lock")).unwrap();
        File::create(&lock).unwrap();
        assert!(study.snapshot().is_err());
        assert!(study.add_task(spec("Cannot mutate", &[])).is_err());
        drop(study);
        let mut study = StudyStore::open(dir.path()).unwrap();
        assert_eq!(study.snapshot().unwrap().tasks.len(), 1);
        let db = dir.path().join(DB);
        let original = dir.path().join("old-db");
        fs::rename(&db, &original).unwrap();
        fs::copy(&original, &db).unwrap();
        assert!(study.claim_ready(1, &BTreeMap::new()).is_err());
        assert!(study.add_task(spec("Cannot mutate", &[])).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn linked_control_files_are_refused() {
        use std::os::unix::fs::symlink;
        let (dir, study) = setup();
        drop(study);
        let original = dir.path().join(DB);
        let moved = dir.path().join("preserved.sqlite3");
        fs::rename(&original, &moved).unwrap();
        symlink(&moved, &original).unwrap();
        assert!(StudyStore::open(dir.path()).is_err());
        fs::remove_file(&original).unwrap();
        fs::hard_link(&moved, &original).unwrap();
        assert!(StudyStore::open(dir.path()).is_err());
        assert!(moved.exists());
    }
}
