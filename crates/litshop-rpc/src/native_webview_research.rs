//! Native desktop WebView's read-only research presentation. The selected
//! project/index/view and all opaque RPC scopes stay on the native owner.
//! Same durable read layer as the development preview; no HTTP/Node/server
//! listener, no mutation/live ACP authority or arbitrary path/scope input.
use crate::{application_response::Result as Reply, research_progress_page::Rows,
    research_progress_selection::Kind, server::{NativeWebviewRead as Op,ReadScope}, *};
use anyhow::{ensure,Context,Result};
use serde_json::{json,Map,Value};
use prost::Message;
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;

const LIMIT:u32=32;
const ROWS:usize=256;
const MAX_NUMBER:u64=9_007_199_254_740_991;
const MAX_TIME:u64=8_640_000_000_000_000;
const MAX_JSON:usize=1024*1024;
const HISTORY_BYTES:usize=131072;

/// Local typed presentation failures; the desktop router can map these
/// without inspecting raw storage/provider errors or returning their text.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum NativeWebviewResearchError{Invalid,Stale,Unavailable}
impl std::fmt::Display for NativeWebviewResearchError{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.write_str(match self{
        Self::Invalid=>"Invalid native research read request",Self::Stale=>"Native research selection is stale; select the current project",Self::Unavailable=>"Native research read unavailable"})}
}
impl std::error::Error for NativeWebviewResearchError{}
fn invalid()->anyhow::Error{NativeWebviewResearchError::Invalid.into()}
fn stale()->anyhow::Error{NativeWebviewResearchError::Stale.into()}
fn unavailable()->anyhow::Error{NativeWebviewResearchError::Unavailable.into()}
fn id(v:&str)->bool{Uuid::parse_str(v).is_ok_and(|u|!u.is_nil()&&u.to_string()==v)}
fn clean(v:Value)->Value{match v{Value::Object(mut m)=>{m.retain(|_,v|!v.is_null());Value::Object(m.into_iter().map(|(k,v)|(k,clean(v))).collect())},Value::Array(a)=>Value::Array(a.into_iter().map(clean).collect()),v=>v}}
fn output(v:Value)->Result<Value>{let v=clean(v);ensure!(serde_json::to_vec(&v)?.len()<=MAX_JSON,"Native research display limit");Ok(v)}
fn object<'a>(body:Option<&'a Value>,required:&[&str],optional:&[&str])->Result<&'a Map<String,Value>>{
    let m=body.and_then(Value::as_object).ok_or_else(invalid)?;
    if !required.iter().all(|k|m.contains_key(*k))||!m.keys().all(|k|required.contains(&k.as_str())||optional.contains(&k.as_str())){return Err(invalid())}
    Ok(m)
}
fn string<'a>(m:&'a Map<String,Value>,key:&str)->Result<&'a str>{m.get(key).and_then(Value::as_str).ok_or_else(invalid)}
fn identifier<'a>(m:&'a Map<String,Value>,key:&str)->Result<&'a str>{let v=string(m,key)?;if !id(v){return Err(invalid())}Ok(v)}
fn decimal(m:&Map<String,Value>,key:&str,zero:bool)->Result<u64>{
    let s=string(m,key)?;let n=s.parse::<u64>().map_err(|_|invalid())?;
    if n.to_string()!=s||(!zero&&n==0){return Err(invalid())}Ok(n)
}
fn revision(m:&Map<String,Value>,key:&str)->Result<u64>{m.get(key).and_then(Value::as_u64).filter(|n|*n>0&&*n<=MAX_NUMBER).ok_or_else(invalid)}
fn number(n:u64)->Option<u64>{(n<=MAX_NUMBER).then_some(n)}
fn time(n:u64)->Option<u64>{(n>0&&n<=MAX_TIME).then_some(n)}
fn decimal_value(n:u64)->Option<String>{(n>0).then(||n.to_string())}
fn finite(n:Option<f64>)->Option<f64>{n.filter(|n|n.is_finite()&&*n>=0.)}
fn text(s:&str,max:usize)->bool{!s.is_empty()&&s.chars().count()<=max&&!s.chars().any(char::is_control)}
fn profile_id(s:&str)->bool{!s.is_empty()&&s.len()<=64&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-".contains(&b))}
fn task_status(s:i32)->Result<&'static str>{Ok(match s{1=>"pending",2=>"claimed",3=>"running",4=>"completed",5=>"failed",6=>"cancelled",7=>"interrupted",8=>"invalidated",_=>return Err(unavailable())})}
fn todo_status(s:i32)->Result<&'static str>{Ok(match s{1=>"pending",2=>"running",3=>"done",4=>"invalidated",_=>return Err(unavailable())})}
fn role(s:i32)->Option<&'static str>{Some(match s{1=>"coordinator",2=>"executor",3=>"verifier",4=>"writer",5=>"reviewer",7=>"researcher",_=>return None})}
fn outcome(s:i32)->Option<&'static str>{Some(match s{1=>"completed",2=>"cancelled",3=>"failed",4=>"interrupted",5=>"cancelled_before_dispatch",_=>return None})}
fn basis(s:i32)->Option<&'static str>{Some(match s{1=>"provider_turn",2=>"observed_model_calls",3=>"legacy_response_unknown_scope",4=>"unreported",_=>return None})}
fn counts(c:Option<&ResearchProgressCounts>)->Result<Value>{let c=c.ok_or_else(unavailable)?;ensure!(c.done<=c.total,"Invalid research counts");Ok(json!({"done":c.done,"total":c.total}))}
fn tools(c:&ResearchToolCounts)->Option<Value>{Some(json!({"started":number(c.started)?,"completed":number(c.completed)?,"failed":number(c.failed)?,"denied":number(c.denied)?,"unresolved":number(c.unresolved)?}))}
fn work(w:&ResearchMeasuredWork)->Option<Value>{let coverage=match w.coverage{1=>"unknown",2=>"partial",_=>return None};Some(json!({"coverage":coverage,"measuredMs":if w.coverage==2{w.measured_ms.and_then(number)}else{None},"observedIntervals":number(w.observed_intervals)?,"clockEpochs":number(w.clock_epochs)?,"agentTimeUnknown":w.agent_time_unknown}))}
fn agent(scope:&ResearchProgressScope,a:&ResearchAgentReceipt)->Option<Value>{
    if !text(&a.profile_name,256){return None}
    let actual=a.role.as_ref().filter(|r|r.project_id==scope.project_id&&r.project_generation>0&&r.project_generation<=scope.project_generation&&id(&r.binding_id)&&r.binding_revision>0&&a.profile_revision>0&&profile_id(&a.profile_id)&&text(&r.name,128)&&role(r.role).is_some());
    Some(if let Some(r)=actual{json!({"name":a.profile_name,"role":role(r.role),"roleName":r.name,"graphRevision":a.graph_revision.and_then(decimal_value)})}else{json!({"name":a.profile_name})})
}
fn times(t:&ResearchTaskTimes)->Value{json!({"createdMs":time(t.created_ms),"updatedMs":time(t.updated_ms),"attemptCount":number(t.attempt_count),"claimedMs":t.claimed_ms.and_then(time),"startedMs":t.started_ms.and_then(time),"endedMs":t.ended_ms.and_then(time),"invalidatedMs":t.invalidated_ms.and_then(time)})}
fn recorded(r:&ResearchRecordedTurn)->Option<Value>{
    let s=r.statistics.as_ref()?;let tokens=s.tokens.as_ref();let obs=s.tools.as_ref();
    let stats=clean(json!({"read":tokens.and_then(|v|v.read).and_then(number),"write":tokens.and_then(|v|v.write).and_then(number),"readCache":tokens.and_then(|v|v.read_cache).and_then(number),"writeCache":tokens.and_then(|v|v.write_cache).and_then(number),"rounds":obs.and_then(|v|v.rounds).and_then(number),"averageTps":finite(s.average_tps),"peakTps":finite(s.max_tps),"rpm":finite(s.rpm),"cacheHitPercent":finite(s.cache_hit_percent)}));
    let stats=(!stats.as_object()?.is_empty()).then_some(stats);
    Some(json!({"attemptId":r.attempt_id,"turn":number(r.turn)?,"startedMs":time(r.started_ms)?,"endedMs":time(r.ended_ms)?,"outcome":outcome(r.outcome)?,"tokenBasis":basis(s.token_basis)?,"observedModelCalls":number(s.observed_model_calls)?,"elapsedMs":number(s.elapsed_ms)?,"stats":stats,"inputTotal":tokens.and_then(|v|v.input_total).and_then(number),"providerTools":obs.and_then(|v|v.provider.as_ref()).and_then(tools),"nativeTools":obs.and_then(|v|v.native.as_ref()).and_then(tools),"toolCountsTruncated":obs.map(|v|v.truncated)}))
}
fn execution(r:&ResearchObservedExecution)->Option<Value>{
    let t=r.tokens.as_ref();
    Some(json!({"coverage":"observed_only","startedAttempts":number(r.started_attempts)?,"recordedAttempts":number(r.recorded_attempts)?,"archivedPhysicalStarts":number(r.archived_physical_starts)?,"linkedPhysicalTurns":number(r.linked_physical_turns)?,"providerTurns":number(r.provider_turns)?,"observedCallTurns":number(r.observed_call_turns)?,"unreportedTurns":number(r.unreported_turns)?,
        "read":t.and_then(|v|v.read).and_then(number),"write":t.and_then(|v|v.write).and_then(number),"readCache":t.and_then(|v|v.read_cache).and_then(number),"writeCache":t.and_then(|v|v.write_cache).and_then(number),"inputTotal":t.and_then(|v|v.input_total).and_then(number),
        "observedModelCalls":r.observed_model_calls.and_then(number),"providerToolCalls":r.provider_tool_calls.and_then(number),"nativeToolCalls":r.native_tool_calls.and_then(number),"distinctObservedToolCalls":r.distinct_observed_tool_calls.and_then(number),"toolRounds":r.tool_rounds.and_then(number),"linkedWallMs":r.linked_wall_ms.and_then(number),"averageWallTps":finite(r.average_wall_tps),"peakReportedTps":finite(r.peak_reported_tps),"observedWallRpm":finite(r.observed_wall_rpm),"cacheHitPercent":finite(r.cache_hit_percent)}))
}
fn graph_pin(s:&ResearchProgressScope,t:&ResearchTaskProjection)->Result<Option<Value>>{
    let Some(p)=&t.graph_pin else{return Ok(None)};
    ensure!(p.project_generation>0&&p.project_generation<=s.project_generation&&p.graph_revision>0,"Invalid graph pin");Ok(Some(json!({"projectGeneration":p.project_generation.to_string(),"graphRevision":p.graph_revision.to_string()})))
}
fn graph_control(s:&ResearchProgressScope,h:&ResearchProgressHeader)->Result<Option<Value>>{
    let Some(g)=&h.graph_control else{return Ok(None)};
    let roles=g.child_roles.iter().map(|r|role(*r).filter(|r|*r!="coordinator").ok_or_else(unavailable)).collect::<Result<Vec<_>>>()?;
    ensure!(g.saved_revision.is_some()==g.saved_generation.is_some()&&g.saved_revision.is_none_or(|r|r>0&&r<=s.schedule_revision.unwrap_or(0))&&g.saved_generation.is_none_or(|r|r>0&&r<=s.project_generation)&&roles.len()<=32&&g.pending_proposals.len()<=128,"Invalid graph scope");
    let proposals=g.pending_proposals.iter().map(|p|json!({"sequence":p.sequence.to_string(),"sourceTurn":p.source_turn.to_string(),"baseRevision":p.base_revision.to_string(),"editCount":p.edit_count,"pinCount":p.pin_count})).collect::<Vec<_>>();
    Ok(Some(json!({"savedRevision":g.saved_revision.map(|v|v.to_string()),"savedGeneration":g.saved_generation.map(|v|v.to_string()),"savedGrant":g.saved_grant,"topology":g.topology,"taskRules":g.task_rules,"roleTemplate":g.role_template,"maxPins":g.max_pins,"childRoles":roles,"pendingProposals":proposals})))
}
fn metadata(s:&ResearchProgressScope,t:&ResearchTaskProjection)->Result<Value>{
    ensure!(id(&t.id)&&t.revision>0&&t.revision<=s.schedule_revision.unwrap_or(0),"Invalid task identity");
    let last=t.times.as_ref().and_then(|t|t.last_run.as_ref()).filter(|v|id(v));
    let assignment=t.assigned_role.as_ref().and_then(|r|{
      let c=t.assigned_agent.as_ref()?;let b=c.binding.as_ref()?;
      (r.project_id==s.project_id&&r.project_generation==s.project_generation&&r.binding_id==b.id&&r.binding_revision==b.revision&&r.profile_id==c.profile_id&&r.profile_revision==c.profile_revision&&id(&r.binding_id)&&r.binding_revision>0&&r.profile_revision>0&&profile_id(&r.profile_id)&&text(&r.name,128)&&r.name.trim()==r.name&&role(r.role).is_some()).then(||json!({"projectId":s.project_id,"projectGeneration":s.project_generation.to_string(),"taskId":t.id,"taskRevision":t.revision.to_string(),"bindingId":r.binding_id,"bindingRevision":r.binding_revision.to_string(),"profileId":r.profile_id,"profileRevision":r.profile_revision.to_string(),"role":role(r.role),"name":r.name}))
    });
    let summary=t.committed_summary.as_ref().and_then(|v|{
      let a=v.source.as_ref()?;let p=v.profile.as_ref()?;
      let exact=a.project_id==s.project_id&&a.project_generation==s.project_generation&&a.task_id==t.id&&a.task_revision==t.revision&&a.attempt_id.as_ref()==last&&last.is_some()&&a.source_revision>=t.revision&&a.source_revision<=s.schedule_revision.unwrap_or(0)&&[3,4,5].contains(&t.status)&&if t.status==3{t.active_run.as_ref()==last}else{t.active_run.is_none()};
      if !exact||!text(&v.title,128)||v.overview.is_empty()||v.overview.len()>2048||v.overview.contains('\0')||!profile_id(&p.profile_id)||p.profile_revision==0{return None}
      // Same legacy marker as the existing presentation contract: no
      // transformed/truncated summary promoted to a permanent task title.
      let legacy=v.title.chars().count()>16||v.overview.chars().count()>128;
      Some(json!({"source":{"projectId":s.project_id,"projectGeneration":s.project_generation.to_string(),"taskId":t.id,"taskRevision":t.revision.to_string(),"sourceRevision":a.source_revision.to_string(),"attemptId":last},"profile":{"profileId":p.profile_id,"profileRevision":p.profile_revision.to_string()},"title":v.title,"overview":v.overview,"committedAtMs":time(v.committed_at_ms)?,"legacyText":legacy}))
    });
    Ok(json!({"taskRevision":t.revision.to_string(),"lastAttemptId":last,"assignedRole":assignment,"committedSummary":summary,"permanentTitle":t.permanent_title}))
}
fn merge(dst:&mut Value,src:Value){if let (Some(d),Value::Object(s))=(dst.as_object_mut(),src){d.extend(s)}}
fn task_projection(s:&ResearchProgressScope,t:&ResearchTaskProjection)->Result<Value>{
    let mut v=json!({"id":t.id,"title":t.title,"status":task_status(t.status)?,"parentId":t.parent_id,"todoCounts":counts(t.todo_progress.as_ref())?,"times":t.times.as_ref().map(times),"actualAgent":t.actual_attempt_agent.as_ref().and_then(|a|agent(s,a)),"effectiveWork":t.effective_work.as_ref().and_then(work),"execution":t.execution.as_ref().and_then(execution),"latestTurn":t.latest_recorded_turn.as_ref().and_then(recorded),"dependencies":t.dependencies,"blockedBy":t.blocked_by,"resultUsable":t.result_usable,"graphPin":graph_pin(s,t)?});
    merge(&mut v,metadata(s,t)?);Ok(v)
}
fn todo_projection(t:&ResearchTodoProjection)->Result<Value>{Ok(json!({"id":t.id,"title":t.title,"status":todo_status(t.status)?,"startMs":t.started_ms.and_then(time),"endMs":t.ended_ms.and_then(time),"invalidatedMs":t.invalidated_ms.and_then(time),"effectiveWork":t.effective_work.as_ref().and_then(work),"reason":t.invalidated_reason}))}
fn attempt_projection(s:&ResearchProgressScope,a:&ResearchAttemptProjection)->Result<Value>{Ok(json!({"id":a.attempt_id,"status":task_status(a.status)?,"times":{"claimedMs":time(a.claimed_ms),"startedMs":a.started_ms.and_then(time),"endedMs":a.ended_ms.and_then(time)},"actualAgent":a.actual_agent.as_ref().and_then(|a|agent(s,a)),"effectiveWork":a.effective_work.as_ref().and_then(work),"execution":a.execution.as_ref().and_then(execution),"latestTurn":a.latest_recorded_turn.as_ref().and_then(recorded)}))}
#[derive(Clone)]
struct Held{
    header:ResearchProgressHeader, tasks:Vec<ResearchTaskProjection>, tasks_total:u32,
    selected:Option<String>, attempts:Vec<ResearchAttemptProjection>,
    main:Option<CoordinatorRecordedMain>,
}
impl Held{
    fn scope(&self)->Result<&ResearchProgressScope>{self.header.scope.as_ref().ok_or_else(stale)}
    fn revision(&self)->Result<u64>{let s=self.scope()?;number(s.schedule_revision.unwrap_or(s.project_generation)).filter(|v|*v>0).ok_or_else(unavailable)}
    fn matching(&self,m:&Map<String,Value>,generation:bool)->Result<()>{
        let s=self.scope()?;
        if identifier(m,"projectId")?!=s.project_id||revision(m,"revision")?!=self.revision()?||(generation&&decimal(m,"generation",false)?!=s.project_generation){return Err(stale())}
        Ok(())
    }
}
struct PageSet<T>{rows:Vec<T>,total:u32}
impl<T> Default for PageSet<T>{fn default()->Self{Self{rows:Vec::new(),total:0}}}
fn page_kind(kind:Kind)->ResearchProgressSelection{ResearchProgressSelection{kind:Some(kind)}}
fn read_rows<T>(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,session:&str,held:&ResearchProgressScope,selection:ResearchProgressSelection,
    mut take:impl FnMut(Rows)->Result<Vec<T>>,identity:impl Fn(&T)->&str)->Result<PageSet<T>>{
    let mut rows=Vec::new();let mut cursor=None;let mut total=None;let mut seen=BTreeSet::new();
    for _ in 0..8{
        let Reply::ResearchProgressPage(page)=rpc(scope,current,epoch,Op::ReadResearchProgressPage(ReadResearchProgressPage{progress_session:session.to_owned(),scope:Some(held.clone()),selection:Some(selection.clone()),cursor:cursor.clone(),limit:LIMIT}))? else {return Err(unavailable())};
        ensure!(page.scope.as_ref()==Some(held)&&total.is_none_or(|t|t==page.total),"Research page changed");
        total=Some(page.total);let part=take(page.rows.ok_or_else(unavailable)?)?;
        ensure!(part.len()<=LIMIT as usize&&rows.len()+part.len()<=ROWS&&rows.len()+part.len()<=page.total as usize,"Research page limit");
        for x in &part{let name=identity(x);ensure!(id(name)&&seen.insert(name.to_owned()),"Invalid duplicate research row");}
        rows.extend(part);
        if let Some(next)=page.next{
            ensure!(next.view_id==held.view_id&&next.selection.as_ref()==Some(&selection)&&next.next_offset as usize==rows.len()&&rows.len()<page.total as usize,"Research cursor changed");
            cursor=Some(next);
        }else{ensure!(rows.len()==page.total as usize,"Incomplete research page");break}
    }
    Ok(PageSet{rows,total:total.unwrap_or(0)})
}
fn read_tasks(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,session:&str,held:&ResearchProgressScope)->Result<PageSet<ResearchTaskProjection>>{
    read_rows(scope,current,epoch,session,held,page_kind(Kind::Tasks(Empty{})),|p|match p{Rows::Tasks(v)=>Ok(v.rows),_=>Err(stale())},|t|&t.id)
}
fn read_todos(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,session:&str,held:&ResearchProgressScope,task:Option<String>)->Result<PageSet<ResearchTodoProjection>>{
    let rows=read_rows(scope,current,epoch,session,held,page_kind(Kind::Todos(ResearchTodosSelection{task_id:task.clone()})),|p|match p{Rows::Todos(v)=>Ok(v.rows),_=>Err(stale())},|t|&t.id)?;
    ensure!(task.is_none_or(|id|rows.rows.iter().all(|t|t.task_id==id)),"Research TODO scope changed");Ok(rows)
}
fn read_attempts(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,session:&str,held:&ResearchProgressScope,task:&str)->Result<PageSet<ResearchAttemptProjection>>{
    let rows=read_rows(scope,current,epoch,session,held,page_kind(Kind::Attempts(ResearchAttemptsSelection{task_id:task.to_owned()})),|p|match p{Rows::Attempts(v)=>Ok(v.rows),_=>Err(stale())},|a|&a.attempt_id)?;
    ensure!(rows.rows.iter().all(|a|a.task_id==task&&a.claim_revision>0&&a.claim_revision<=held.schedule_revision.unwrap_or(0)),"Attempt scope changed");Ok(rows)
}
fn rpc(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,op:Op)->Result<Reply>{
    if scope.native_webview_epoch()!=epoch||!current(){return Err(stale())}
    let r=scope.dispatch_native_webview_read(op)?;
    if scope.native_webview_epoch()!=epoch||!current(){return Err(stale())}Ok(r)
}
fn capabilities(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid)->Result<Capabilities>{
    let Reply::Capabilities(c)=rpc(scope,current,epoch,Op::Capabilities)? else{return Err(unavailable())};
    ensure!(c.library_read&&!c.mutation&&!c.agent_settings_owner&&!c.native_research_owner&&!c.native_independent_agent_owner&&!c.synthetic_agent_runtime&&!c.independent_agent_runtime&&!c.inbound_mcp_owner&&!c.research_archive_owner&&!c.independent_chat_create,"Read-only native research scope mismatch");
    Ok(c)
}
fn presentation(h:&Held,todos:&PageSet<ResearchTodoProjection>,task:Option<&ResearchTaskProjection>,attempts:Option<&PageSet<ResearchAttemptProjection>>,evidence:bool)->Result<Value>{
    let s=h.scope()?;let rev=h.revision()?;
    let mut progress=json!({"selection":if task.is_some(){"task"}else{"project"},"projectTitle":h.header.project_name,"projectGeneration":s.project_generation.to_string(),"graphControl":graph_control(s,&h.header)?,"taskCounts":counts(h.header.task_progress.as_ref())?,"todoCounts":counts(task.and_then(|t|t.todo_progress.as_ref()).or_else(||h.header.todo_progress.as_ref()))?,"transcriptAvailable":false,"hasMoreTodos":todos.rows.len()<(todos.total as usize)});
    if let Some(t)=task{
        merge(&mut progress,json!({"graphPin":graph_pin(s,t)?,"times":t.times.as_ref().map(times),"actualAgent":t.actual_attempt_agent.as_ref().and_then(|a|agent(s,a)),"effectiveWork":t.effective_work.as_ref().and_then(work),"execution":t.execution.as_ref().and_then(execution),"latestTurn":t.latest_recorded_turn.as_ref().and_then(recorded)}));
        merge(&mut progress,metadata(s,t)?);
        if let Some(a)=attempts{merge(&mut progress,json!({"attempts":a.rows.iter().map(|a|attempt_projection(s,a)).collect::<Result<Vec<_>>>()?,"hasMoreAttempts":a.rows.len()<(a.total as usize)}));}
    }else{
        merge(&mut progress,json!({"tasks":h.tasks.iter().map(|t|task_projection(s,t)).collect::<Result<Vec<_>>>()?,"canSelectTask":!h.tasks.is_empty(),"hasMoreTasks":h.tasks.len()<(h.tasks_total as usize),"canReadEvidence":evidence.then_some(true)}));
    }
    let a=task.and_then(|t|t.actual_attempt_agent.as_ref()).and_then(|a|agent(s,a));let actual_role=a.as_ref().and_then(|a|a.get("role"));
    output(json!({"version":1,"type":"research.snapshot","snapshot":{"projectId":s.project_id,"taskId":task.map(|t|t.id.as_str()).unwrap_or(&s.project_id),"revision":rev,"taskTitle":task.map(|t|t.title.as_str()).unwrap_or(&h.header.project_name),"status":if let Some(t)=task{task_status(t.status)?}else{"pending"},"role":actual_role,"progress":progress,"todos":todos.rows.iter().map(todo_projection).collect::<Result<Vec<_>>>()?,"messages":[],"canSend":false,"canStop":false,"canAttach":false,"queueModes":[],"queue":[],"attachments":[]}}))
}
#[derive(Clone,PartialEq,Eq)]
struct EventCheckpoint{project:String,generation:u64,watermark:u64,coordinator:bool,signals:bool}
struct IssuedHandoffs{scope:ResearchProgressScope,participant:String,rows:BTreeMap<String,ResearchHandoffRow>}

/// Construct one per native serial desktop owner. Never transfer a retained
/// read view or cursor to another ReadScope, even with the same root bytes.
pub struct NativeWebviewResearch{
    epoch:Uuid, projects:BTreeMap<String,ResearchSummary>, index_cursor:Option<crate::native_webview_read::NativeIndexCursor<String>>, held:Option<Held>, session:Option<String>, journal:Option<EventCheckpoint>, handoffs:Option<IssuedHandoffs>,
}
impl NativeWebviewResearch{
    pub fn new(scope:&ReadScope)->Self{Self{epoch:scope.native_webview_epoch(),projects:BTreeMap::new(),index_cursor:None,held:None,session:None,journal:None,handoffs:None}}
    /// Exact retained typed selected actor, freshly checked against the
    /// actual held progress view. Only actor-bound successful dispatches
    /// can call this port; the project board/card index alone is not an actor.
    pub(crate) fn native_task_selection(&self,scope:&ReadScope,current:&dyn Fn()->bool,route:&str)->Result<Option<(crate::native_webview_read::NativeWebviewTaskSelection,crate::roots::RootBinding)>>{
        use crate::native_webview_read::NativeWebviewTaskSelection as S;
        let Some(h)=self.held.as_ref()else{return Ok(None)};
        let actor=match route{
            "research/task"|"research/task-history"|"research/handoffs"|"research/handoff-detail" if h.selected.is_some()=>{
                let Some(id)=h.selected.as_deref()else{return Ok(None)};
                let row=h.tasks.iter().find(|t|t.id==id).ok_or_else(stale)?;
                (Some((row.id.clone(),row.revision)),None)
            },
            "research/coordinator"|"research/coordinator-history"|"research/events"|"research/handoffs"|"research/handoff-detail" if h.selected.is_none()=>{
                let Some(main)=h.main.as_ref()else{return Ok(None)};
                (None,Some((main.conversation_id.clone(),main.revision)))
            },
            _=>return Ok(None),
        };
        let wire=h.scope()?;let revision=h.revision()?;
        let session=self.session.as_deref().ok_or_else(stale)?;
        let root=scope.native_webview_selected_project_root(session,wire,current)?;
        let selected=match actor{
            (Some((task_id,task_revision)),None)=>S::Task{root:root.path().to_owned(),project_id:wire.project_id.clone(),generation:wire.project_generation,view_revision:revision,task_id,task_revision},
            (None,Some((conversation_id,main_revision)))=>S::Coordinator{root:root.path().to_owned(),project_id:wire.project_id.clone(),generation:wire.project_generation,view_revision:revision,conversation_id,main_revision},
            _=>return Ok(None),
        };
        Ok(Some((selected,root)))
    }
    fn cap(&self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Capabilities>{capabilities(scope,current,self.epoch)}
    pub fn capabilities(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        let c=self.cap(scope,current)?;
        let ready=c.research_read&&c.research_progress&&!c.research_progress_session.is_empty();
        output(json!({"researchProgress":ready,"researchTaskDetails":ready.then_some(true),"researchProgressEvents":(ready&&c.research_progress_events).then_some(true),"researchCoordinatorProgress":(ready&&c.research_coordinator_progress).then_some(true),"researchCoordinatorHistory":(ready&&c.research_coordinator_history&&c.research_coordinator_progress).then_some(true),"researchTaskHistory":(ready&&c.research_task_history).then_some(true),"researchEvidence":(ready&&c.research_evidence).then_some(true),"researchHandoffHistory":(ready&&c.research_handoff_history).then_some(true),"researchBoardSignals":(ready&&c.research_handoff_history&&c.research_progress_events&&c.research_board_signals).then_some(true),"researchProgressCoordinatorEvents":(ready&&c.research_progress_events&&c.research_coordinator_progress&&c.research_progress_coordinator_events).then_some(true)}))
    }
    fn release(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<()>{
        self.handoffs=None;let old=self.held.take();
        if let Some(h)=old{let session=self.session.as_ref().ok_or_else(stale)?.clone();let r=rpc(scope,current,self.epoch,Op::ReleaseResearchProgress(ReleaseResearchProgress{progress_session:session,scope:Some(h.scope()?.clone())}))?;
            ensure!(matches!(r,Reply::Completed(_)),"Research release receipt unavailable");}
        self.session=None;Ok(())
    }
    pub fn clear(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool)->Result<Value>{
        self.projects.clear();self.index_cursor=None;self.journal=None;self.release(scope,current)?;Ok(json!({"ok":true}))
    }
    fn index(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,token:Option<&str>)->Result<Value>{
        use crate::native_webview_read::NativeIndexCursor;
        let after=match token{
            None=>None,
            Some(s) if id(s)=>Some(NativeIndexCursor::consume(&mut self.index_cursor,s).ok_or_else(stale)?),
            _=>return Err(invalid()),
        };
        // A genuine page transition retires the old issued rows and held
        // view. No old page task or project survives as selectable authority.
        self.projects.clear();self.index_cursor=None;self.journal=None;self.release(scope,current)?;
        let c=self.cap(scope,current)?;
        if !c.research_read{return if token.is_none(){Ok(json!({"projects":[],"hasMore":false}))}else{Err(unavailable())}}
        let Reply::ResearchPage(page)=rpc(scope,current,self.epoch,Op::ListResearch(ListResearch{after:after.clone().map(|value|OptionalString{value}),limit:MAX_PAGE}))?else{return Err(unavailable())};
        let mut projects=BTreeMap::new();let mut rows=Vec::new();let mut last=after;
        ensure!(page.projects.len()<=MAX_PAGE as usize&&page.next.as_ref().is_none_or(|n|page.projects.len()==MAX_PAGE as usize&&page.projects.last().is_some_and(|p|p.id==n.value)),"Research index limit or cursor changed");
        for p in page.projects{
            ensure!(id(&p.id)&&p.generation>0&&text(&p.name,4096)&&!projects.contains_key(&p.id)&&last.as_ref().is_none_or(|v|v<&p.id),"Invalid project index");
            last=Some(p.id.clone());rows.push(json!({"id":p.id,"name":p.name,"generation":p.generation.to_string()}));projects.insert(p.id.clone(),p);
        }
        let next=page.next.map(|n|NativeIndexCursor::new(n.value));
        let mut value=json!({"projects":rows,"hasMore":next.is_some()});
        if let Some(cursor)=&next{value["nextToken"]=json!(cursor.token());}
        let out=output(value)?;
        if !current(){return Err(stale())}
        self.projects=projects;self.index_cursor=next;Ok(out)
    }
    fn select(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation"],&[])?;let project=identifier(m,"projectId")?;let generation=decimal(m,"generation",false)?;
        let row=self.projects.get(project).filter(|p|p.generation==generation).ok_or_else(stale)?.clone();
        self.release(scope,current)?;let c=self.cap(scope,current)?;
        ensure!(c.research_progress&&!c.research_progress_session.is_empty(),"Research progress unavailable");
        let session=c.research_progress_session;
        let Reply::ResearchProgressOpened(header)=rpc(scope,current,self.epoch,Op::OpenResearchProgress(OpenResearchProgress{progress_session:session.clone(),project_id:row.id.clone(),expected_project_generation:generation}))? else{return Err(unavailable())};
        let h=Held{header,tasks:vec![],tasks_total:0,selected:None,attempts:vec![],main:None};
        self.session=Some(session.clone());self.held=Some(h.clone());
        let result=(||{let wire=h.scope()?.clone();ensure!(wire.project_id==row.id&&wire.project_generation==generation,"Research view identity changed");
            let tasks=if h.header.total_tasks>0{read_tasks(scope,current,self.epoch,&session,&wire)?}else{PageSet::default()};
            let todos=if h.header.total_todos>0{read_todos(scope,current,self.epoch,&session,&wire,None)?}else{PageSet::default()};
            ensure!(tasks.total==h.header.total_tasks&&todos.total==h.header.total_todos,"Research counts changed");
            let mut h=h;h.tasks=tasks.rows;h.tasks_total=tasks.total;
            let out=presentation(&h,&todos,None,None,c.research_evidence)?;self.held=Some(h);Ok(out)})();
        if result.is_err(){let _=self.release(scope,current);}result
    }
    fn task(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","taskId","revision"],&[])?;let task_id=identifier(m,"taskId")?;
        let mut h=self.held.as_ref().ok_or_else(stale)?.clone();h.matching(m,false)?;if h.selected.is_some(){return Err(stale())}
        let task=h.tasks.iter().find(|t|t.id==task_id).ok_or_else(stale)?.clone();let session=self.session.as_ref().ok_or_else(stale)?.clone();let wire=h.scope()?.clone();
        let result=(||{let todos=read_todos(scope,current,self.epoch,&session,&wire,Some(task.id.clone()))?;let attempts=read_attempts(scope,current,self.epoch,&session,&wire,&task.id)?;
            let out=presentation(&h,&todos,Some(&task),Some(&attempts),false)?;self.handoffs=None;h.selected=Some(task.id.clone());h.attempts=attempts.rows;self.held=Some(h);Ok(out)})();
        if result.is_err(){let _=self.release(scope,current);}result
    }
    fn task_detail(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","taskId","generation","revision"],&["taskRevision"])?;let task_id=identifier(m,"taskId")?;
        let h=self.held.as_ref().ok_or_else(stale)?;h.matching(m,true)?;if h.selected.is_some(){return Err(stale())}
        let task=h.tasks.iter().find(|t|t.id==task_id).ok_or_else(stale)?;
        if m.contains_key("taskRevision"){if decimal(m,"taskRevision",false)?!=task.revision{return Err(stale())}}
        let session=self.session.as_ref().ok_or_else(stale)?;let wire=h.scope()?;
        let todos=read_todos(scope,current,self.epoch,session,wire,Some(task.id.clone()))?;
        ensure!(todos.total<=ROWS as u32,"Task card limit");
        output(json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"revision":h.revision()?,"taskId":task.id,"taskRevision":task.revision.to_string(),"total":todos.total,"hasMore":todos.rows.len()<(todos.total as usize),"todos":todos.rows.iter().map(todo_projection).collect::<Result<Vec<_>>>()?}))
    }
    pub fn dispatch(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,route:&str,body:Option<&Value>)->Result<Value>{
        if scope.native_webview_epoch()!=self.epoch||!current(){return Err(stale())}
        let value=match route{
            "research" if body.is_none()=>self.index(scope,current,None),
            "research/page"=>{let m=object(body,&["token"],&[])?;self.index(scope,current,Some(string(m,"token")?))},
            "research/select"=>self.select(scope,current,body),
            "research/task"=>self.task(scope,current,body),
            "research/task-details"=>self.task_detail(scope,current,body),
            "research/evidence"=>self.evidence(scope,current,body),
            "research/handoffs"=>self.handoffs(scope,current,body,false),
            "research/handoff-detail"=>self.handoffs(scope,current,body,true),
            "research/coordinator"=>self.coordinator(scope,current,body),
            "research/coordinator-history"=>self.coordinator_history(scope,current,body),
            "research/task-history"=>self.task_history(scope,current,body),
            "research/events"=>self.events(scope,current,body),
            _=>Err(invalid())
        }?;
        if scope.native_webview_epoch()!=self.epoch||!current(){return Err(stale())}Ok(value)
    }
}
impl NativeWebviewResearch{
    fn coordinator(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation","revision"],&[])?;
        let h=self.held.as_ref().ok_or_else(stale)?.clone();h.matching(m,true)?;if h.selected.is_some(){return Err(stale())}
        let wire=h.scope()?.clone();let session=self.session.as_ref().ok_or_else(stale)?;
        let mut base=json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"viewRevision":h.revision()?});
        let read=|scope:&mut ReadScope,selection:i32,offset:u32|->Result<CoordinatorProgressPage>{
            let Reply::CoordinatorProgressPage(p)=rpc(scope,current,self.epoch,Op::ReadCoordinatorProgress(ReadCoordinatorProgress{progress_session:session.clone(),scope:Some(wire.clone()),selection,offset,limit:LIMIT}))?else{return Err(unavailable())};
            ensure!(p.scope.as_ref()==Some(&wire)&&p.selection==selection&&p.offset==offset,"Coordinator page changed");Ok(p)
        };
        let first=read(scope,1,0)?;
        let Some(main)=first.main.clone() else{
            ensure!(first.total==0&&first.checklist.is_empty()&&first.delegations.is_empty()&&first.next_offset.is_none(),"Invalid empty Coordinator");
            self.held.as_mut().ok_or_else(stale)?.main=None;return output(base)
        };
        ensure!(id(&main.conversation_id)&&main.conversation_id!=wire.project_id&&main.revision>0&&main.revision<=h.revision()?&&first.total<=ROWS as u32,"Coordinator projection limit");
        let mut todos=Vec::new();let mut offset=0u32;let mut next=Some(first);let mut seen=BTreeSet::new();let mut declared=None;
        for _ in 0..8{
            let p=if let Some(p)=next.take(){p}else{read(scope,1,offset)?};
            ensure!(p.main.as_ref()==Some(&main)&&p.total<=ROWS as u32&&p.delegations.is_empty()&&declared.is_none_or(|n|n==p.total),"Coordinator changed");
            declared=Some(p.total);
            for t in p.checklist{ensure!(id(&t.id)&&seen.insert(t.id.clone())&&text(&t.title,128)&&todos.len()<ROWS,"Invalid Coordinator TODO");todos.push(json!({"id":t.id,"title":t.title,"status":todo_status(t.status)?,"startMs":t.started_ms.and_then(time),"endMs":t.ended_ms.and_then(time),"invalidatedMs":t.invalidated_ms.and_then(time)}));}
            if let Some(o)=p.next_offset{ensure!(o>offset&&o as usize==todos.len()&&o<p.total,"Coordinator cursor changed");offset=o;}else{ensure!(todos.len()==p.total as usize,"Coordinator TODO list incomplete");break}
        }
        ensure!(declared==Some(todos.len() as u32),"Coordinator TODO limit");
        let mut delegations=Vec::new();let mut offset=0;let mut total=None;let mut more=false;let mut last=0;let mut children=BTreeSet::new();
        for _ in 0..8{
            let p=read(scope,2,offset)?;
            ensure!(p.main.as_ref()==Some(&main)&&p.checklist.is_empty()&&total.is_none_or(|n|n==p.total),"Coordinator delegation changed");total=Some(p.total);
            for d in p.delegations{
                ensure!(id(&d.child_task_id)&&children.insert(d.child_task_id.clone())&&d.source_conversation_id==main.conversation_id&&d.sequence>last&&d.sequence<=main.revision&&delegations.len()<ROWS,"Invalid delegation");
                let target=d.target_role.as_ref().and_then(|r|role(r.role)).filter(|r|*r!="coordinator").ok_or_else(unavailable)?;
                last=d.sequence;delegations.push(json!({"childTaskId":d.child_task_id,"sourceConversationId":d.source_conversation_id,"sequence":d.sequence.to_string(),"createdMs":time(d.created_ms).ok_or_else(unavailable)?,"targetRole":target}));
            }
            more=delegations.len()<(p.total as usize);
            if let Some(o)=p.next_offset{ensure!(o>offset&&o as usize==delegations.len()&&more,"Coordinator delegation cursor changed");offset=o;}else{ensure!(!more,"Coordinator delegation incomplete");break}
        }
        let r=main.role.as_ref().filter(|r|r.role==1&&text(&r.name,128)).ok_or_else(unavailable)?;
        let phase=match main.recorded_phase{1=>"reserved",2=>"active",3=>"closed",4=>"interrupted",_=>return Err(unavailable())};
        merge(&mut base,json!({"main":{"conversationId":main.conversation_id,"revision":main.revision.to_string(),"phase":phase,"name":r.name,"title":main.title.as_ref().map(|t|&t.value),"summary":main.summary.as_ref().map(|t|&t.value),"todoCounts":counts(main.own_checklist_progress.as_ref())?,"todos":todos,"delegations":delegations,"hasMoreDelegations":more}}));
        let value=output(base)?;self.held.as_mut().ok_or_else(stale)?.main=Some(main);Ok(value)
    }
    fn coordinator_history(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation","revision","conversationId","mainRevision"],&[])?;
        let h=self.held.as_ref().ok_or_else(stale)?;h.matching(m,true)?;if h.selected.is_some(){return Err(stale())}
        let conversation=identifier(m,"conversationId")?;let expected_main=decimal(m,"mainRevision",false)?;
        let main=h.main.as_ref().filter(|v|v.conversation_id==conversation&&v.revision==expected_main).ok_or_else(stale)?;
        let wire=h.scope()?.clone();let session=self.session.as_ref().ok_or_else(stale)?.clone();
        let mut result=json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"viewRevision":h.revision()?,"conversationId":main.conversation_id,"mainRevision":main.revision.to_string()});
        let body=assemble_history(|cursor|{
            let Reply::CoordinatorHistoryPage(p)=rpc(scope,current,self.epoch,Op::ReadCoordinatorHistory(ReadCoordinatorHistory{progress_session:session.clone(),scope:Some(wire.clone()),conversation_id:main.conversation_id.clone(),expected_main_revision:main.revision,cursor,limit:8}))?else{return Err(unavailable())};
            ensure!(p.scope.as_ref()==Some(&wire)&&p.conversation_id==main.conversation_id&&p.main_revision==main.revision,"Coordinator history changed");
            Ok(HistoryPage{availability:p.availability,total:p.total_turns,chunks:p.chunks,next:p.next,completion:None,epoch:None})
        },None)?;
        merge(&mut result,body);output(result)
    }
    fn task_history(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation","revision","taskId","attemptId"],&[])?;
        let h=self.held.as_ref().ok_or_else(stale)?;h.matching(m,true)?;
        let task_id=identifier(m,"taskId")?;let attempt_id=identifier(m,"attemptId")?;
        if h.selected.as_deref()!=Some(task_id){return Err(stale())}
        let task=h.tasks.iter().find(|t|t.id==task_id).ok_or_else(stale)?;
        if task.times.as_ref().and_then(|t|t.last_run.as_deref())!=Some(attempt_id){return Err(stale())}
        let attempt=h.attempts.iter().find(|a|a.task_id==task_id&&a.attempt_id==attempt_id).ok_or_else(stale)?;
        let wire=h.scope()?.clone();let session=self.session.as_ref().ok_or_else(stale)?.clone();
        let mut result=json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"viewRevision":h.revision()?,"taskId":task_id,"attemptId":attempt_id,"claimRevision":attempt.claim_revision.to_string()});
        let exact=CompletionScope{task_id,attempt_id,claim:attempt.claim_revision,high:wire.schedule_revision.unwrap_or(0)};
        let body=assemble_history(|cursor|{
            let Reply::TaskHistoryPage(p)=rpc(scope,current,self.epoch,Op::ReadTaskHistory(ReadTaskHistory{progress_session:session.clone(),scope:Some(wire.clone()),task_id:task_id.to_owned(),attempt_id:attempt_id.to_owned(),expected_claim_revision:attempt.claim_revision,cursor,limit:8}))?else{return Err(unavailable())};
            ensure!(p.scope.as_ref()==Some(&wire)&&p.task_id==task_id&&p.attempt_id==attempt_id&&p.claim_revision==attempt.claim_revision,"Task history changed");
            Ok(HistoryPage{availability:p.availability,total:p.total_turns,chunks:p.chunks,next:p.next,completion:p.completion,epoch:p.session_epoch})
        },Some(exact))?;
        merge(&mut result,body);output(result)
    }
    fn events(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation","revision","afterSequence"],&[])?;
        let h=self.held.as_ref().ok_or_else(stale)?;h.matching(m,true)?;if h.selected.is_some(){return Err(stale())}
        let wire=h.scope()?.clone();let revision=h.revision()?;let session=self.session.as_ref().ok_or_else(stale)?.clone();
        let c=self.cap(scope,current)?;ensure!(c.research_progress_events,"Research event read unavailable");
        let coordinator=c.research_progress_coordinator_events&&c.research_coordinator_progress;let signals=c.research_handoff_history&&c.research_board_signals;
        let after=decimal(m,"afterSequence",true)?;let high=wire.schedule_revision.unwrap_or(0);if after>high{return Err(stale())}
        let earlier=EventCheckpoint{project:wire.project_id.clone(),generation:wire.project_generation,watermark:after,coordinator,signals};
        if after!=0&&self.journal.as_ref()!=Some(&earlier){return Err(stale())}
        self.journal=None;
        let mut cursor=after;let mut discarded=None;let mut gap=false;let mut rows=Vec::new();let mut last=after;let mut ended=false;
        for _ in 0..128{
            let Reply::ResearchProgressEventsPage(p)=rpc(scope,current,self.epoch,Op::ReadResearchProgressEvents(ReadResearchProgressEvents{progress_session:session.clone(),scope:Some(wire.clone()),after_sequence:cursor,limit:LIMIT,include_coordinator_events:coordinator}))?else{return Err(unavailable())};
            ensure!(p.scope.as_ref()==Some(&wire)&&p.after_sequence==cursor&&p.high_water_sequence==high&&p.include_coordinator_events==coordinator&&discarded.is_none_or(|d|d==p.discarded_through),"Research events changed");
            if discarded.is_none(){discarded=Some(p.discarded_through);gap=p.history_gap;last=last.max(p.discarded_through);}
            for e in p.events{ensure!(rows.len()<4096&&e.sequence>last&&e.sequence<=high&&(1..=23).contains(&e.kind),"Research event order");last=e.sequence;
                rows.push(json!({"sequence":e.sequence.to_string(),"timeMs":time(e.time_ms).ok_or_else(unavailable)?,"kind":e.kind,"taskId":e.task_id,"attemptId":e.attempt_id,"parentTaskId":e.parent_task_id,"parentAttemptId":e.parent_attempt_id,"todoId":e.todo_id,"taskStatus":e.task_status,"todoStatus":e.todo_status,"coordinatorConversationId":e.coordinator_conversation_id,"childTaskId":e.child_task_id,"coordinatorOwner":e.coordinator_owner}));
            }
            if let Some(n)=p.next_after_sequence{ensure!(n>cursor&&n<=high,"Research event cursor changed");cursor=n;}else{ended=true;break}
        }
        let discarded=discarded.ok_or_else(unavailable)?;ensure!(ended&&gap==(after<discarded)&&discarded<=high,"Research event suffix incomplete");
        let routed=if signals{Some(read_signals(scope,current,self.epoch,&session,&wire,after,high,&rows)?)}else{None};
        let out=output(json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"revision":revision,"afterSequence":after.to_string(),"highWaterSequence":high.to_string(),"discardedThrough":discarded.to_string(),"historyGap":gap,"events":rows,"includesCoordinator":coordinator.then_some(true),"signals":routed}))?;
        self.journal=Some(EventCheckpoint{watermark:high,..earlier});Ok(out)
    }
}
struct HistoryPage{availability:i32,total:u32,chunks:Vec<CoordinatorHistoryChunk>,next:Option<CoordinatorHistoryCursor>,completion:Option<TaskCompletionReceipt>,epoch:Option<String>}
struct CompletionScope<'a>{task_id:&'a str,attempt_id:&'a str,claim:u64,high:u64}
fn completion_projection(c:&TaskCompletionReceipt,s:&CompletionScope,page:&HistoryPage)->Result<Value>{
    ensure!(c.tool_name=="complete"&&c.task_id==s.task_id&&c.attempt_id==s.attempt_id&&c.claim_revision==s.claim&&c.journal_sequence>s.claim&&c.journal_sequence<=s.high,"Completion receipt scope changed");
    ensure!(c.duplicate_assistant_epoch.is_some()==c.duplicate_assistant_turn.is_some()
        &&c.duplicate_assistant_epoch.as_ref().is_none_or(|e|page.availability==1&&page.total==1&&page.epoch.as_ref()==Some(e)&&id(e))
        &&c.duplicate_assistant_turn.is_none_or(|n|n>0),"Invalid completion duplicate witness");
    let outcome=match c.outcome{1=>"completed",2=>"failed",3=>"blocked",_=>return Err(unavailable())};
    ensure!(!c.report.trim().is_empty()&&c.report.len()<=8192&&c.checklist.len()<=32&&c.dependencies.len()<=32,"Invalid completion report");
    let timing=if let Some(t)=&c.actual_timing{
        ensure!(page.availability==1&&page.epoch.as_deref()==Some(t.session_epoch.as_str())&&id(&t.session_epoch)&&t.turn>0&&t.call_sha256.len()==64&&t.outcome=="returned","Completion invocation scope changed");
        let started=time(t.started_ms).ok_or_else(unavailable)?;let ended=t.ended_ms.and_then(time).filter(|v|*v>=started).ok_or_else(unavailable)?;
        Some(json!({"startedMs":started,"endedMs":ended,"elapsedMs":t.elapsed_ms.and_then(number).ok_or_else(unavailable)?}))
    }else{None};
    Ok(json!({"toolName":"complete","journalSequence":c.journal_sequence.to_string(),"committedMs":time(c.committed_ms).ok_or_else(unavailable)?,"outcome":outcome,"report":c.report,"checklist":c.checklist.iter().map(|i|json!({"item":i.item,"done":i.done})).collect::<Vec<_>>(),"dependencies":c.dependencies.iter().map(|d|json!({"id":d.id,"resolved":d.resolved})).collect::<Vec<_>>(),"actualTiming":timing}))
}
fn same_turn(a:&CoordinatorHistoryChunk,b:&CoordinatorHistoryChunk)->bool{
    a.turn_index==b.turn_index&&a.session_epoch==b.session_epoch&&a.turn==b.turn&&a.project_generation==b.project_generation&&a.profile_name==b.profile_name&&a.started_ms==b.started_ms&&a.ended_ms==b.ended_ms&&a.outcome==b.outcome
}
fn history_metrics(c:&CoordinatorHistoryChunk)->Option<Value>{
    let st=c.telemetry.as_ref()?.statistics.as_ref()?;let t=st.tokens.as_ref();let tool=st.tools.as_ref();
    Some(json!({"observedModelCalls":number(st.observed_model_calls)?,"read":t.and_then(|t|t.read).and_then(number),"write":t.and_then(|t|t.write).and_then(number),"readCache":t.and_then(|t|t.read_cache).and_then(number),"writeCache":t.and_then(|t|t.write_cache).and_then(number),"inputTotal":t.and_then(|t|t.input_total).and_then(number),"averageTps":finite(st.average_tps),"peakTps":finite(st.max_tps),"rpm":finite(st.rpm),"cacheHitPercent":finite(st.cache_hit_percent),"tokenBasis":basis(st.token_basis),"providerTools":tool.and_then(|v|v.provider.as_ref()).and_then(tools),"nativeTools":tool.and_then(|v|v.native.as_ref()).and_then(tools),"toolRounds":tool.and_then(|v|v.rounds).and_then(number),"toolCountsTruncated":tool.map(|v|v.truncated),"elapsedMs":number(st.elapsed_ms)}))
}
fn model(c:&CoordinatorHistoryChunk)->Option<&str>{
    let m=c.telemetry.as_ref()?.reported_model.as_deref()?;
    let lower=m.to_ascii_lowercase();
    (text(m,128)&&!m.contains("://")&&!m.starts_with('/')&&!m.starts_with('\\')&&!["api_key","api-key","apikey","token","secret"].iter().any(|p|lower.contains(&format!("{p}="))||lower.contains(&format!("{p}:")))).then_some(m)
}
struct Turn{first:CoordinatorHistoryChunk,user:String,assistant:Option<String>,assistant_started:bool,human_done:bool,offset:usize,metrics:Option<Value>,model:Option<String>,truncated:bool}
fn assemble_history(mut read:impl FnMut(Option<CoordinatorHistoryCursor>)->Result<HistoryPage>,completion_scope:Option<CompletionScope<'_>>)->Result<Value>{
    let mut cursor=None;let mut turns:Vec<Value>=Vec::new();let mut current:Option<Turn>=None;let mut bytes=0usize;let mut total=None;let mut state=None;let mut completion=None;let mut witness=None;
    'pages:for _ in 0..128{
        let mut page=read(cursor.clone())?;
        ensure!(total.is_none_or(|t|t==page.total)&&state.is_none_or(|v|v==page.availability)&&(1..=3).contains(&page.availability),"History changed");
        total=Some(page.total);state=Some(page.availability);
        if page.availability!=1{ensure!(page.total==0&&page.chunks.is_empty()&&page.next.is_none(),"Unavailable history contains records");}
        if let Some(c)=page.completion.take(){
            ensure!(cursor.is_none()&&completion.is_none(),"Unexpected completion page");
            completion=Some(completion_projection(&c,completion_scope.as_ref().ok_or_else(unavailable)?,&page)?);
            witness=c.duplicate_assistant_epoch.zip(c.duplicate_assistant_turn).map(|(e,n)|(e,n,c.report));
        }
        for c in page.chunks{
            if turns.len()>=128||bytes+c.text.len()>HISTORY_BYTES{break 'pages}
            ensure!(c.text.len()<=8192&&!c.text.contains('\0'),"Invalid history chunk");
            if current.is_none(){
                ensure!(c.turn_index as usize==turns.len()&&c.origin==1&&c.byte_offset==0&&id(&c.session_epoch)&&text(&c.profile_name,256)&&time(c.started_ms).is_some()&&c.ended_ms.is_some()==c.outcome.is_some(),"Invalid history turn");
                current=Some(Turn{first:c.clone(),user:String::new(),assistant:None,assistant_started:false,human_done:false,offset:0,metrics:None,model:None,truncated:false});
            }
            let t=current.as_mut().ok_or_else(unavailable)?;
            ensure!(same_turn(&t.first,&c)&&c.byte_offset as usize==t.offset&&((c.origin==1&&!t.human_done)||(c.origin==2&&t.human_done)),"History chunk order changed");
            bytes+=c.text.len();t.offset+=c.text.len();
            if c.origin==1{ensure!(c.telemetry.is_none(),"Unexpected human telemetry");t.user.push_str(&c.text);if c.message_complete{t.human_done=true;}}
            else{
                if !t.assistant_started{ensure!(c.byte_offset==0,"Assistant history starts mid-message");t.assistant_started=true;t.metrics=history_metrics(&c);t.model=t.metrics.as_ref().and_then(|_|model(&c)).map(str::to_owned);}
                else{ensure!(c.telemetry.is_none(),"Repeated history telemetry");}
                t.assistant.get_or_insert_with(String::new).push_str(&c.text);t.truncated|=c.source_truncated;
            }
            if c.message_complete{
                t.offset=0;
                if c.origin==2||c.ended_ms.is_none(){
                    let t=current.take().ok_or_else(unavailable)?;
                    let ended=t.first.ended_ms.map(|v|time(v).ok_or_else(unavailable)).transpose()?;
                    let status=t.first.outcome.map(|v|outcome(v).ok_or_else(unavailable)).transpose()?;
                    ensure!(ended.is_some()==t.assistant.is_some()&&(!completion_scope.is_some()||ended.is_some())&&ended.is_none_or(|n|n>=t.first.started_ms),"Incomplete terminal history");
                    if let Some((e,n,report))=&witness{if &t.first.session_epoch==e&&t.first.turn==*n&&!t.truncated&&t.assistant.as_ref()==Some(report){if let Some(value)=completion.as_mut(){merge(value,json!({"duplicateTurnIndex":t.first.turn_index}));}}}
                    turns.push(json!({"index":t.first.turn_index,"startedMs":t.first.started_ms,"endedMs":ended,"outcome":status,"profileName":t.first.profile_name,"userText":t.user,"assistantText":t.assistant,"sourceTruncated":t.truncated.then_some(true),"metrics":t.metrics,"model":t.model}));
                }
            }
        }
        if page.next.is_none(){ensure!(current.is_none()&&turns.len()==page.total as usize,"History incomplete");break}
        ensure!(page.next!=cursor,"History cursor stalled");cursor=page.next;
    }
    let total=total.ok_or_else(unavailable)?;let availability=match state{Some(1)=>"available",Some(2)=>"missing",Some(3)=>"unavailable",_=>return Err(unavailable())};
    ensure!(turns.len()<=total as usize&&(!completion_scope.is_some()||availability!="available"||total>0&&total<=1024),"History size mismatch");
    Ok(json!({"totalTurns":total,"availability":availability,"hasMore":turns.len()<(total as usize),"turns":turns,"completion":completion}))
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_research::{study_project::{StudyProject,LiteratureSnapshot},study_scheduler::{StudyStore,TaskSpec,TaskStatus,HandoffArtifact,HandoffEndpoint,HandoffKind,HandoffSubmission}};
    use std::sync::atomic::{AtomicBool,Ordering};
    #[test]
    fn actual_native_webview_research_scope_projects_tasks_events_and_history()->Result<()>{
        let tmp=tempfile::tempdir()?;let library=tmp.path().join("private-library");let studies=tmp.path().join("private-research");let archive=tmp.path().join("private-archive");
        drop(litshop_core::Library::open(&library)?);std::fs::create_dir(&archive)?;
        let project=StudyProject::create(&studies,&library,"Reviewed research","PRIVATE DESCRIPTION")?;
        let empty=StudyProject::create(&studies,&library,"Empty research","")?;
        let p=project.snapshot()?;let e=empty.snapshot()?;
        let control=project.root().join("schedule");std::fs::create_dir(&control)?;
        let mut store=StudyStore::create(&control,"Plan","PRIVATE GOAL")?;
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Collect evidence".into(),prompt:"PRIVATE PROMPT".into(),dependencies:vec![],parent_id:None})?;
        let rev=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let todo=store.add_todo(store.snapshot()?.revision,&task,rev,None,"Check original",&||true)?;
        let child=store.add_task(TaskSpec{prompt_config:None,title:"Verify evidence".into(),prompt:"PRIVATE CHILD PROMPT".into(),dependencies:vec![task.clone()],parent_id:Some(task.clone())})?;
        let claim=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),claim)]))?.pop().unwrap().run_id;
        store.mark_running(&task,&run)?;
        let current_task_revision=store.snapshot()?.tasks.iter().find(|t|t.id==task).unwrap().revision;
        let child_revision=store.snapshot()?.tasks.iter().find(|t|t.id==child).unwrap().revision;
        let guard=litshop_plugins::execution_result_guard::ResultGuard::default();
        let event=store.enqueue_handoff(&project,&p,HandoffSubmission{idempotency_key:Uuid::new_v4().to_string(),source:HandoffEndpoint::Task{task_id:task.clone(),revision:current_task_revision,attempt_id:Some(run.clone())},target:HandoffEndpoint::Task{task_id:child.clone(),revision:child_revision,attempt_id:None},kind:HandoffKind::Evidence,summary:"Retained evidence".into(),references:vec![],artifacts:vec![HandoffArtifact{relative_path:"results/verified.md".into(),sha256:"a".repeat(64)}],remaining_todo_ids:vec![todo.clone()],verification:None},&guard,&||true)?;
        store.finish(&task,&run,TaskStatus::Failed,"PRIVATE TERMINAL")?;
        let before=store.dashboard()?;
        let mut scope=ReadScope::open(&library,Some(&studies))?.with_reviewed_progress_archive_base(&archive)?;
        let mut state=NativeWebviewResearch::new(&scope);let live=AtomicBool::new(true);let current=||live.load(Ordering::SeqCst);
        let caps=state.capabilities(&mut scope,&current)?;assert_eq!(caps["researchProgress"],true);assert_eq!(caps["researchTaskHistory"],true);
        let selection=json!({"projectId":p.id,"generation":p.generation.to_string()});
        // The WebView cannot invent a project merely because its UUID exists.
        assert_eq!(state.dispatch(&mut scope,&current,"research/select",Some(&selection)).unwrap_err().downcast_ref::<NativeWebviewResearchError>(),Some(&NativeWebviewResearchError::Stale));
        assert!(state.dispatch(&mut scope,&current,"research",None)?["projects"].as_array().is_some_and(|a|a.len()==2));
        let board=state.dispatch(&mut scope,&current,"research/select",Some(&selection))?;
        let snapshot=&board["snapshot"];let revision=snapshot["revision"].as_u64().unwrap();
        assert_eq!(snapshot["projectId"],p.id);assert_eq!(snapshot["taskId"],p.id);assert_eq!(snapshot["canSend"],false);
        let tasks=snapshot["progress"]["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(),2);assert!(tasks.iter().any(|r|r["id"]==child&&r["parentId"]==task));
        let query=json!({"projectId":p.id,"generation":p.generation.to_string(),"revision":revision});
        let main=state.dispatch(&mut scope,&current,"research/coordinator",Some(&query))?;
        let evidence=state.dispatch(&mut scope,&current,"research/evidence",Some(&json!({"projectId":p.id,"generation":p.generation.to_string(),"viewRevision":revision,"selection":"references","offset":0})))?;
        assert_eq!(evidence["rows"],json!([]));assert_eq!(evidence["total"],0);
        assert!(main.get("main").is_none(),"legacy tasks cannot invent a Coordinator");
        let mut detail=query.clone();merge(&mut detail,json!({"taskId":task}));
        let card=state.dispatch(&mut scope,&current,"research/task-details",Some(&detail))?;
        assert_eq!(card["todos"][0]["id"],todo);assert_eq!(card["todos"][0]["title"],"Check original");
        let mut events=query.clone();merge(&mut events,json!({"afterSequence":"0"}));
        let batch=state.dispatch(&mut scope,&current,"research/events",Some(&events))?;
        assert!(!batch["events"].as_array().unwrap().is_empty());
        assert_eq!(batch["highWaterSequence"],revision.to_string());assert_eq!(batch["signals"],json!([]));
        merge(&mut events,json!({"afterSequence":revision.to_string()}));
        assert!(state.dispatch(&mut scope,&current,"research/events",Some(&events))?["events"].as_array().unwrap().is_empty());
        let bad=json!({"projectId":p.id,"taskId":Uuid::new_v4().to_string(),"revision":revision});
        assert!(state.dispatch(&mut scope,&current,"research/task",Some(&bad)).is_err());
        let exact=json!({"projectId":p.id,"taskId":task,"revision":revision});let selected=state.dispatch(&mut scope,&current,"research/task",Some(&exact))?;
        assert_eq!(selected["snapshot"]["taskId"],task);assert_eq!(selected["snapshot"]["progress"]["attempts"][0]["id"],run);
        assert!(state.dispatch(&mut scope,&current,"research/events",Some(&events)).is_err());
        let mut history=query.clone();merge(&mut history,json!({"taskId":task,"attemptId":run}));
        // Empty reviewed archive cannot synthesize terminal assistant text.
        let history=state.dispatch(&mut scope,&current,"research/task-history",Some(&history))?;
        let mut handoff=query.clone();merge(&mut handoff,json!({"participantId":task,"participantKind":"task"}));
        let outgoing=state.dispatch(&mut scope,&current,"research/handoffs",Some(&handoff))?;
        assert_eq!(outgoing["rows"][0]["eventId"],event.id);assert_eq!(outgoing["rows"][0]["direction"],"outgoing");
        let mut detail=handoff.clone();merge(&mut detail,json!({"eventId":event.id}));
        let detail_value=state.dispatch(&mut scope,&current,"research/handoff-detail",Some(&detail))?;
        assert_eq!(detail_value["artifacts"],json!(["results/verified.md"]));
        state.dispatch(&mut scope,&current,"research/select",Some(&selection))?;
        let child_select=json!({"projectId":p.id,"taskId":child,"revision":revision});
        state.dispatch(&mut scope,&current,"research/task",Some(&child_select))?;
        assert!(state.dispatch(&mut scope,&current,"research/handoff-detail",Some(&detail)).is_err());
        let mut incoming_query=query.clone();merge(&mut incoming_query,json!({"participantId":child,"participantKind":"task"}));
        let incoming=state.dispatch(&mut scope,&current,"research/handoffs",Some(&incoming_query))?;
        assert_eq!(incoming["rows"][0]["eventId"],event.id);assert_eq!(incoming["rows"][0]["direction"],"incoming");assert_eq!(incoming["rows"][0]["endpointWitness"],outgoing["rows"][0]["endpointWitness"]);
        assert_ne!(history["availability"],"available");assert_eq!(history["turns"],json!([]));
        for view in [&board,&card,&batch,&selected,&history,&caps,&incoming,&outgoing,&detail_value]{
            let json=view.to_string();
            for private in ["viewId","progressSession","sessionEpoch","scheduleSha256","PRIVATE PROMPT","PRIVATE CHILD PROMPT","PRIVATE TERMINAL","PRIVATE DESCRIPTION","private-library","private-research","private-archive"]{assert!(!json.contains(private),"Unexpected private data: {private}");}
        }
        assert_eq!(store.dashboard()?,before);
        let mut other=ReadScope::open(&library,Some(&studies))?;
        assert_eq!(state.dispatch(&mut other,&current,"research",None).unwrap_err().downcast_ref::<NativeWebviewResearchError>(),Some(&NativeWebviewResearchError::Stale));
        live.store(false,Ordering::SeqCst);assert!(state.dispatch(&mut scope,&current,"research",None).is_err());live.store(true,Ordering::SeqCst);
        state.clear(&mut scope,&current)?;
        assert!(state.dispatch(&mut scope,&current,"research/select",Some(&selection)).is_err());
        state.dispatch(&mut scope,&current,"research",None)?;
        let empty_board=state.dispatch(&mut scope,&current,"research/select",Some(&json!({"projectId":e.id,"generation":e.generation.to_string()})))?;
        assert_eq!(empty_board["snapshot"]["progress"]["tasks"],json!([]));
        assert!(!empty.root().join("schedule").exists());
        state.clear(&mut scope,&current)?;Ok(())
    }

    #[test]
    fn actual_native_webview_research_reference_evidence_rejects_old_generation()->Result<()>{
        let tmp=tempfile::tempdir()?;let library=tmp.path().join("library");let studies=tmp.path().join("studies");
        let mut lib=litshop_core::Library::open(&library)?;
        let project=StudyProject::create(&studies,&library,"Evidence fixture","")?;
        let mut p=project.snapshot()?;
        for i in 0..17{let id=lib.create(&format!("Fixture reference {i}"))?;p=project.link(p.generation,LiteratureSnapshot::from_manifest(&lib.load(&id)?)?)?;}
        let mut scope=ReadScope::open(&library,Some(&studies))?;let mut state=NativeWebviewResearch::new(&scope);let live=||true;
        state.dispatch(&mut scope,&live,"research",None)?;
        let board=state.dispatch(&mut scope,&live,"research/select",Some(&json!({"projectId":p.id,"generation":p.generation.to_string()})))?;
        let rev=board["snapshot"]["revision"].as_u64().unwrap();
        let mut q=json!({"projectId":p.id,"generation":p.generation.to_string(),"viewRevision":rev,"selection":"references","offset":0});
        let a=state.dispatch(&mut scope,&live,"research/evidence",Some(&q))?;assert_eq!(a["total"],17);assert_eq!(a["rows"].as_array().unwrap().len(),16);assert_eq!(a["nextOffset"],16);
        merge(&mut q,json!({"offset":16}));let b=state.dispatch(&mut scope,&live,"research/evidence",Some(&q))?;assert_eq!(b["rows"].as_array().unwrap().len(),1);assert!(b.get("nextOffset").is_none());
        let new=lib.create("Later reference")?;project.link(p.generation,LiteratureSnapshot::from_manifest(&lib.load(&new)?)?)?;
        assert!(state.dispatch(&mut scope,&live,"research/evidence",Some(&q)).is_err());
        state.clear(&mut scope,&live)?;Ok(())
    }

    fn retained_fixture(
        env:&str,name:&str
    )->Result<(std::path::PathBuf,Value,BTreeMap<std::path::PathBuf,String>)>{
        use std::path::{Path,PathBuf};
        let root=PathBuf::from(std::env::var_os(env).context("No explicit completed synthetic fixture root")?);
        ensure!(root.is_absolute()&&root.canonicalize()?==root&&root.file_name().and_then(|v|v.to_str())==Some(name),"Not the exact controlled fixture type");
        let marker:Value=serde_json::from_slice(&std::fs::read(root.join(".litshop-preview.json"))?)?;
        let receipt:Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
        let complete:Value=serde_json::from_slice(&std::fs::read(root.join("live-complete.json"))?)?;
        ensure!(marker==json!({"version":1,"purpose":"litshop-dev-preview"})&&receipt["syntheticTestOnly"]==true&&receipt["actualLocalAcp"]==true&&receipt["actualChildProcessesReaped"]==true&&complete==json!({"stage":"verified","actualChildProcessesReaped":true}),"No exact successfully reaped fixture receipt");
        fn digest(path:&Path)->Result<String>{
            let m=std::fs::symlink_metadata(path)?;ensure!(m.is_file()&&!m.file_type().is_symlink()&&m.len()<=8*1024*1024,"Unsuitable synthetic fixture member");
            Ok(hex::encode(Sha256::digest(std::fs::read(path)?)))
        }
        fn walk(path:&Path,depth:u32,files:&mut BTreeMap<PathBuf,String>)->Result<()>{
            ensure!(depth<=3&&files.len()<256,"Synthetic archive inventory bound");
            for entry in std::fs::read_dir(path)?{let entry=entry?;let ty=entry.file_type()?;
                ensure!(!ty.is_symlink(),"Unexpected synthetic archive link");
                if ty.is_dir(){walk(&entry.path(),depth+1,files)?;}
                else if ty.is_file()&&entry.path().extension().and_then(|v|v.to_str())==Some("json"){files.insert(entry.path(),digest(&entry.path())?);}
            }Ok(())
        }
        let project=receipt["projectId"].as_str().filter(|v|id(v)).context("Actual fixture project UUID")?;
        let study=root.join("studies").join(project);let mut files=BTreeMap::new();
        for path in [root.join("fixture.json"),root.join("live-complete.json"),study.join("study.json"),study.join("schedule/study-scheduler.sqlite3")]{files.insert(path.clone(),digest(&path)?);}
        let graph=study.join("prompt-graphs.sqlite3");if graph.is_file(){files.insert(graph.clone(),digest(&graph)?);}
        for path in [root.join("config/litshop/turn-transcripts-v1"),root.join("config/litshop/turn-telemetry-v1")]{walk(&path,0,&mut files)?;}
        ensure!(files.len()>6,"No actual retained archive");
        Ok((root,receipt,files))
    }

    #[test]
    #[ignore="requires exact already reaped real five-child synthetic ACP fixture"]
    fn actual_native_webview_research_retained_five_child_dag_and_archives()->Result<()>{
        let (root,receipt,before)=retained_fixture("LITSHOP_APPROVED_DAG_FIXTURE_ROOT","litshop-task-runtime-fixture-approved")?;
        assert_eq!(receipt["childCount"],5);assert_eq!(receipt["peakConcurrency"],2);
        let project=receipt["projectId"].as_str().context("Project")?;let generation=receipt["projectGeneration"].as_u64().context("Generation")?;
        let main_id=receipt["mainConversationId"].as_str().context("Main")?;
        let children=receipt["children"].as_array().context("Child receipts")?;
        assert_eq!(children.len(),5);
        let mut scope=ReadScope::open(&root.join("library"),Some(&root.join("studies")))?.with_reviewed_progress_archive_base(&root.join("config/litshop"))?;
        let mut state=NativeWebviewResearch::new(&scope);let current=||true;
        let index=state.dispatch(&mut scope,&current,"research",None)?;
        assert!(index["projects"].as_array().unwrap().iter().any(|x|x["id"]==project&&x["generation"]==generation.to_string()));
        let select=json!({"projectId":project,"generation":generation.to_string()});
        let selected=state.dispatch(&mut scope,&current,"research/select",Some(&select))?;
        let rev=selected["snapshot"]["revision"].as_u64().context("Board revision")?;
        let rows=selected["snapshot"]["progress"]["tasks"].as_array().context("Actual board")?;
        assert_eq!(rows.len(),5);assert_eq!(selected["snapshot"]["progress"]["taskCounts"],json!({"done":5,"total":5}));
        for child in children{
            let task=child["id"].as_str().context("Child")?;let run=child["run"].as_str().context("Run")?;
            assert_eq!(child["status"],"succeeded");
            let row=rows.iter().find(|r|r["id"]==task).context("Child on actual board")?;
            assert_eq!(row["status"],"completed");assert_eq!(row["dependencies"],child["dependencies"]);
            assert_eq!(row["lastAttemptId"],run);assert_eq!(row["actualAgent"]["role"],child["role"]);
            assert_eq!(row["permanentTitle"],child["titleCommitted"]);assert_eq!(row["latestTurn"]["turn"],child["physicalTurn"]);
        }
        let q=json!({"projectId":project,"generation":generation.to_string(),"revision":rev});
        let coordinator=state.dispatch(&mut scope,&current,"research/coordinator",Some(&q))?;
        assert_eq!(coordinator["main"]["conversationId"],main_id);assert_eq!(coordinator["main"]["delegations"].as_array().unwrap().len(),5);
        let mut main_history=q.clone();merge(&mut main_history,json!({"conversationId":main_id,"mainRevision":coordinator["main"]["revision"]}));
        let main=state.dispatch(&mut scope,&current,"research/coordinator-history",Some(&main_history))?;
        assert_eq!(main["availability"],"available");assert!(!main["turns"].as_array().unwrap().is_empty());
        let mut events=q.clone();merge(&mut events,json!({"afterSequence":"0"}));
        let batch=state.dispatch(&mut scope,&current,"research/events",Some(&events))?;
        assert_eq!(batch["highWaterSequence"],rev.to_string());
        assert_eq!(batch["events"].as_array().unwrap().iter().filter(|r|r["kind"]==6).count(),5);
        for child in children{
            let task=child["id"].as_str().context("Child")?;let run=child["run"].as_str().context("Run")?;
            let task_view=state.dispatch(&mut scope,&current,"research/task",Some(&json!({"projectId":project,"taskId":task,"revision":rev})))?;
            assert_eq!(task_view["snapshot"]["progress"]["attempts"][0]["id"],run);
            let mut request=q.clone();merge(&mut request,json!({"taskId":task,"attemptId":run}));
            let history=state.dispatch(&mut scope,&current,"research/task-history",Some(&request))?;
            assert_eq!(history["availability"],"available");assert_eq!(history["totalTurns"],1);
            assert!(history["turns"][0]["assistantText"].as_str().is_some_and(|x|!x.is_empty()));
            assert!(history["turns"][0]["metrics"].is_object());
            let text=history.to_string();for field in ["sessionEpoch","callSha256","telemetryId","profileId","viewId","scheduleSha256"]{assert!(!text.contains(field));}
            state.dispatch(&mut scope,&current,"research/select",Some(&select))?;
        }
        state.clear(&mut scope,&current)?;drop(scope);
        // The same genuine reaped Coordinator and task, through the actual
        // unified serial dispatcher and optional host-only receipt lane.
        use crate::native_webview_read::{NativeWebviewReadDispatcher,NativeWebviewMethod,NativeWebviewTaskSelection};
        use crate::native_webview_library::NativeWebviewLocale;
        let mut dispatcher=NativeWebviewReadDispatcher::new(ReadScope::open(&root.join("library"),Some(&root.join("studies")))?
            .with_reviewed_progress_archive_base(&root.join("config/litshop"))?,NativeWebviewLocale::EnUs);
        dispatcher.enable_task_selection_receipts(&current)?;
        dispatcher.dispatch(&current,NativeWebviewMethod::Get,"research",None)?;
        dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/select",Some(&serde_json::to_vec(&select)?))?;
        assert!(dispatcher.take_task_selection(&current).is_none());
        dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/coordinator",Some(&serde_json::to_vec(&q)?))?;
        let main_selection=dispatcher.take_task_selection(&current).context("Actual Coordinator receipt")?;
        assert_eq!(main_selection.public_selection(),json!({"kind":"coordinator","projectId":project,"generation":generation.to_string(),"viewRevision":rev,"conversationId":main_id,"mainRevision":coordinator["main"]["revision"]}));
        assert!(matches!(main_selection.target(),NativeWebviewTaskSelection::Coordinator{root:project_root,..} if project_root==&root.join("studies").join(project)));
        let admitted=main_selection.claim(&root.join("library"),&current)?;
        // The actual exact participant handoff read can be the last read of
        // explicit native selection, including a genuine empty handoff list.
        let mut handoff=q.clone();merge(&mut handoff,json!({"participantId":main_id,"participantKind":"coordinator"}));
        dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/handoffs",Some(&serde_json::to_vec(&handoff)?))?;
        assert!(admitted.verify_current(&root.join("library")).is_err());
        let fresh=dispatcher.take_task_selection(&current).context("Exact Coordinator handoff refresh")?;
        assert_eq!(fresh.public_selection(),admitted.public_selection());
        let admitted=fresh.claim(&root.join("library"),&current)?;
        let task=children[0]["id"].as_str().context("Actual task")?;
        dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/task",Some(&serde_json::to_vec(&json!({"projectId":project,"taskId":task,"revision":rev}))?))?;
        assert!(admitted.verify_current(&root.join("library")).is_err());
        let task_selection=dispatcher.take_task_selection(&current).context("Actual task receipt")?;
        assert_eq!(task_selection.public_selection()["taskId"],task);
        dispatcher.retire();assert!(task_selection.verify_current(&root.join("library")).is_err());
        drop(dispatcher);
        let (_,after_receipt,after)=retained_fixture("LITSHOP_APPROVED_DAG_FIXTURE_ROOT","litshop-task-runtime-fixture-approved")?;
        assert_eq!(receipt,after_receipt);assert_eq!(before,after,"Native read must not mutate actual fixture archive or scheduler");Ok(())
    }

    #[test]
    #[ignore="requires exact already reaped real Native graph signal fixture"]
    fn actual_native_webview_research_retained_graph_signal_and_both_handoffs()->Result<()>{
        let (root,receipt,before)=retained_fixture("LITSHOP_NATIVE_GRAPH_SIGNAL_FIXTURE_ROOT","litshop-graph-signal-fixture-native")?;
        assert_eq!(receipt["actualBoardSignalProjectionVerified"],true);
        let project=receipt["projectId"].as_str().context("Project")?;let generation=receipt["projectGeneration"].as_u64().context("Generation")?;
        let src=receipt["sourceTaskId"].as_str().context("Source task")?;let dst=receipt["targetTaskId"].as_str().context("Target task")?;
        let source_attempt=receipt["sourceAttemptId"].as_str().context("Source attempt")?;let target_attempt=receipt["targetAttemptId"].as_str().context("Target attempt")?;
        let original=&receipt["signal"];let event=original["event_id"].as_str().context("Signal event")?;
        let mut scope=ReadScope::open(&root.join("library"),Some(&root.join("studies")))?.with_reviewed_progress_archive_base(&root.join("config/litshop"))?;
        let mut state=NativeWebviewResearch::new(&scope);let current=||true;
        state.dispatch(&mut scope,&current,"research",None)?;let select=json!({"projectId":project,"generation":generation.to_string()});
        let selected=state.dispatch(&mut scope,&current,"research/select",Some(&select))?;
        let rev=selected["snapshot"]["revision"].as_u64().context("Board revision")?;
        assert_eq!(Some(rev),receipt["scheduleHighWater"].as_u64());
        let q=json!({"projectId":project,"generation":generation.to_string(),"revision":rev});
        let mut events=q.clone();merge(&mut events,json!({"afterSequence":"0"}));
        let batch=state.dispatch(&mut scope,&current,"research/events",Some(&events))?;
        let signals=batch["signals"].as_array().context("Signal stream")?;
        assert_eq!(signals.len(),1);let r=&signals[0];
        assert_eq!(r["eventId"],event);assert_eq!(r["sequence"],original["sequence"].as_u64().unwrap().to_string());
        assert_eq!(r["sourceTaskId"],src);assert_eq!(r["targetTaskId"],dst);assert_eq!(r["sourceAttemptId"],source_attempt);assert_eq!(r["receiveAttemptId"],target_attempt);
        assert_eq!(r["summary"],original["summary"]);assert_eq!(r["route"]["outputPort"],original["route"]["route"]["output_port"]);assert_eq!(r["route"]["inputSlot"],original["route"]["route"]["input_slot"]);
        assert_eq!(r["route"]["graphRevision"],original["route"]["route"]["graph_revision"].as_u64().unwrap().to_string());
        assert_eq!(r["route"]["protocol"],original["route"]["origin"]["protocol"]);assert_eq!(r["route"]["sourceTurn"],original["route"]["origin"]["turn"].as_u64().unwrap().to_string());
        assert_eq!(r["route"]["schemaKind"],2);assert_eq!(r["route"]["schemaVersion"],1);
        let mut projected=Vec::new();
        for (task,attempt,direction) in [(src,source_attempt,"outgoing"),(dst,target_attempt,"incoming")]{
            state.dispatch(&mut scope,&current,"research/task",Some(&json!({"projectId":project,"taskId":task,"revision":rev})))?;
            let mut request=q.clone();merge(&mut request,json!({"participantId":task,"participantKind":"task"}));
            let history=state.dispatch(&mut scope,&current,"research/handoffs",Some(&request))?;
            let row=history["rows"].as_array().unwrap().iter().find(|r|r["eventId"]==event).context("Actual dual signal row")?;
            assert_eq!(row["direction"],direction);assert_eq!(row["state"],"api_admitted");assert_eq!(row["route"],r["route"]);
            assert_eq!(row["source"]["location"],"exact");assert_eq!(row["target"]["location"],"exact");
            let mut detail=request;merge(&mut detail,json!({"eventId":event}));let payload=state.dispatch(&mut scope,&current,"research/handoff-detail",Some(&detail))?;
            assert_eq!(payload["eventId"],event);assert_eq!(payload["references"],json!([]));assert_eq!(payload["artifacts"],json!([]));
            let mut archived=q.clone();merge(&mut archived,json!({"taskId":task,"attemptId":attempt}));
            assert_eq!(state.dispatch(&mut scope,&current,"research/task-history",Some(&archived))?["availability"],"available");
            projected.push(row["endpointWitness"].clone());state.dispatch(&mut scope,&current,"research/select",Some(&select))?;
        }
        assert_eq!(projected[0],projected[1],"Same original event yields same host witness");
        let rendered=batch.to_string();for field in ["sessionEpoch","sourceSessionEpoch","permitSequence","callSha256","payloadSha256","graphDigest"]{assert!(!rendered.contains(field));}
        state.clear(&mut scope,&current)?;drop(scope);
        use crate::native_webview_read::{NativeWebviewReadDispatcher,NativeWebviewMethod};
        use crate::native_webview_library::NativeWebviewLocale;
        let mut dispatcher=NativeWebviewReadDispatcher::new(ReadScope::open(&root.join("library"),Some(&root.join("studies")))?
            .with_reviewed_progress_archive_base(&root.join("config/litshop"))?,NativeWebviewLocale::EnUs);
        dispatcher.enable_task_selection_receipts(&current)?;
        dispatcher.dispatch(&current,NativeWebviewMethod::Get,"research",None)?;
        for (actor,other) in [(src,dst),(dst,src)]{
            dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/select",Some(&serde_json::to_vec(&select)?))?;
            dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/task",Some(&serde_json::to_vec(&json!({"projectId":project,"taskId":actor,"revision":rev}))?))?;
            let selection=dispatcher.take_task_selection(&current).context("Actual selected signal actor")?;
            let mut wrong=q.clone();merge(&mut wrong,json!({"participantId":other,"participantKind":"task"}));
            assert!(dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/handoffs",Some(&serde_json::to_vec(&wrong)?)).is_err());
            assert!(dispatcher.take_task_selection(&current).is_none());
            assert!(selection.verify_current(&root.join("library")).is_err());
            let mut valid=q.clone();merge(&mut valid,json!({"participantId":actor,"participantKind":"task"}));
            dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/handoffs",Some(&serde_json::to_vec(&valid)?))?;
            let refreshed=dispatcher.take_task_selection(&current).context("Actual same-actor handoff receipt")?;
            assert_eq!(selection.public_selection(),refreshed.public_selection());
            merge(&mut valid,json!({"eventId":event}));
            dispatcher.dispatch(&current,NativeWebviewMethod::Post,"research/handoff-detail",Some(&serde_json::to_vec(&valid)?))?;
            assert!(refreshed.verify_current(&root.join("library")).is_err());
            let detail=dispatcher.take_task_selection(&current).context("Actual same-actor handoff detail receipt")?;
            assert_eq!(detail.public_selection(),selection.public_selection());
            assert_eq!(detail.public_selection()["taskId"],actor);
        }
        dispatcher.retire();drop(dispatcher);
        let (_,after_receipt,after)=retained_fixture("LITSHOP_NATIVE_GRAPH_SIGNAL_FIXTURE_ROOT","litshop-graph-signal-fixture-native")?;
        assert_eq!(receipt,after_receipt);assert_eq!(before,after);Ok(())
    }

    #[test]
    #[ignore="requires successfully completed controlled real ACP coordinator fixture"]
    fn actual_native_webview_research_coordinator_and_visible_archive_fixture()->Result<()>{
        use std::path::PathBuf;
        let root=PathBuf::from(std::env::var_os("LITSHOP_COORDINATOR_FIXTURE_ROOT").context("No explicit verified ACP fixture")?);
        ensure!(root.is_absolute()&&root.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("litshop-coordinator-fixture-")),"Not the controlled Coordinator fixture");
        let receipt:Value=serde_json::from_slice(&std::fs::read(root.join("fixture.json"))?)?;
        ensure!(receipt["actualLocalAcp"]==true&&receipt["syntheticTestOnly"]==true&&receipt["childrenDispatched"]==false,"Fixture has no genuine ACP receipt");
        let project=receipt["projectId"].as_str().context("Project")?;let generation=receipt["projectGeneration"].as_u64().context("Generation")?;
        let main_id=receipt["mainConversationId"].as_str().context("Main")?;
        let mut scope=ReadScope::open(&root.join("library"),Some(&root.join("studies")))?.with_reviewed_progress_archive_base(&root.join("config/litshop"))?;
        let mut state=NativeWebviewResearch::new(&scope);let current=||true;
        state.dispatch(&mut scope,&current,"research",None)?;
        let selected=state.dispatch(&mut scope,&current,"research/select",Some(&json!({"projectId":project,"generation":generation.to_string()})))?;
        let revision=selected["snapshot"]["revision"].as_u64().context("Board revision")?;
        assert_eq!(selected["snapshot"]["progress"]["tasks"].as_array().unwrap().len(),5);
        let q=json!({"projectId":project,"generation":generation.to_string(),"revision":revision});
        let coordinator=state.dispatch(&mut scope,&current,"research/coordinator",Some(&q))?;
        assert_eq!(coordinator["main"]["conversationId"],main_id);assert_eq!(coordinator["main"]["title"],"实证协调");assert_eq!(coordinator["main"]["delegations"].as_array().unwrap().len(),5);
        let mut history=q.clone();merge(&mut history,json!({"conversationId":main_id,"mainRevision":coordinator["main"]["revision"]}));
        let a=state.dispatch(&mut scope,&current,"research/coordinator-history",Some(&history))?;
        assert_eq!(a["availability"],"available");assert!(!a["turns"].as_array().unwrap().is_empty());
        let mut event=q;merge(&mut event,json!({"afterSequence":"0"}));let actual=state.dispatch(&mut scope,&current,"research/events",Some(&event))?;
        assert_eq!(actual["includesCoordinator"],true);assert!(actual["events"].as_array().unwrap().iter().any(|r|r["kind"]==21));
        state.clear(&mut scope,&current)?;Ok(())
    }
}

