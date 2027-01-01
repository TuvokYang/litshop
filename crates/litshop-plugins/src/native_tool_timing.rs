//! Bounded observation of actual native dispatch callbacks, never provider
//! labels, raw argument/result data or permission. A start means local native
//! admission, and end is the observed return/denial boundary (including any
//! owner approval or transport delay), not a provider-inferred runtime.
use crate::{acp::{AcpEvent,NativeResearchPhase},lifecycle_wire::{self,CompletionReport,LifecycleCall}};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use anyhow::{ensure,Result};
const MAX_NATIVE_TIMINGS:usize=256; // matches actual AcpClient native call budget
#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum NativeToolTimingOutcome{Unresolved,Returned,Failed,Denied,Uncertain}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeToolTiming{
    /// Scoped digest of the native call identity. Neither raw provider IDs nor
    /// arbitrary labels are persisted, even if syntactically harmless.
    pub call_sha256:String,pub name:String,
    pub started_at_unix_ms:u64,pub ended_at_unix_ms:Option<u64>,pub elapsed_ms:Option<u64>,
    pub outcome:NativeToolTimingOutcome,
    /// Only accepted NativeLifecycleReport same exact call, after Returned.
    /// Match independently verified actual lifecycle journal, never just text.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub complete_report_sha256:Option<String>,
}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeToolTimings{pub calls:Vec<NativeToolTiming>,pub incomplete:bool}
fn name_known(name:&str)->bool{
    crate::agent_profiles::known_research_tool(name)||name==lifecycle_wire::TASK_DESCRIPTOR||matches!(name,
        "read_coordinator_progress"|"set_coordinator_title"|"report_coordinator_progress"|"add_coordinator_todo"|"set_coordinator_todo"|"list_task_reclaims"|"decide_task_reclaim"|"inspect_prompt_graph"|"propose_prompt_graph")
}
fn valid_id(id:&str)->bool{!id.is_empty()&&id.len()<=64&&id.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))}
fn valid_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
/// Typed, canonical report content digest; no report body or raw arguments in
/// timing receipt. It is insufficient on its own to identify a scheduler event.
pub fn complete_report_sha256(report:&CompletionReport)->Result<String>{Ok(format!("{:x}",Sha256::digest(serde_json::to_vec(report)?)))}
fn call_hash(receipt_id:&str,id:&str)->String{
    let mut hash=Sha256::new();hash.update(b"litshop-native-observation-v1\0");hash.update(receipt_id.as_bytes());hash.update(b"\0");hash.update(id.as_bytes());format!("{:x}",hash.finalize())
}
struct Observation{row:NativeToolTiming,start_offset:u64}
#[derive(Default)]
pub(crate) struct NativeTimingAccumulator{
    /// None tombstones an event first seen at terminal, or disallowed label.
    /// A later/replayed Running cannot manufacture its missing start.
    entries:BTreeMap<String,Option<Observation>>,incomplete:bool,
}
impl NativeTimingAccumulator{
    pub(crate) fn observe(&mut self,receipt_id:&str,event:&AcpEvent,wall:u64,offset:u64){
        let id=match event{AcpEvent::NativeResearchTool{call_id,..}|AcpEvent::NativeResearchReceipt{call_id,..}|AcpEvent::NativeLifecycleReport{call_id,..}=>call_id,_=>return};
        if !valid_id(id){self.incomplete=true;return}
        let key=call_hash(receipt_id,id);
        if !self.entries.contains_key(&key){
            if self.entries.len()>=MAX_NATIVE_TIMINGS{self.incomplete=true;return}
            let entry=match event{
                AcpEvent::NativeResearchTool{name,phase:NativeResearchPhase::Running,..} if name_known(name)&&wall>0=>Some(Observation{row:NativeToolTiming{call_sha256:key.clone(),name:name.clone(),started_at_unix_ms:wall,ended_at_unix_ms:None,elapsed_ms:None,outcome:NativeToolTimingOutcome::Unresolved,complete_report_sha256:None},start_offset:offset}),
                _=>{self.incomplete=true;None},
            };
            self.entries.insert(key,entry);return
        }
        let Some(Some(seen))=self.entries.get_mut(&key)else{return};
        let row=&mut seen.row;
        use NativeToolTimingOutcome as O;
        match event{
            AcpEvent::NativeResearchTool{name,phase,..}=>{
                if row.name!=*name{self.incomplete=true;row.outcome=O::Uncertain;row.complete_report_sha256=None;return}
                let outcome=match phase{NativeResearchPhase::Running=>return,NativeResearchPhase::Returned=>O::Returned,NativeResearchPhase::Denied=>O::Denied,NativeResearchPhase::DeniedOrUncertain=>O::Uncertain};
                if row.ended_at_unix_ms.is_some(){
                    // The first observed terminal timestamp is retained; a
                    // conflicting later terminal is NOT a second invocation.
                    if row.outcome!=outcome&&!(row.outcome==O::Failed&&outcome==O::Returned){row.outcome=O::Uncertain;row.complete_report_sha256=None;self.incomplete=true;}
                    return
                }
                if wall<row.started_at_unix_ms||offset<seen.start_offset{
                    // Clock discontinuity: keep only the real start, never a
                    // fabricated end or negative elapsed; do not poison turn.
                    row.outcome=O::Uncertain;self.incomplete=true;return
                }
                row.ended_at_unix_ms=Some(wall);row.elapsed_ms=Some(offset-seen.start_offset);
                if row.outcome!=O::Uncertain{row.outcome=outcome;}
            },
            AcpEvent::NativeResearchReceipt{receipt,..} if receipt.tool_reported_error=>{
                if row.outcome==O::Returned{row.outcome=O::Failed;row.complete_report_sha256=None;}
            },
            AcpEvent::NativeLifecycleReport{name,arguments,..} if name=="complete"=>{
                if row.name!="complete"||row.outcome!=O::Returned||row.ended_at_unix_ms.is_none(){self.incomplete=true;return}
                let Ok(LifecycleCall::Complete(report))=lifecycle_wire::parse(name,arguments)else{row.outcome=O::Uncertain;row.complete_report_sha256=None;self.incomplete=true;return};
                let Ok(digest)=complete_report_sha256(&report)else{self.incomplete=true;return};
                if row.complete_report_sha256.as_ref().is_some_and(|prior|prior!=&digest){row.outcome=O::Uncertain;row.complete_report_sha256=None;self.incomplete=true;}
                else{row.complete_report_sha256=Some(digest);}
            },
            _=>{},
        }
    }
    pub(crate) fn finish(self,turn_start:u64,turn_end:u64,turn_elapsed:u64)->NativeToolTimings{
        let mut out=NativeToolTimings{calls:vec![],incomplete:self.incomplete};
        for observed in self.entries.into_values().flatten(){
            let row=observed.row;
            // Wall clock can change during one turn. Discard only ambiguous
            // timing metadata, not the existing aggregate turn receipt.
            if row.started_at_unix_ms<turn_start||row.started_at_unix_ms>turn_end||row.ended_at_unix_ms.is_some_and(|t|t>turn_end)||row.elapsed_ms.is_some_and(|t|t>turn_elapsed){out.incomplete=true;continue}
            out.calls.push(row);
        }
        out.calls.sort_by(|a,b|a.started_at_unix_ms.cmp(&b.started_at_unix_ms).then(a.call_sha256.cmp(&b.call_sha256)));out
    }
}
impl NativeToolTimings{
    pub(crate) fn validate(&self,turn_start:u64,turn_end:u64,turn_elapsed:u64,native_started:u64)->Result<()>{
        use NativeToolTimingOutcome as O;
        ensure!(self.calls.len()<=MAX_NATIVE_TIMINGS&&self.calls.len() as u64<=native_started
            &&(self.incomplete||self.calls.len() as u64==native_started),"Native timing budget or aggregate mismatch");
        let mut ids=BTreeSet::new();
        for c in &self.calls{
            ensure!(valid_sha(&c.call_sha256)&&ids.insert(&c.call_sha256)&&name_known(&c.name)&&c.started_at_unix_ms>0&&c.started_at_unix_ms>=turn_start&&c.started_at_unix_ms<=turn_end
                &&c.ended_at_unix_ms.is_none_or(|t|t>=c.started_at_unix_ms&&t<=turn_end)&&c.ended_at_unix_ms.is_some()==c.elapsed_ms.is_some()&&c.elapsed_ms.is_none_or(|d|d<=turn_elapsed)
                &&match c.outcome{O::Unresolved=>c.ended_at_unix_ms.is_none(),O::Uncertain=>true,_=>c.ended_at_unix_ms.is_some()}
                &&c.complete_report_sha256.as_deref().is_none_or(|d|valid_sha(d)&&c.name=="complete"&&c.outcome==O::Returned&&c.ended_at_unix_ms.is_some()),"Invalid native timing receipt");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests{
    use super::*;use serde_json::json;
    const TURN:&str="fixture-turn-identity";
    fn tool(id:&str,name:&str,phase:NativeResearchPhase)->AcpEvent{AcpEvent::NativeResearchTool{call_id:id.into(),name:name.into(),phase}}
    fn report(id:&str,text:&str)->AcpEvent{AcpEvent::NativeLifecycleReport{call_id:id.into(),name:"complete".into(),arguments:json!({"outcome":"completed","report":text,"checklist":[],"dependencies":[]})}}
    #[test]
    fn actual_native_transitions_pin_first_time_and_exact_completion_hash(){
        let mut a=NativeTimingAccumulator::default();use NativeResearchPhase::*;
        a.observe(TURN,&tool("raw-id","complete",Running),1001,2);
        a.observe(TURN,&tool("raw-id","complete",Running),1003,4);
        a.observe(TURN,&tool("raw-id","complete",Returned),1010,11);
        a.observe(TURN,&tool("raw-id","complete",Returned),1020,21);
        a.observe(TURN,&report("raw-id","private exact report"),1021,22);
        a.observe(TURN,&report("raw-id","private exact report"),1022,23);
        let out=a.finish(1000,1030,30);assert!(!out.incomplete);assert_eq!(out.calls.len(),1);let c=&out.calls[0];
        assert_eq!((c.started_at_unix_ms,c.ended_at_unix_ms,c.elapsed_ms),(1001,Some(1010),Some(9)));assert_eq!(c.outcome,NativeToolTimingOutcome::Returned);
        let AcpEvent::NativeLifecycleReport{arguments,..}=report("raw-id","private exact report")else{unreachable!()};let LifecycleCall::Complete(typed)=lifecycle_wire::parse("complete",&arguments).unwrap()else{unreachable!()};
        assert_eq!(c.complete_report_sha256.as_deref(),Some(complete_report_sha256(&typed).unwrap().as_str()));
        let bytes=serde_json::to_string(&out).unwrap();assert!(!bytes.contains("raw-id")&&!bytes.contains("private exact report"));assert_ne!(c.call_sha256,call_hash("other-turn","raw-id"));out.validate(1000,1030,30,1).unwrap();
    }
    #[test]
    fn omitted_start_unknown_name_and_provider_labels_never_invent_timing(){
        let mut a=NativeTimingAccumulator::default();use NativeResearchPhase::*;
        a.observe(TURN,&tool("missing","search_library",Returned),1001,1);
        a.observe(TURN,&tool("missing","search_library",Running),1002,2);
        a.observe(TURN,&tool("missing","search_library",Returned),1003,3);
        a.observe(TURN,&tool("private","sk-looks-like-a-label",Running),1004,4);
        a.observe(TURN,&AcpEvent::ToolStatus{id:"provider-private".into(),title:"secret-label".into(),status:"completed".into(),tool_kind:"random".into()},1005,5);
        a.observe(TURN,&tool("live","search_library",Running),1006,6);
        let out=a.finish(1000,1010,10);assert!(out.incomplete);assert_eq!(out.calls.len(),1);assert_eq!(out.calls[0].name,"search_library");assert_eq!(out.calls[0].outcome,NativeToolTimingOutcome::Unresolved);assert!(out.calls[0].ended_at_unix_ms.is_none());out.validate(1000,1010,10,3).unwrap();
    }
    #[test]
    fn conflicting_terminal_or_complete_reports_never_correlate_or_inflate(){
        let mut a=NativeTimingAccumulator::default();use NativeResearchPhase::*;
        a.observe(TURN,&tool("a","complete",Running),1001,1);a.observe(TURN,&tool("a","complete",Returned),1002,2);a.observe(TURN,&report("a","first report"),1003,3);a.observe(TURN,&report("a","different report"),1004,4);a.observe(TURN,&tool("a","complete",Denied),1005,5);
        let out=a.finish(1000,1010,10);assert_eq!(out.calls.len(),1);assert!(out.incomplete);assert_eq!(out.calls[0].outcome,NativeToolTimingOutcome::Uncertain);assert_eq!(out.calls[0].ended_at_unix_ms,Some(1002));assert!(out.calls[0].complete_report_sha256.is_none());
    }
    #[test]
    fn clock_discontinuity_and_limit_fail_closed_without_losing_aggregate_turn(){
        let mut a=NativeTimingAccumulator::default();use NativeResearchPhase::*;
        a.observe(TURN,&tool("clock","complete",Running),1009,1);a.observe(TURN,&tool("clock","complete",Returned),1000,2);
        for i in 0..MAX_NATIVE_TIMINGS{a.observe(TURN,&tool(&format!("fixture-{i}"),"search_library",Running),1001,1);}
        let out=a.finish(1000,1005,10);assert!(out.incomplete);assert_eq!(out.calls.len(),MAX_NATIVE_TIMINGS-1);out.validate(1000,1005,10,MAX_NATIVE_TIMINGS as u64).unwrap();
        let mut bad=out.clone();bad.calls[0].name="private/path".into();assert!(bad.validate(1000,1005,10,MAX_NATIVE_TIMINGS as u64).is_err());
    }
}
