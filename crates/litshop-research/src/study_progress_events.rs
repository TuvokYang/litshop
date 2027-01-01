//! Actual scheduler transitions from the same hash-verified progress replay.
//! No prompt, output, path, arbitrary tool payload, inferred Agent or A2A.
use super::*;
use serde::Serialize;
use std::collections::VecDeque;
const RETAINED:usize=4096;
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize)]
#[serde(rename_all="snake_case")]
pub enum ProgressEventKind{
    TaskAdded,TaskDelegated,TaskAssigned,TaskClaimed,TaskRunning,
    TaskFinished,TaskCancelRequested,TaskInvalidated,TaskRetried,TaskRecovered,
    TodoAdded,TodoStatus,TodoRenamed,Lifecycle,
    CoordinatorReserved,CoordinatorActivated,CoordinatorTitle,CoordinatorSummary,
    CoordinatorTodoAdded,CoordinatorTodoStatus,CoordinatorDelegated,CoordinatorClosed,CoordinatorRecovered,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ProgressEvent {
    pub sequence:u64,
    pub time_ms:u64,
    pub kind:ProgressEventKind,
    pub task_id:String,
    pub attempt_id:Option<String>,
    /// Only an actual scheduler Delegate parent. Not a communication or
    /// model-tool receipt; no claim that another Agent sent a message.
    pub parent_task_id:Option<String>,
    pub parent_attempt_id:Option<String>,
    pub todo_id:Option<String>,
    pub task_status:Option<TaskStatus>,
    pub todo_status:Option<TodoStatus>,
    /// Actual distinct project main conversation, never a dummy child task.
    pub coordinator_conversation_id:Option<String>,
    /// Actual child creation by the main coordinator, not A2A communication.
    pub child_task_id:Option<String>,
    /// Only a main TODO status commit: explicit owner vs accepted actor control.
    pub coordinator_owner:Option<bool>,
}
#[derive(Default)]
pub(super) struct EventCapture{
    rows:VecDeque<ProgressEvent>,
    discarded_through:u64,
    coordinator_id:Option<String>,
}
impl EventCapture {
    pub(super) fn observe(&mut self, action:&Action,sequence:u64,time_ms:u64)->Result<()>{
        use ProgressEventKind as K;
        // No contents from owner messages, task prompts, output, notes,
        // reasons, titles, paths, or lifecycle report bodies.
        if let Action::Coordinator{operation}=action{
            return self.observe_coordinator(operation,sequence,time_ms)
        }
        let Some(task)=action.parts().0 else{return Ok(())};
        let mut row=ProgressEvent{sequence,time_ms,kind:K::TaskAdded,task_id:task.into(),attempt_id:None,
            parent_task_id:None,parent_attempt_id:None,todo_id:None,task_status:None,todo_status:None,coordinator_conversation_id:None,child_task_id:None,coordinator_owner:None};
        row.kind=match action{
            Action::PromptGraphPin{..}|Action::GraphProposal{..}=>return Ok(()),
            Action::Add{..}=>{row.task_status=Some(TaskStatus::Pending);K::TaskAdded},
            Action::Delegate{spec,parent_run,..}=>{
                row.parent_task_id=Some(spec.parent_id.clone().context("Verified delegate parent missing")?);
                row.parent_attempt_id=Some(parent_run.clone());row.task_status=Some(TaskStatus::Pending);K::TaskDelegated
            },
            Action::Assign{..}=>K::TaskAssigned,
            Action::Claim{run,..}=>{row.attempt_id=Some(run.clone());row.task_status=Some(TaskStatus::Claimed);K::TaskClaimed},
            Action::Running{run,..}=>{row.attempt_id=Some(run.clone());row.task_status=Some(TaskStatus::Running);K::TaskRunning},
            Action::Finish{run,status,..}=>{row.attempt_id=Some(run.clone());row.task_status=Some(*status);K::TaskFinished},
            // Cancel action may be a pending cancellation request for a
            // running attempt. Do NOT infer terminal Cancelled here.
            Action::Cancel{..}=>K::TaskCancelRequested,
            Action::Invalidate{..}=>{row.task_status=Some(TaskStatus::Invalidated);K::TaskInvalidated},
            Action::Retry{..}=>{row.task_status=Some(TaskStatus::Pending);K::TaskRetried},
            Action::Recover{run,..}=>{row.attempt_id=Some(run.clone());row.task_status=Some(TaskStatus::Interrupted);K::TaskRecovered},
            Action::TodoAdd{id,run,..}=>{row.todo_id=Some(id.clone());row.attempt_id=run.clone();row.todo_status=Some(TodoStatus::Pending);K::TodoAdded},
            Action::TodoStatus{id,run,status,..}=>{row.todo_id=Some(id.clone());row.attempt_id=run.clone();row.todo_status=Some(*status);K::TodoStatus},
            Action::TodoRename{id,run,..}=>{row.todo_id=Some(id.clone());row.attempt_id=run.clone();K::TodoRenamed},
            Action::Lifecycle{run,..}=>{row.attempt_id=Some(run.clone());K::Lifecycle},
            _=>return Ok(()),
        };
        self.push(row);Ok(())
    }
    fn observe_coordinator(&mut self,op:&coordinator::CoordinatorEvent,sequence:u64,time_ms:u64)->Result<()>{
        use coordinator::CoordinatorEvent as C;
        use ProgressEventKind as K;
        // Canonical replay has already validated this event against the exact
        // unique main identity and reviewed turn. Never parse a title/message
        // to infer identity. Reserve is the only creation of this main ID.
        if let C::Reserve{conversation,..}=op{
            ensure!(self.coordinator_id.as_ref().is_none_or(|id|id==conversation),"Coordinator identity changed during replay");
            self.coordinator_id=Some(conversation.clone());
        }
        let id=self.coordinator_id.clone().context("Coordinator event missing canonical reservation")?;
        let mut row=ProgressEvent{sequence,time_ms,kind:K::CoordinatorReserved,task_id:String::new(),attempt_id:None,
            parent_task_id:None,parent_attempt_id:None,todo_id:None,task_status:None,todo_status:None,
            coordinator_conversation_id:Some(id),child_task_id:None,coordinator_owner:None};
        row.kind=match op{
            C::Reserve{..}=>K::CoordinatorReserved,
            C::Activate{..}=>K::CoordinatorActivated,
            C::Title{..}=>K::CoordinatorTitle,
            C::Summary{..}=>K::CoordinatorSummary,
            C::TodoAdd{id,..}=>{row.todo_id=Some(id.clone());row.todo_status=Some(TodoStatus::Pending);K::CoordinatorTodoAdded}
            C::TodoStatus{id,status,source,..}=>{row.todo_id=Some(id.clone());row.todo_status=Some(*status);row.coordinator_owner=Some(source.is_none());K::CoordinatorTodoStatus}
            C::Delegate{id,..}=>{row.child_task_id=Some(id.clone());K::CoordinatorDelegated}
            // The full proposal is retained in the owner-only coordinator journal.
            // The generic progress projection has no proposal capability.
            C::ProposeResult{..}|C::ResidentVerifier{..}|C::RebindResidentReservation{..}=>return Ok(()), // owner-only journal; never fake a new delegation
            C::Close{..}=>K::CoordinatorClosed,
            C::Recover{..}=>K::CoordinatorRecovered,
        };
        self.push(row);Ok(())
    }
    fn push(&mut self,row:ProgressEvent){
        if self.rows.len()==RETAINED {
            self.discarded_through=self.rows.pop_front().expect("full capture").sequence;
        }
        self.rows.push_back(row);
    }
    pub(super) fn finish(self)->(Vec<ProgressEvent>,u64){
        (self.rows.into_iter().collect(),self.discarded_through)
    }
}
