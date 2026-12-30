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
}
#[derive(Default)]
pub(super) struct EventCapture{
    rows:VecDeque<ProgressEvent>,
    discarded_through:u64,
}
impl EventCapture {
    pub(super) fn observe(&mut self, action:&Action,sequence:u64,time_ms:u64)->Result<()>{
        use ProgressEventKind as K;
        // No contents from owner messages, task prompts, output, notes,
        // reasons, titles, paths, or lifecycle report bodies.
        let Some(task)=action.parts().0 else{return Ok(())};
        let mut row=ProgressEvent{sequence,time_ms,kind:K::TaskAdded,task_id:task.into(),attempt_id:None,
            parent_task_id:None,parent_attempt_id:None,todo_id:None,task_status:None,todo_status:None};
        row.kind=match action{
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
        if self.rows.len()==RETAINED {
            self.discarded_through=self.rows.pop_front().expect("full capture").sequence;
        }
        self.rows.push_back(row);Ok(())
    }
    pub(super) fn finish(self)->(Vec<ProgressEvent>,u64){
        (self.rows.into_iter().collect(),self.discarded_through)
    }
}
