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
    native_tool_timing::{NativeToolTimingOutcome,NativeToolTimings,complete_report_sha256},
};
use serde::Serialize;

/// Exact scheduler completion report, independent of provider final text.
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct TaskCompletionReceipt{
    pub tool_name:String,pub task_id:String,pub attempt_id:String,pub claim_revision:u64,
    pub journal_sequence:u64,pub committed_ms:u64,
    pub report:litshop_plugins::lifecycle_wire::CompletionReport,
    pub duplicate_assistant_epoch:Option<String>,pub duplicate_assistant_turn:Option<u64>,
    pub actual_timing:Option<TaskCompletionTiming>,
}
/// Actual native invocation timing. Journal commit time is independent and
/// cannot stand in for either boundary or the measured monotonic elapsed.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct TaskCompletionTiming{
    pub session_epoch:String,pub turn:u64,pub call_sha256:String,
    pub started_ms:u64,pub ended_ms:u64,pub elapsed_ms:u64,
}
// A single exact typed completion digest among complete native observation
// coverage. Missing, ambiguous, conflicting or unresolved observations can
// never supply an observed completion timestamp.
struct CompletionTimingMatch{digest:String,candidate:Option<TaskCompletionTiming>,uncertain:bool}
impl CompletionTimingMatch{
    fn observe(&mut self,epoch:&str,turn:u64,timings:Option<&NativeToolTimings>){
        let Some(timings)=timings.filter(|t|!t.incomplete)else{self.uncertain=true;return};
        for call in &timings.calls{
            if call.name!="complete"{continue}
            match call.outcome{
                NativeToolTimingOutcome::Returned=>{
                    let Some(digest)=call.complete_report_sha256.as_ref()else{self.uncertain=true;continue};
                    if digest!=&self.digest{continue}
                    let (Some(end),Some(elapsed))=(call.ended_at_unix_ms,call.elapsed_ms)else{self.uncertain=true;continue};
                    if self.candidate.is_some()||end<call.started_at_unix_ms||call.started_at_unix_ms==0{self.uncertain=true;continue}
                    self.candidate=Some(TaskCompletionTiming{session_epoch:epoch.into(),turn,call_sha256:call.call_sha256.clone(),
                        started_ms:call.started_at_unix_ms,ended_ms:end,elapsed_ms:elapsed});
                },
                NativeToolTimingOutcome::Uncertain|NativeToolTimingOutcome::Unresolved=>self.uncertain=true,
                NativeToolTimingOutcome::Failed|NativeToolTimingOutcome::Denied=>{},
            }
        }
    }
    fn finish(self)->Option<TaskCompletionTiming>{if self.uncertain{None}else{self.candidate}}
}
#[derive(Clone,Debug,PartialEq,Serialize)]
pub struct TaskHistoryPage{
    pub task_id:String,pub attempt_id:String,pub claim_revision:u64,
    pub availability:ArchiveAvailability,pub total_turns:usize,
    pub session_epoch:Option<String>,pub chunks:Vec<HistoryChunk>,pub next:Option<HistoryCursor>,
    pub completion:Option<TaskCompletionReceipt>,
}
pub(crate) struct TaskHistory{
    attempt:ProgressAttempt,project_id:String,generation:u64,
    store:Option<TurnTranscriptStore>,telemetry:Option<TurnTelemetryStore>,
    availability:ArchiveAvailability,epoch:Option<String>,index:Vec<FrozenTranscriptTurn>,
    completion:Option<TaskCompletionReceipt>,
}
impl TaskHistory{
    pub(crate) fn new(project:&str,generation:u64,attempt:ProgressAttempt,
        archives:Result<(Option<TurnTelemetryStore>,Option<TurnTranscriptStore>)>,completion:Option<TaskCompletionReceipt>)->Self{
        let (telemetry,store,availability)=match archives{
            Ok((Some(t),Some(s)))=>(Some(t),Some(s),ArchiveAvailability::Available),
            Ok((_,_))=>(None,None,ArchiveAvailability::Missing),
            Err(_)=>(None,None,ArchiveAvailability::Unavailable),
        };
        let mut this=Self{attempt,project_id:project.into(),generation,store,telemetry,availability,epoch:None,index:vec![],completion};
        if this.availability==ArchiveAvailability::Available{
            if this.freeze().is_err(){this.availability=ArchiveAvailability::Unavailable;this.epoch=None;this.index.clear();}
            else if this.index.is_empty(){this.availability=ArchiveAvailability::Missing;this.epoch=None;}
            else if let Some((epoch,turn))=this.duplicate_completion_turn().ok().flatten(){
                if let Some(receipt)=this.completion.as_mut(){receipt.duplicate_assistant_epoch=Some(epoch);receipt.duplicate_assistant_turn=Some(turn);}
            }
        }
        this
    }
    pub(crate) fn key(&self)->(&str,&str,u64){(&self.attempt.task_id,&self.attempt.attempt_id,self.attempt.claim_revision)}
    // Equality of complete visible content, not an assertion about a tool
    // call's physical start/end. Only one verified turn avoids ambiguity
    // across multiple historical replies containing the same text.
    fn duplicate_completion_turn(&self)->Result<Option<(String,u64)>>{
        let Some(completion)=self.completion.as_ref() else{return Ok(None)};
        let [frozen]=self.index.as_slice() else{return Ok(None)};
        let r=self.store.as_ref().context("Missing child archive")?.read_frozen_turn(frozen)?;
        self.verified_receipt(&r,frozen)?;
        let terminal=r.terminal.as_ref().context("Missing child terminal")?;
        Ok((!terminal.truncated&&terminal.assistant_text.as_bytes()==completion.report.report.as_bytes()).then(||(frozen.epoch.clone(),frozen.turn)))
    }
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
        let mut timing=self.completion.as_ref().map(|c|complete_report_sha256(&c.report)
            .map(|digest|CompletionTimingMatch{digest,candidate:None,uncertain:false})).transpose()?;
        for frozen in &index{
            let r=store.read_frozen_turn(frozen)?;
            let receipt=self.verified_receipt(&r,frozen)?;
            ensure!(expected.get(&frozen.turn)==Some(&receipt.id),"Child telemetry receipt set differs");
            if let Some(m)=timing.as_mut(){m.observe(&frozen.epoch,frozen.turn,receipt.native_tool_timing.as_ref())}
        }
        if let Some(c)=self.completion.as_mut(){c.actual_timing=timing.and_then(CompletionTimingMatch::finish);}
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
            availability:self.availability,total_turns:0,session_epoch:self.epoch.clone(),chunks:vec![],next:None,
            completion:cursor.is_none().then(||self.completion.clone()).flatten()};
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

