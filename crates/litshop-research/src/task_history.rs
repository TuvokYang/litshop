//! Exact completed child attempt history. No live model loop, arbitrary path
//! or inference from a task title. Older journals without a proven actor
//! epoch can be read only when immutable telemetry gives one unambiguous
//! exact run/profile lifetime, and every archived terminal cross-checks it.
use crate::{
    coordinator_history::{HistoryChunk,HistoryCursor,HistoryOrigin,HistoryTelemetry,MAX_CHUNK,MAX_HISTORY_PAGE},
    research_progress_service::ArchiveAvailability,
    study_scheduler::{ProgressAttempt,AttemptAgentReceipt,TaskStatus},
};
use anyhow::{Context,Result,ensure};
use litshop_plugins::{
    turn_transcript::{FrozenTranscriptTurn,TranscriptRecord,TurnTranscriptStore},
    turn_telemetry::{TurnTelemetryStore,TurnTelemetryRecord},
};
use serde::Serialize;

#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct TaskHistoryPage{
    pub task_id:String,pub attempt_id:String,pub claim_revision:u64,
    pub availability:ArchiveAvailability,pub total_turns:usize,
    pub session_epoch:Option<String>,pub chunks:Vec<HistoryChunk>,pub next:Option<HistoryCursor>,
}
pub(crate) struct TaskHistory{
    attempt:ProgressAttempt,project_id:String,generation:u64,
    store:Option<TurnTranscriptStore>,telemetry:Option<TurnTelemetryStore>,
    availability:ArchiveAvailability,epoch:Option<String>,index:Vec<FrozenTranscriptTurn>,
}
impl TaskHistory{
    pub(crate) fn new(project:&str,generation:u64,attempt:ProgressAttempt,
        archives:Result<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>)->Self{
        let (telemetry,store,availability)=match archives{
            Ok((Some(t),Some(s)))=>(Some(t),Some(s),ArchiveAvailability::Available),
            Ok((_,_))=>(None,None,ArchiveAvailability::Missing),
            Err(_)=>(None,None,ArchiveAvailability::Unavailable),
        };
        let mut this=Self{attempt,project_id:project.into(),generation,store,telemetry,availability,epoch:None,index:vec![]};
        if this.availability==ArchiveAvailability::Available{
            if this.freeze().is_err(){this.availability=ArchiveAvailability::Unavailable;this.epoch=None;this.index.clear();}
            else if this.index.is_empty(){this.availability=ArchiveAvailability::Missing;this.epoch=None;}
        }
        this
    }
    pub(crate) fn key(&self)->(&str,&str,u64){(&self.attempt.task_id,&self.attempt.attempt_id,self.attempt.claim_revision)}
    fn agent(&self)->Result<&AttemptAgentReceipt>{
        let a=self.attempt.agent.as_ref().context("No actual child launch receipt")?;
        let r=a.role.as_ref().context("No exact child project role receipt")?;
        ensure!(r.project_id==self.project_id&&r.project_generation>0&&r.project_generation<=self.generation
            &&r.role!=crate::study_project::StudyAgentRole::Coordinator,"Wrong child role scope");
        Ok(a)
    }
    fn freeze(&mut self)->Result<()>{
        // No inferred live transcript for old scheduler actions which lack a
        // durable Ready/epoch receipt. Verified terminal children only.
        ensure!(matches!(self.attempt.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted)
            &&self.attempt.started_ms.is_some()&&self.attempt.ended_ms.is_some(),"Child attempt terminal actor unavailable");
        let a=self.agent()?;
        let t=self.telemetry.as_ref().context("Missing actual telemetry archive")?;
        let Some((epoch,expected))=t.unique_session_turns(&self.attempt.attempt_id,&a.profile_id,a.profile_revision,&a.executable_sha256)? else{return Ok(())};
        let store=self.store.as_ref().context("Missing actual transcript archive")?;
        let role=a.role.as_ref().unwrap();
        let index=store.freeze_task_attempt_turns(&self.project_id,role.project_generation,&self.attempt.task_id,&self.attempt.attempt_id,&epoch)?;
        // Every observed physical turn in the exact child lifetime was
        // preceded by a visible archive start. A missing whole pair, an
        // orphan terminal, or a missing receipt cannot be called complete
        // history. Control-only future protocols need an explicit distinct
        // durable classification before any receipt could be excluded here.
        ensure!(index.len()==expected.len()&&index.iter().all(|f|expected.contains_key(&f.turn)),
            "Child transcript and telemetry turn sets differ");
        for frozen in &index{
            let r=store.read_frozen_turn(frozen)?;
            let receipt=self.verified_receipt(&r,frozen)?;
            ensure!(expected.get(&frozen.turn)==Some(&receipt.id),"Child telemetry receipt set differs");
        }
        self.epoch=Some(epoch);self.index=index;Ok(())
    }
    fn verified_receipt(&self,r:&TranscriptRecord,frozen:&FrozenTranscriptTurn)->Result<TurnTelemetryRecord>{
        let a=self.agent()?;let role=a.role.as_ref().unwrap();
        let start=&r.start;
        let terminal=r.terminal.as_ref().context("No archived terminal child receipt")?;
        let receipt=self.telemetry.as_ref().context("Missing child telemetry")?.read_exact(terminal.telemetry_id.as_deref().context("No telemetry receipt identity")?,&frozen.epoch,frozen.turn)?;
        ensure!(start.local_id==self.attempt.attempt_id&&start.session_epoch==frozen.epoch&&start.turn==frozen.turn
            &&start.scope.project_id.as_deref()==Some(self.project_id.as_str())&&start.scope.project_revision==Some(role.project_generation)
            &&start.scope.task_id.as_deref()==Some(self.attempt.task_id.as_str())&&start.scope.task_attempt_id.as_deref()==Some(self.attempt.attempt_id.as_str())
            &&start.started_at_unix_ms>=self.attempt.started_ms.unwrap_or(u64::MAX)&&terminal.ended_at_unix_ms<=self.attempt.ended_ms.unwrap_or(0)
            &&receipt.local_session_id==self.attempt.attempt_id&&receipt.profile_id==a.profile_id&&receipt.profile_revision==a.profile_revision
            &&receipt.executable_sha256==a.executable_sha256&&receipt.outcome==terminal.outcome
            &&start.started_at_unix_ms<=receipt.started_at_unix_ms&&receipt.started_at_unix_ms<=receipt.ended_at_unix_ms
            &&receipt.ended_at_unix_ms<=terminal.ended_at_unix_ms,
            "Child transcript, terminal telemetry or attempt fence mismatch");
        Ok(receipt)
    }
    pub(crate) fn page(&self,cursor:Option<HistoryCursor>,limit:usize)->Result<TaskHistoryPage>{
        ensure!((1..=MAX_HISTORY_PAGE).contains(&limit),"Invalid child history page");
        let mut page=TaskHistoryPage{task_id:self.attempt.task_id.clone(),attempt_id:self.attempt.attempt_id.clone(),claim_revision:self.attempt.claim_revision,
            availability:self.availability,total_turns:0,session_epoch:self.epoch.clone(),chunks:vec![],next:None};
        if self.availability!=ArchiveAvailability::Available{ensure!(cursor.is_none(),"Unavailable task history cursor");return Ok(page)}
        let store=self.store.as_ref().context("Missing task archive")?;
        let a=self.agent()?;let generation=a.role.as_ref().unwrap().project_generation;
        page.total_turns=self.index.len();let mut c=cursor.unwrap_or(HistoryCursor{turn_index:0,origin:HistoryOrigin::Human,byte_offset:0});
        ensure!(c.turn_index<self.index.len(),"Invalid task history cursor");
        while page.chunks.len()<limit&&c.turn_index<self.index.len(){
            let frozen=&self.index[c.turn_index];let r=store.read_frozen_turn(frozen)?;
            let receipt=self.verified_receipt(&r,frozen)?;
            let terminal=r.terminal.as_ref().unwrap();
            let text=match c.origin{HistoryOrigin::Human=>r.start.user_text.as_str(),HistoryOrigin::Assistant=>terminal.assistant_text.as_str()};
            ensure!(c.byte_offset<=text.len()&&text.is_char_boundary(c.byte_offset)&&(c.byte_offset<text.len()||text.is_empty()),"Invalid child history byte cursor");
            let mut end=(c.byte_offset+MAX_CHUNK).min(text.len());while !text.is_char_boundary(end){end-=1;}
            let complete=end==text.len();
            let telemetry=if c.origin==HistoryOrigin::Assistant&&c.byte_offset==0{
                let model=receipt.model_calls.first().and_then(|x|x.model.as_ref()).filter(|m|!receipt.model_calls_truncated
                    &&receipt.model_calls.len()==receipt.statistics.observed_model_calls&&receipt.model_calls.iter().all(|x|x.model.as_ref()==Some(*m))).cloned();
                Some(HistoryTelemetry{receipt_id:receipt.id,reported_model:model,statistics:receipt.statistics})
            }else{None};
            // Human wire direction is the visible task instruction: it can
            // originate from the Coordinator or an explicit owner edit.
            // It is NOT an inferred direct user message or another agent.
            page.chunks.push(HistoryChunk{turn_index:c.turn_index,session_epoch:frozen.epoch.clone(),turn:frozen.turn,
                project_generation:generation,profile_name:a.profile_name.clone(),started_ms:r.start.started_at_unix_ms,
                ended_ms:Some(terminal.ended_at_unix_ms),outcome:Some(terminal.outcome),origin:c.origin,byte_offset:c.byte_offset,
                message_complete:complete,text:text[c.byte_offset..end].to_owned(),source_truncated:c.origin==HistoryOrigin::Assistant&&terminal.truncated,telemetry});
            if !complete{c.byte_offset=end}
            else if c.origin==HistoryOrigin::Human{c.origin=HistoryOrigin::Assistant;c.byte_offset=0}
            else{c.turn_index+=1;c.origin=HistoryOrigin::Human;c.byte_offset=0}
        }
        if c.turn_index<self.index.len(){page.next=Some(c)}
        Ok(page)
    }
}
