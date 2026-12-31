//! Narrow contract for temporary ordinary-chat subagent calls. No study
//! scheduler, profile ID, executable path, credentials or implicit permissions.
use anyhow::{ensure,Result};
use serde::{Deserialize,Serialize};
use serde_json::Value;
use uuid::Uuid;
pub const TOOL:&str="run_subagent";
pub const MAX_INSTRUCTION:usize=16*1024;
pub const MAX_REPORT:usize=32*1024;
#[derive(Debug,Clone,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubagentCall{pub candidate_id:Uuid,pub instruction:String}
pub fn parse(value:&Value)->Result<SubagentCall>{
    let call:SubagentCall=serde_json::from_value(value.clone())?;
    ensure!(!call.candidate_id.is_nil()&&!call.instruction.trim().is_empty()&&call.instruction.len()<=MAX_INSTRUCTION&&!call.instruction.contains('\0'),"Invalid subagent request");
    ensure!(value["candidate_id"].as_str()==Some(call.candidate_id.hyphenated().to_string().as_str()),"Invalid subagent candidate identity");
    Ok(call)
}
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum SubagentStatus{Completed,Rejected,Failed,TimedOut,Cancelled,Unavailable}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubagentResult{
    pub chat_id:Uuid,pub candidate_id:Uuid,pub invocation_id:Uuid,pub status:SubagentStatus,
    pub report:Option<String>,pub elapsed_ms:u64,pub worker_reaped:bool,
}
pub fn validate_result(args:&Value,value:&Value,chat_id:&str)->Result<()>{
    let call=parse(args)?;
    let result:SubagentResult=serde_json::from_value(value.clone())?;
    ensure!(!result.chat_id.is_nil()&&result.chat_id.to_string()==chat_id&&call.candidate_id==result.candidate_id&&!result.invocation_id.is_nil(),
        "Invalid subagent receipt identity");
    ensure!(result.elapsed_ms<=600_000,"Invalid subagent duration");
    ensure!(match result.status{SubagentStatus::Completed=>result.report.as_ref().is_some_and(|s|!s.trim().is_empty()&&s.len()<=MAX_REPORT&&!s.contains('\0')), _=>result.report.is_none()},"Invalid subagent report");
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_arguments_and_terminal_receipt(){
        let chat=Uuid::new_v4();let candidate=Uuid::new_v4();
        let args=json!({"candidate_id":candidate,"instruction":"Review this claim"});
        let mut result=json!({"chat_id":chat,"candidate_id":candidate,"invocation_id":Uuid::new_v4(),"status":"completed","report":"Findings","elapsed_ms":30,"worker_reaped":true});
        assert!(validate_result(&args,&result,&chat.to_string()).is_ok());
        assert!(validate_result(&args,&result,&Uuid::new_v4().to_string()).is_err());
        result["status"]=json!("failed");assert!(validate_result(&args,&result,&chat.to_string()).is_err());
        assert!(parse(&json!({"candidate_id":candidate,"instruction":"x","cwd":"/tmp"})).is_err());
    }
}