fn enum_text(n:i32,items:&[&'static str])->Result<&'static str>{items.get(n as usize).copied().filter(|v|!v.is_empty()).ok_or_else(unavailable)}
impl NativeWebviewResearch{
    fn evidence(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>)->Result<Value>{
        let m=object(body,&["projectId","generation","viewRevision","selection","offset"],&[])?;
        let h=self.held.as_ref().ok_or_else(stale)?;let wire=h.scope()?.clone();
        if h.selected.is_some()||identifier(m,"projectId")?!=wire.project_id||decimal(m,"generation",false)?!=wire.project_generation||revision(m,"viewRevision")?!=h.revision()?{return Err(stale())}
        let selection=match string(m,"selection")?{"references"=>1,"claims"=>2,_=>return Err(invalid())};
        let offset=m.get("offset").and_then(Value::as_u64).and_then(|n|u32::try_from(n).ok()).ok_or_else(invalid)?;
        let session=self.session.as_ref().ok_or_else(stale)?;
        let Reply::ResearchEvidencePage(page)=rpc(scope,current,self.epoch,Op::ReadResearchEvidence(ReadResearchEvidence{progress_session:session.clone(),scope:Some(wire.clone()),selection,offset,limit:16}))?else{return Err(unavailable())};
        ensure!(page.scope.as_ref()==Some(&wire)&&page.offset==offset,"Evidence page changed");
        let rows=match page.rows.ok_or_else(unavailable)?{
            research_evidence_page::Rows::References(rows) if selection==1=>rows.rows.into_iter().map(|r|{
                let association=enum_text(r.association,&["","attached_exact","missing","detached","exact_unavailable"])?;
                let verification=r.verification.as_ref().map(|v|->Result<Value>{
                    ensure!(association=="attached_exact"&&v.unit_revision==r.unit_revision,"Evidence verification scope changed");
                    Ok(json!({"unitRevision":v.unit_revision.to_string(),"bibliography":enum_text(v.bibliography,&["","pending_record","claimed_unconfirmed","metadata_match","conflict","insufficient_evidence"])?,"original":enum_text(v.original,&["","not_established","limited_html_integrity","integrity_conflict"])?,"officialReceipts":v.official_receipts,"htmlOriginals":v.html_originals,"updatedMs":v.updated_ms.and_then(time)}))
                }).transpose()?;
                Ok(json!({"referenceId":r.reference_id,"referenceGeneration":r.reference_generation.to_string(),"unitId":r.unit_id,"unitRevision":r.unit_revision.to_string(),"title":r.title,"doi":r.doi,"association":association,"verification":verification,"claimCount":r.claim_count}))
            }).collect::<Result<Vec<_>>>()?,
            research_evidence_page::Rows::Claims(rows) if selection==2=>rows.rows.into_iter().map(|r|{
                let locator=match r.locator.ok_or_else(unavailable)?{
                    claim_evidence_row::Locator::Plaintext(v)=>json!({"kind":"plaintext","attachmentVersion":v.attachment_version.to_string(),"offset":v.offset.to_string(),"length":v.length}),
                    claim_evidence_row::Locator::Pdf(v)=>json!({"kind":"pdf","attachmentVersion":v.attachment_version.to_string(),"page":v.page}),
                };
                Ok(json!({"sequence":r.sequence.to_string(),"revision":r.revision.to_string(),"projectGeneration":r.project_generation.to_string(),"referenceId":r.reference_id,"unitId":r.unit_id,"unitRevision":r.unit_revision.to_string(),"sourceTitle":r.source_title,"sourceDoi":r.source_doi,"locator":locator,"sourceAvailability":enum_text(r.source_availability,&["","current_exact_manifest","historical_locator_metadata_only","unresolved"])?,"claimPreview":r.claim_preview,"state":enum_text(r.state,&["","assessed","unassessed"])?,"grade":r.grade.map(|v|enum_text(v,&["","supported","partial","contradicted","insufficient","unassessed"])).transpose()?,"reasonPreview":r.reason_preview,"unavailable":r.unavailable.map(|v|enum_text(v,&["","source_unavailable","owner_cancelled","dispatch_uncertain","invalid_reply"])).transpose()?,"observedTurn":r.observed_turn.map(|v|v.to_string())}))
            }).collect::<Result<Vec<_>>>()?,
            _=>return Err(stale())
        };
        let end=offset.checked_add(u32::try_from(rows.len())?).ok_or_else(unavailable)?;
        ensure!(rows.len()<=16&&end<=page.total&&page.next_offset==(end<page.total).then_some(end)&&(end==page.total||rows.len()==16),"Evidence page cursor changed");
        output(json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"viewRevision":h.revision()?,"selection":if selection==1{"references"}else{"claims"},"offset":offset,"total":page.total,"rows":rows,"nextOffset":page.next_offset}))
    }
}

