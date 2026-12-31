//! Closed, shared wire contract for native and XML research lifecycle calls.
//! These calls report progress/intent; none grants tool authority or certifies success.
use anyhow::{ensure,Result};
use serde::{Deserialize,Serialize};
use serde_json::{json,Value};
pub const TOOLS:&[&str]=&["complete","ask_question","phase_report"];
/// Explicitly reviewed scheduled task-only control. Not added to the legacy
/// default lifecycle catalog; ordinary chats never inherit this tool.
pub const TASK_DESCRIPTOR:&str="task_descriptor";
pub fn is_tool(name:&str)->bool{TOOLS.contains(&name)||name==TASK_DESCRIPTOR}
pub fn allowed_keys(name:&str)->Option<&'static [&'static str]>{match name{
    "complete"=>Some(&["outcome","report","checklist","dependencies"]),
    "ask_question"=>Some(&["question","options"]),
    "phase_report"=>Some(&["phase","report"]), TASK_DESCRIPTOR=>Some(&["title","summary"]), _=>None,
}}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct CheckItem{pub item:String,pub done:bool}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Dependency{pub id:String,pub resolved:bool}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct CompletionReport{pub outcome:CompletionOutcome,pub report:String,pub checklist:Vec<CheckItem>,pub dependencies:Vec<Dependency>}
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub enum CompletionOutcome{Completed,Failed,Blocked}
impl CompletionReport{pub fn claimed_ready(&self)->bool{self.outcome==CompletionOutcome::Completed&&self.checklist.iter().all(|i|i.done)&&self.dependencies.iter().all(|d|d.resolved)}}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption{pub id:String,pub label:String}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct QuestionRequest{pub question:String,pub options:Vec<QuestionOption>}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct PhaseReport{pub phase:String,pub report:String}
/// Only the owner callback can construct an answer. A refusal is `None`, not a fabricated selection.
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum OwnerAnswer{Option{id:String},Text{text:String}}
impl OwnerAnswer{pub fn validate(&self,q:&QuestionRequest)->Result<()>{match self{
    Self::Option{id}=>ensure!(q.options.iter().any(|o|&o.id==id),"unknown question option"),
    Self::Text{text}=>ensure!(valid_text(text,4096),"invalid owner answer"),
} Ok(())}}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDescriptor{pub title:String,pub summary:String}
impl TaskDescriptor{
    pub fn validate(&self)->Result<()>{
        let valid=|s:&str,max:usize|!s.is_empty()&&s.trim()==s&&s.chars().count()<=max&&!s.chars().any(char::is_control);
        ensure!(valid(&self.title,16)&&valid(&self.summary,128),"Invalid task descriptor title or summary");
        Ok(())
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum LifecycleCall{Complete(CompletionReport),Ask(QuestionRequest),Phase(PhaseReport),Descriptor(TaskDescriptor)}
fn valid_text(s:&str,max:usize)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t'))}
fn ident(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'_'|b'-'))}
fn unique<'a>(keys:impl IntoIterator<Item=&'a str>)->bool{let mut seen=std::collections::BTreeSet::new();keys.into_iter().all(|x|seen.insert(x))}
pub fn parse(name:&str,args:&Value)->Result<LifecycleCall>{
    ensure!(args.is_object()&&serde_json::to_vec(args)?.len()<=32768,"lifecycle argument budget");
    Ok(match name{
        "complete"=>{let r:CompletionReport=serde_json::from_value(args.clone())?;
            ensure!(valid_text(&r.report,8192)&&r.checklist.len()<=32&&r.dependencies.len()<=32,"invalid completion report");
            ensure!(r.checklist.iter().all(|i|valid_text(&i.item,512))&&unique(r.checklist.iter().map(|i|i.item.as_str())),"invalid completion checklist");
            ensure!(r.dependencies.iter().all(|d|ident(&d.id))&&unique(r.dependencies.iter().map(|d|d.id.as_str())),"invalid completion dependencies");
            ensure!(r.outcome!=CompletionOutcome::Completed||r.claimed_ready(),"completed claim has unresolved checklist or dependencies");
            LifecycleCall::Complete(r)}
        "ask_question"=>{let q:QuestionRequest=serde_json::from_value(args.clone())?;
            ensure!(valid_text(&q.question,4096)&&(2..=6).contains(&q.options.len())&&q.options.iter().all(|o|ident(&o.id)&&valid_text(&o.label,512))&&unique(q.options.iter().map(|o|o.id.as_str()))&&unique(q.options.iter().map(|o|o.label.as_str())),"invalid question/options"); LifecycleCall::Ask(q)}
        TASK_DESCRIPTOR=>{let r:TaskDescriptor=serde_json::from_value(args.clone())?;r.validate()?;LifecycleCall::Descriptor(r)},
        "phase_report"=>{let r:PhaseReport=serde_json::from_value(args.clone())?;ensure!(valid_text(&r.phase,128)&&valid_text(&r.report,8192),"invalid phase report");LifecycleCall::Phase(r)}
        _=>anyhow::bail!("unknown lifecycle tool"),
    })
}
fn string(max:usize)->Value{json!({"type":"string","minLength":1,"maxLength":max})}
fn obj(properties:Value,required:&[&str])->Value{json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})}
pub fn definition(name:&str)->Option<Value>{
    let (description,schema)=match name{
        "complete"=>("Submit one terminal attempt report, including an honest checklist and dependency status. Does not mark research successful.",obj(json!({"outcome":{"type":"string","enum":["completed","failed","blocked"]},"report":string(8192),"checklist":{"type":"array","maxItems":32,"items":obj(json!({"item":string(512),"done":{"type":"boolean"}}),&["item","done"])},"dependencies":{"type":"array","maxItems":32,"items":obj(json!({"id":string(128),"resolved":{"type":"boolean"}}),&["id","resolved"])}}),allowed_keys(name)?)),
        "ask_question"=>("Pause for a literal owner answer to a bounded question. The reply is not permission to use other tools.",obj(json!({"question":string(4096),"options":{"type":"array","minItems":2,"maxItems":6,"items":obj(json!({"id":string(128),"label":string(512)}),&["id","label"])}}),allowed_keys(name)?)),
        TASK_DESCRIPTOR=>("Submit the single reviewed same-attempt permanent title and current summary. Only a verified completed attempt may publish it.",obj(json!({"title":string(16),"summary":string(128)}),allowed_keys(name)?)),
        "phase_report"=>("Append a nonterminal progress update; report only real changes, not repeated progress spam.",obj(json!({"phase":string(128),"report":string(8192)}),allowed_keys(name)?)),
        _=>return None,
    };Some(json!({"name":name,"description":description,"inputSchema":schema}))
}
/// Match only our closed host receipt, never infer completion from agent text.
pub fn terminal_receipt(name:&str,args:&Value,value:&Value)->bool{
    name=="complete"&&matches!(parse(name,args),Ok(LifecycleCall::Complete(_)))&&value==&json!({"report_recorded":true,"terminal":true,"success_verified":false})
}
#[cfg(test)]mod tests{use super::*;#[test]fn strict_wire(){
    let x=json!({"outcome":"blocked","report":"not done","checklist":[{"item":"review","done":false}],"dependencies":[]});
    let LifecycleCall::Complete(r)=parse("complete",&x).unwrap()else{panic!()};assert!(!r.claimed_ready());
    assert!(parse("complete",&json!({"outcome":"completed","report":"done","checklist":[],"dependencies":[]})).is_ok());
    assert!(parse("ask_question",&json!({"question":"q","options":[{"id":"a","label":"A"},{"id":"a","label":"B"}]})).is_err());
    assert!(parse("phase_report",&json!({"phase":"p","report":"r","extra":true})).is_err());
    assert!(terminal_receipt("complete",&x,&json!({"report_recorded":true,"terminal":true,"success_verified":false})));
    assert!(!terminal_receipt("complete",&x,&json!({"terminal":true})));
}}