#[cfg(test)]
mod completion_timing_tests{
    use super::*;use litshop_plugins::native_tool_timing::NativeToolTiming;
    fn match_report()->CompletionTimingMatch{CompletionTimingMatch{digest:"a".repeat(64),candidate:None,uncertain:false}}
    fn observed()->NativeToolTimings{NativeToolTimings{incomplete:false,calls:vec![NativeToolTiming{
        call_sha256:"b".repeat(64),name:"complete".into(),started_at_unix_ms:100,ended_at_unix_ms:Some(105),elapsed_ms:Some(8),
        outcome:NativeToolTimingOutcome::Returned,complete_report_sha256:Some("a".repeat(64))}]}}
    #[test]
    fn actual_completion_timing_requires_complete_unique_digest_coverage(){
        let mut m=match_report();let t=observed();m.observe("actor",7,Some(&t));let result=m.finish().unwrap();
        assert_eq!((result.turn,result.started_ms,result.ended_ms,result.elapsed_ms),(7,100,105,8));
        let mut m=match_report();m.observe("actor",7,Some(&t));m.observe("actor",8,Some(&t));assert!(m.finish().is_none());
        let mut m=match_report();m.observe("actor",7,Some(&t));m.observe("actor",8,None);assert!(m.finish().is_none());
        let mut m=match_report();let mut incomplete=t.clone();incomplete.incomplete=true;m.observe("actor",7,Some(&incomplete));assert!(m.finish().is_none());
        let mut m=match_report();let mut different=t.clone();different.calls[0].complete_report_sha256=Some("c".repeat(64));m.observe("actor",7,Some(&different));assert!(m.finish().is_none());
        let mut m=match_report();let mut uncertain=t.clone();uncertain.calls[0].outcome=NativeToolTimingOutcome::Uncertain;uncertain.calls[0].complete_report_sha256=None;
        m.observe("actor",7,Some(&t));m.observe("actor",8,Some(&uncertain));assert!(m.finish().is_none());
    }
}