fn signal_route(r:&ResearchHandoffRoute)->Result<Value>{
    let port=|p:&str|!p.is_empty()&&p.len()<=64&&p.as_bytes()[0].is_ascii_lowercase()&&p.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_');
    ensure!(port(&r.output_port)&&port(&r.input_slot)&&r.graph_revision>0&&(1..=7).contains(&r.schema_kind)&&r.schema_version==1&&r.source_turn>0,"Invalid signal route");
    Ok(json!({"outputPort":r.output_port,"inputSlot":r.input_slot,"graphRevision":r.graph_revision.to_string(),"schemaKind":r.schema_kind,"schemaVersion":r.schema_version,"sourceTurn":r.source_turn.to_string(),"protocol":enum_text(r.origin_protocol,&["","native","xml"])?}))
}
fn read_signals(scope:&mut ReadScope,current:&dyn Fn()->bool,epoch:Uuid,session:&str,wire:&ResearchProgressScope,after:u64,high:u64,events:&[Value])->Result<Vec<Value>>{
    // An uninitialized project has no scheduler journal or routed events.
    if wire.schedule_revision.is_none(){return Ok(vec![])}
    let mut cursor=after;let mut last=after;let mut rows=Vec::new();let mut seen=BTreeSet::new();
    let structural=events.iter().filter_map(|v|v.get("sequence").and_then(Value::as_str)).collect::<BTreeSet<_>>();
    for _ in 0..128{
        let Reply::BoardSignalsPage(p)=rpc(scope,current,epoch,Op::ReadBoardSignals(ReadBoardSignals{progress_session:session.to_owned(),scope:Some(wire.clone()),after_sequence:cursor,limit:LIMIT}))?else{return Err(unavailable())};
        ensure!(p.scope.as_ref()==Some(wire)&&p.after_sequence==cursor&&p.high_water_sequence==high,"Signal page changed");
        for row in p.rows{
            let a=row.source.as_ref().ok_or_else(unavailable)?;let b=row.target.as_ref().ok_or_else(unavailable)?;
            ensure!(rows.len()+events.len()<4096&&row.sequence>last&&row.sequence<=high&&!structural.contains(row.sequence.to_string().as_str())&&id(&row.event_id)&&seen.insert(row.event_id.clone())&&row.project_generation==wire.project_generation&&a.kind==1&&b.kind==1&&a.participant_id!=b.participant_id&&a.revision>0&&a.revision<=row.sequence&&b.revision>0&&b.revision<=row.sequence&&id(&a.participant_id)&&id(&b.participant_id)&&row.detail.is_none()&&row.direction==2,"Invalid signal event");
            let attempt=a.attempt_id.as_ref().filter(|v|id(v)).ok_or_else(unavailable)?;last=row.sequence;
            rows.push(json!({"eventId":row.event_id,"sequence":row.sequence.to_string(),"generation":row.project_generation.to_string(),"timeMs":time(row.created_ms).ok_or_else(unavailable)?,"sourceTaskId":a.participant_id,"sourceTaskRevision":a.revision.to_string(),"sourceAttemptId":attempt,"targetTaskId":b.participant_id,"targetTaskRevision":b.revision.to_string(),"receiveAttemptId":row.receive_attempt_id,"summary":row.summary,"route":signal_route(row.route.as_ref().ok_or_else(unavailable)?)?}));
        }
        if let Some(n)=p.next_after_sequence{ensure!(n>cursor&&n<=high,"Signal cursor changed");cursor=n;}else{return Ok(rows)}
    }
    Err(unavailable())
}
fn received(r:&ResearchHandoffRow,target:bool,e:&ResearchHandoffEndpoint)->bool{target&&e.kind==1&&[7,8,9].contains(&r.state)&&r.receive_attempt_id.is_some()&&r.receive_session_epoch.is_some()}
fn actual_attempt<'a>(r:&'a ResearchHandoffRow,target:bool,e:&'a ResearchHandoffEndpoint)->Option<&'a str>{e.attempt_id.as_deref().or_else(||received(r,target,e).then(||r.receive_attempt_id.as_deref()).flatten())}
fn actual_epoch<'a>(r:&'a ResearchHandoffRow,target:bool,e:&'a ResearchHandoffEndpoint)->Option<&'a str>{
    e.session_epoch.as_deref().or_else(||if !target{r.route.as_ref().map(|r|r.source_session_epoch.as_str())}else if received(r,target,e)&&actual_attempt(r,target,e)==r.receive_attempt_id.as_deref(){r.receive_session_epoch.as_deref()}else{None})
}
fn archive_candidate<'a>(r:&'a ResearchHandoffRow,target:bool,e:&'a ResearchHandoffEndpoint,t:&ResearchTaskProjection)->Option<(&'a str,&'a str)>{
    let attempt=actual_attempt(r,target,e)?;let epoch=actual_epoch(r,target,e)?;
    if ![4,5,6,7,8].contains(&t.status)||t.revision<e.revision||t.times.as_ref().and_then(|t|t.last_run.as_deref())!=Some(attempt){return None}
    if target&&(r.receive_attempt_id.is_some()||r.receive_session_epoch.is_some())&&(!received(r,target,e)||r.receive_attempt_id.as_deref()!=Some(attempt)||r.receive_session_epoch.as_deref()!=Some(epoch)){return None}
    Some((attempt,epoch))
}
fn endpoint_projection(r:&ResearchHandoffRow,target:bool,e:&ResearchHandoffEndpoint,h:&Held,proofs:&BTreeMap<(String,String),(String,u64)>)->Result<Value>{
    let wire=h.scope()?;let generation=r.project_generation==wire.project_generation;
    ensure!(id(&e.participant_id)&&e.participant_id!=wire.project_id,"Invalid handoff endpoint");
    if e.kind==1{
        let task=h.tasks.iter().find(|t|t.id==e.participant_id);
        let physical=task.and_then(|t|archive_candidate(r,target,e,t).map(|(a,epoch)|(t,a,epoch))).is_some_and(|(t,a,epoch)|proofs.get(&(e.participant_id.clone(),a.to_owned())).is_some_and(|(actual,claim)|actual==epoch&&*claim>0&&*claim<=t.revision&&(if e.attempt_id.is_some(){*claim<=e.revision}else{received(r,target,e)&&*claim>e.revision})));
        let direct=actual_attempt(r,target,e).is_none()&&actual_epoch(r,target,e).is_none()&&(!target||r.receive_attempt_id.is_none()&&r.receive_session_epoch.is_none())
          &&task.is_some_and(|t|t.revision==e.revision&&t.times.as_ref().and_then(|t|t.last_run.as_deref()).is_none());
        let exact=generation&&(physical||direct);
        let role=if exact{task.and_then(|t|if physical{t.actual_attempt_agent.as_ref().and_then(|a|agent(wire,a)).and_then(|v|v.get("role").and_then(Value::as_str).map(str::to_owned))}
            else{metadata(wire,t).ok().and_then(|v|v.get("assignedRole").and_then(|a|a.get("role")).and_then(Value::as_str).map(str::to_owned))}).filter(|r|r!="coordinator")}else{None};
        let title=task.map(|t|if exact{t.permanent_title.as_deref().unwrap_or(&t.title)}else{t.title.as_str()});
        Ok(json!({"kind":"task","id":e.participant_id,"location":if exact{"exact"}else if task.is_some(){"historical"}else{"unavailable"},"title":title,"role":role}))
    }else{
        ensure!(e.kind==2,"Unknown handoff endpoint");
        let main=h.main.as_ref().filter(|m|m.conversation_id==e.participant_id);
        let exact=generation&&main.is_some_and(|m|m.revision==e.revision)&&e.session_epoch.is_none();
        let title=main.and_then(|m|if exact{m.title.as_ref().map(|t|t.value.as_str()).or_else(||m.role.as_ref().map(|r|r.name.as_str()))}else{m.role.as_ref().map(|r|r.name.as_str())});
        Ok(json!({"kind":"coordinator","id":e.participant_id,"role":"coordinator","location":if exact{"exact"}else if main.is_some(){"historical"}else{"unavailable"},"title":title}))
    }
}
fn handoff_witness(r:&ResearchHandoffRow)->Result<String>{
    let a=r.source.as_ref().ok_or_else(unavailable)?.encode_to_vec();let b=r.target.as_ref().ok_or_else(unavailable)?.encode_to_vec();
    let mut hash=Sha256::new();hash.update(format!("{}:",a.len()).as_bytes());hash.update(a);hash.update(format!("{}:",b.len()).as_bytes());hash.update(b);
    hash.update(serde_json::to_vec(&json!([r.receive_attempt_id,r.receive_session_epoch,r.admitted_turn.map(|v|v.to_string())]))?);
    if let Some(r)=&r.route{hash.update(r.encode_to_vec())}if let Some(o)=&r.owner_replacement{hash.update(o.encode_to_vec())}
    Ok(hex::encode(hash.finalize()))
}
impl NativeWebviewResearch{
    fn handoffs(&mut self,scope:&mut ReadScope,current:&dyn Fn()->bool,body:Option<&Value>,detail:bool)->Result<Value>{
        let keys=if detail{vec!["projectId","generation","revision","participantId","participantKind","eventId"]}else{vec!["projectId","generation","revision","participantId","participantKind"]};
        let m=object(body,&keys,&[])?;let h=self.held.as_ref().ok_or_else(stale)?.clone();h.matching(m,true)?;
        let wire=h.scope()?.clone();let session=self.session.as_ref().ok_or_else(stale)?.clone();
        let participant=identifier(m,"participantId")?;let kind=string(m,"participantKind")?;
        let p_kind=match kind{"task"=>{if h.selected.as_deref()!=Some(participant)||!h.tasks.iter().any(|t|t.id==participant){return Err(stale())}1},"coordinator"=>{if h.selected.is_some()||!h.main.as_ref().is_some_and(|m|m.conversation_id==participant){return Err(stale())}2},_=>return Err(invalid())};
        let mut base=json!({"projectId":wire.project_id,"generation":wire.project_generation.to_string(),"viewRevision":h.revision()?,"participant":{"kind":kind,"id":participant}});
        let read=|scope:&mut ReadScope,cursor:u64,event:Option<String>|->Result<HandoffHistoryPage>{
            let limit=if event.is_some(){1}else{LIMIT};
            let Reply::HandoffHistoryPage(page)=rpc(scope,current,self.epoch,Op::ReadHandoffHistory(ReadHandoffHistory{progress_session:session.clone(),scope:Some(wire.clone()),participant_id:participant.to_owned(),after_sequence:cursor,limit,event_id:event}))?else{return Err(unavailable())};
            ensure!(page.scope.as_ref()==Some(&wire)&&page.participant_id==participant,"Handoff view changed");Ok(page)
        };
        if detail{
            let event=identifier(m,"eventId")?;
            let issued=self.handoffs.as_ref().filter(|v|v.scope==wire&&v.participant==participant).ok_or_else(stale)?;
            let previous=issued.rows.get(event).ok_or_else(stale)?;
            let mut page=read(scope,0,Some(event.to_owned()))?;
            ensure!(page.rows.len()==1&&page.next_after_sequence.is_none(),"Invalid handoff detail page");
            let mut row=page.rows.pop().ok_or_else(stale)?;let d=row.detail.take().ok_or_else(stale)?;
            // Compare the entire typed retained row, not just its event UUID or
            // display summary; epochs stay host-private.
            if &row!=previous||d.references.len()!=row.reference_count as usize||d.artifacts.len()!=row.artifact_count as usize||d.remaining_todo_ids.len()!=row.todo_count as usize{return Err(stale())}
            let refs=d.references.iter().map(|v|->Result<Value>{
                let (page,section)=match v.locator.as_ref(){Some(research_handoff_reference::Locator::PdfPage(n))=>(Some(*n),None),Some(research_handoff_reference::Locator::SectionTitle(s))=>(None,Some(s)),None=>(None,None)};
                Ok(json!({"status":enum_text(v.status,&["","attached","missing","detached"])?,"doi":v.doi,"page":page,"section":section}))
            }).collect::<Result<Vec<_>>>()?;
            let verification=d.verification.as_ref().map(|v|->Result<Value>{Ok(json!({"category":enum_text(v.category,&["","literature_authenticity","citation_support","experiment_reproduction","code_reproduction"])?,"outcome":enum_text(v.outcome,&["","supported","not_supported","inconclusive"])?,"summary":v.summary,"referenceCount":v.reference_ids.len(),"artifactCount":v.artifact_paths.len()}))}).transpose()?;
            merge(&mut base,json!({"eventId":event,"references":refs,"artifacts":d.artifacts.iter().map(|v|&v.relative_path).collect::<Vec<_>>(),"todoCount":d.remaining_todo_ids.len(),"verification":verification}));
            return output(base)
        }
        self.handoffs=None;
        if wire.schedule_revision.is_none(){return Err(stale())}
        let mut cursor=0;let mut last=0;let mut raw=Vec::new();let mut seen=BTreeSet::new();let mut more=false;
        for _ in 0..8{
            let page=read(scope,cursor,None)?;
            for row in page.rows{
                let own=match row.direction{1=>row.target.as_ref(),2=>row.source.as_ref(),_=>None}.ok_or_else(stale)?;
                ensure!(own.kind==p_kind&&own.participant_id==participant&&row.detail.is_none()&&id(&row.event_id)&&seen.insert(row.event_id.clone())&&row.sequence>last&&row.sequence<=wire.schedule_revision.unwrap_or(0)&&raw.len()<ROWS,"Invalid handoff row");
                last=row.sequence;raw.push(row);
            }
            more=page.next_after_sequence.is_some();
            if let Some(n)=page.next_after_sequence{ensure!(n>cursor,"Handoff cursor changed");cursor=n}else{break}
        }
        let mut candidates=BTreeSet::new();let mut proofs=BTreeMap::new();
        for r in &raw{if r.project_generation!=wire.project_generation{continue}for (target,e) in [(false,r.source.as_ref()),(true,r.target.as_ref())]{
            let Some(e)=e.filter(|e|e.kind==1)else{continue};
            let Some(task)=h.tasks.iter().find(|t|t.id==e.participant_id)else{continue};
            if let Some((a,_))=archive_candidate(r,target,e,task){if candidates.len()<16{candidates.insert((e.participant_id.clone(),a.to_owned()));}}
        }}
        if self.cap(scope,current)?.research_task_history{
            for (task_identity,attempt_id) in candidates{
                let proof=(||->Result<(String,u64)>{
                    let attempts=read_attempts(scope,current,self.epoch,&session ,&wire,&task_identity)?;
                    let a=attempts.rows.iter().find(|a|a.attempt_id==attempt_id&&[4,5,6,7,8].contains(&a.status)).ok_or_else(stale)?;
                    let Reply::TaskHistoryPage(page)=rpc(scope,current,self.epoch,Op::ReadTaskHistory(ReadTaskHistory{progress_session:session.clone(),scope:Some(wire.clone()),task_id:task_identity.clone(),attempt_id:attempt_id.clone(),expected_claim_revision:a.claim_revision,cursor:None,limit:1}))?else{return Err(unavailable())};
                    ensure!(page.scope.as_ref()==Some(&wire)&&page.task_id==task_identity&&page.attempt_id==attempt_id&&page.claim_revision==a.claim_revision&&page.availability==1,"Archive endpoint proof unavailable");
                    Ok((page.session_epoch.filter(|v|id(v)).ok_or_else(stale)?,a.claim_revision))
                })();
                if let Ok(p)=proof{proofs.insert((task_identity,attempt_id),p);}
                ensure!(current(),"Native research owner retired");
            }
        }
        let mut rows=Vec::new();let mut retained=BTreeMap::new();
        for r in raw{
            let a=r.source.as_ref().ok_or_else(unavailable)?;let b=r.target.as_ref().ok_or_else(unavailable)?;
            let replacement=r.owner_replacement.as_ref().map(|o|->Result<Value>{
                ensure!(o.owner_reviewed&&[4,5,6,7].contains(&o.archived_source_status)&&r.route.is_none()&&r.kind==7&&a.kind==1&&b.kind==1&&a.attempt_id.is_some()&&b.attempt_id.is_none()&&a.revision<r.sequence&&b.revision==r.sequence,"Invalid replacement handoff");
                Ok(json!({"ownerReviewed":true,"archivedSourceStatus":task_status(o.archived_source_status)?}))
            }).transpose()?;
            rows.push(json!({"eventId":r.event_id,"sequence":r.sequence.to_string(),"generation":r.project_generation.to_string(),"revision":r.revision.to_string(),"endpointWitness":handoff_witness(&r)?,"source":endpoint_projection(&r,false,a,&h,&proofs)?,"target":endpoint_projection(&r,true,b,&h,&proofs)?,"direction":enum_text(r.direction,&["","incoming","outgoing"])?,"kind":enum_text(r.kind,&["","evidence","experiment_plan","result","verification","review_request","review_feedback","phase_report"])?,"state":enum_text(r.state,&["","queued","offered","retry_pending","exhausted","host_acknowledged","uncertain","api_claimed","api_admitted","api_uncertain"])?,"summary":r.summary,"createdMs":time(r.created_ms).ok_or_else(unavailable)?,"updatedMs":time(r.updated_ms).ok_or_else(unavailable)?,"attempts":r.attempts,"referenceCount":r.reference_count,"artifactCount":r.artifact_count,"todoCount":r.todo_count,"route":r.route.as_ref().map(signal_route).transpose()?,"ownerReplacement":replacement}));
            retained.insert(r.event_id.clone(),r);
        }
        merge(&mut base,json!({"rows":rows,"hasMore":more}));let result=output(base)?;
        self.handoffs=Some(IssuedHandoffs{scope:wire,participant:participant.to_owned(),rows:retained});Ok(result)
    }
}
