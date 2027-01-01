//! Owner-reviewed replacement of one terminal ordinary leaf. One journal
//! event archives the old logical task, creates a distinct Pending task with
//! the same binding, and queues one structured owner handoff. No launch,
//! dependency retarget, graph edit, or provider permission is created.
use super::*;
use litshop_plugins::execution_result_guard::ResultGuard;

#[derive(Clone,Debug,Eq,PartialEq)]
pub struct TaskReplacementDraft {
    pub title:String,pub prompt:String,pub reason:String,pub summary:String,
    pub references:Vec<HandoffReference>,pub artifacts:Vec<HandoffArtifact>,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReplacementReceipt {
    pub project_id:String,pub project_generation:u64,pub old_task_id:String,pub old_revision:u64,
    pub old_status:TaskStatus,pub old_attempt_id:String,pub new_task_id:String,pub new_revision:u64,
    pub role:AttemptRoleReceipt,pub handoff_id:String,pub reason:String,pub sequence:u64,pub created_ms:u64,
}
/// Owner attribution accompanying the existing Handoff delivery item. The
/// source identifies archived work, NOT an actual message authored by its
/// prior Agent. This provenance is not a graph signal or a tool grant.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplacementHandoffOrigin {
    pub owner_reviewed:bool,pub replacement_sequence:u64,pub archived_source_status:TaskStatus,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskReplacementEvent {
    project_id:String,project_generation:u64,old:String,expected:u64,old_status:TaskStatus,old_attempt:String,
    new:String,title:String,prompt:String,reason:String,agent:TaskAgentChoice,role:AttemptRoleReceipt,
    handoff_id:String,handoff:HandoffSubmission,
}
impl TaskReplacementEvent{
    pub(super) fn old(&self)->&str{&self.old}
    /// The single atomic replacement event is also the original enqueue
    /// witness. Only the exact replay-derived owner attribution can retrieve
    /// its payload; an ordinary handoff cannot impersonate this origin.
    pub(super) fn into_verified_handoff(self,row:&HandoffProgressSummary)->Result<HandoffSubmission>{
        let origin=ReplacementHandoffOrigin{owner_reviewed:true,replacement_sequence:row.sequence,archived_source_status:self.old_status};
        ensure!(self.handoff_id==row.event_id&&self.project_id==row.project_id&&self.project_generation==row.project_generation
            &&row.owner_replacement.as_ref()==Some(&origin)&&row.matches_payload(&self.handoff,&None)?,"Replacement handoff differs from exact captured owner receipt");
        Ok(self.handoff)
    }
}
#[derive(Clone,Default)]
pub(super) struct TaskReplacementProjection {
    by_old:BTreeMap<String,TaskReplacementReceipt>,by_new:BTreeMap<String,String>,by_handoff:BTreeMap<String,String>,
}
/// Read-only exact owner preview; identifiers are for revision fences, not
/// labels or authority. Authored and permanent generated titles stay distinct.
#[derive(Clone,Debug,Eq,PartialEq,Serialize)]
pub struct ReplacementTaskView {
    pub id:String,pub revision:u64,pub authored_title:String,pub permanent_title:Option<String>,
    pub status:TaskStatus,pub result_usable:bool,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize)]
pub struct ReplacementTodoView {pub id:String,pub revision:u64,pub title:String,pub status:TodoStatus}
#[derive(Clone,Debug,Eq,PartialEq,Serialize)]
pub struct TaskReplacementPreview {
    pub project_id:String,pub project_generation:u64,pub schedule_revision:u64,pub graph_revision:u64,
    pub old:ReplacementTaskView,pub old_attempt_id:String,pub new_task_id:String,pub new_title:String,pub new_prompt:String,pub reason:String,
    pub role:AttemptRoleReceipt,pub dependencies:Vec<ReplacementTaskView>,pub parent:Option<ReplacementTaskView>,pub handoff_id:String,pub handoff:HandoffSubmission,
    pub remaining_todos:Vec<ReplacementTodoView>,
}
struct ReplacementEligibility{manual:File,graph_revision:u64,agent:TaskAgentChoice,role:AttemptRoleReceipt,old_attempt:String}
/// Move-only host preview. The sole StudyRunner additionally binds this to
/// its current native owner and exact reviewed profile. No serialized permit.
pub(crate) struct ReviewedTaskReplacement {
    root:PathBuf,snapshot:ProjectSnapshot,head:Head,graph_revision:u64,event:TaskReplacementEvent,preview:TaskReplacementPreview,
}
impl ReviewedTaskReplacement {
    pub(crate) fn preview(&self)->&TaskReplacementPreview{&self.preview}
    pub(crate) fn old_task_id(&self)->&str{&self.event.old}
    pub(crate) fn old_attempt_id(&self)->&str{&self.event.old_attempt}
    pub(crate) fn agent(&self)->&TaskAgentChoice{&self.event.agent}
    pub(crate) fn new_task_id(&self)->&str{&self.event.new}
    pub(crate) fn title(&self)->&str{&self.event.title}
    pub(crate) fn prompt(&self)->&str{&self.event.prompt}
    pub(crate) fn handoff(&self)->&HandoffSubmission{&self.event.handoff}
    pub(crate) fn role(&self)->&AttemptRoleReceipt{&self.event.role}
}
impl Projection {
    fn replacement_source(&self,id:&str,expected:u64)->Result<&TaskRecord>{
        let r=self.current(id,expected)?;
        ensure!(!self.resident_task(id,true)&&!self.replacements.by_old.contains_key(id)
            &&matches!(r.task.status,TaskStatus::Succeeded|TaskStatus::Failed|TaskStatus::Cancelled|TaskStatus::Interrupted)
            &&r.task.active_run.is_none()&&r.timeline.last_run.is_some()&&r.graph_pin.is_none()
            &&r.timeline.last_agent.as_ref().is_some_and(|a|a.prompt_graph.is_none()),"Replacement requires a terminal ordinary unpinned task with actual prior attempt");
        ensure!(!self.tasks.values().any(|t|t.task.status!=TaskStatus::Invalidated&&t.task.id!=id
            &&(t.task.parent_id.as_deref()==Some(id)||t.task.dependencies.iter().any(|dep|dep==id))),"Replacement has live dependents or children; explicit graph migration required");
        self.replacement_handoffs_clear(id)?;
        ensure!(r.task.assigned_agent.as_ref().is_some_and(|a|a.binding.is_some()&&r.timeline.last_agent.as_ref().is_some_and(|actual|a.matches(actual))),"Replacement requires exact retained assigned role and actual Agent");
        let role=r.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).context("Replacement actual role unavailable")?;
        ensure!(role.role.is_delegatable(),"Coordinator or nondelegatable role cannot be replaced");
        Ok(r)
    }
    pub(super) fn apply_task_replacement(&mut self,seq:u64,event:&TaskReplacementEvent)->Result<()> {
        let old=self.replacement_source(&event.old,event.expected)?;
        ensure!(valid_id(&event.project_id)&&event.project_generation>0&&event.role.project_id==event.project_id
            &&event.role.project_generation==event.project_generation&&old.task.status==event.old_status
            &&old.timeline.last_run.as_deref()==Some(event.old_attempt.as_str())
            &&old.task.assigned_agent.as_ref()==Some(&event.agent)&&old.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref())==Some(&event.role),"Replacement old attempt/profile scope differs");
        ensure!(self.coordinator.main.as_ref().is_none_or(|main|main.project_id==event.project_id&&main.conversation_id!=event.new),"Replacement research identity differs");
        litshop_plugins::lifecycle_wire::TaskDescriptor{title:event.title.clone(),summary:event.handoff.summary.clone()}.validate()?;
        bounded(&event.reason,1024,false,"replacement reason")?;
        ensure!(event.reason.trim()==event.reason&&!event.reason.chars().any(char::is_control),"Replacement reason must be plain text");
        let config=old.task.prompt_config.clone();if let Some(config)=&config{config.validate_target(&event.project_id,event.project_generation,event.role.role,&event.role.binding_id,event.role.binding_revision)?;}
        let spec=TaskSpec{title:event.title.clone(),prompt:event.prompt.clone(),dependencies:old.task.dependencies.clone(),parent_id:old.task.parent_id.clone(),prompt_config:None};
        self.check_replacement_handoff(&event.old,&event.old_attempt,event.expected,&event.new,seq,&event.handoff_id,&event.handoff)?;
        // Use the same canonical fresh-task validation and capacity bound as
        // Add. The typed replacement is the only event permitting this exact
        // inherited config and role, not a generic Add/Assign rearrangement.
        // This event did not exist in old journals: use current dependency
        // and resident exclusions even while replaying this new typed event.
        self.apply(seq,&Action::Add{id:event.new.clone(),spec},true)?;
        let successor=self.tasks.get_mut(&event.new).expect("validated successor");
        successor.task.assigned_agent=Some(event.agent.clone());successor.task.prompt_config=config;
        successor.permanent_descriptor_title=Some(event.title.clone());
        self.update(&event.old,seq,|r|r.task.status=TaskStatus::Invalidated);
        let receipt=TaskReplacementReceipt{project_id:event.project_id.clone(),project_generation:event.project_generation,old_task_id:event.old.clone(),old_revision:event.expected,
            old_status:event.old_status,old_attempt_id:event.old_attempt.clone(),new_task_id:event.new.clone(),new_revision:seq,role:event.role.clone(),handoff_id:event.handoff_id.clone(),reason:event.reason.clone(),sequence:seq,created_ms:0};
        ensure!(self.replacements.by_old.insert(event.old.clone(),receipt).is_none()&&self.replacements.by_new.insert(event.new.clone(),event.old.clone()).is_none()
            &&self.replacements.by_handoff.insert(event.handoff_id.clone(),event.old.clone()).is_none(),"Replacement receipt replay");
        self.insert_replacement_handoff(seq,&event.project_id,event.project_generation,&event.handoff_id,&event.handoff)?;
        Ok(())
    }
    pub(super) fn observe_task_replacement(&mut self,event:&TaskReplacementEvent,time:u64){
        if let Some(old)=self.tasks.get_mut(&event.old){old.timeline.invalidated_ms=Some(time);old.timeline.updated_ms=time;}
        if let Some(new)=self.tasks.get_mut(&event.new){new.timeline.created_ms=time;new.timeline.updated_ms=time;}
        if let Some(receipt)=self.replacements.by_old.get_mut(&event.old){receipt.created_ms=time;}
        self.observe_replacement_handoff(&event.handoff_id,time);
    }
    pub(super) fn replacement_for_successor(&self,id:&str)->Option<&TaskReplacementReceipt>{
        self.replacements.by_new.get(id).and_then(|old|self.replacements.by_old.get(old))
    }
    pub(super) fn replacement_for_handoff(&self,id:&str)->Option<&TaskReplacementReceipt>{
        self.replacements.by_handoff.get(id).and_then(|old|self.replacements.by_old.get(old))
    }
    pub(super) fn replacement_handoff_origin(&self,id:&str)->Option<ReplacementHandoffOrigin>{
        self.replacement_for_handoff(id).map(|r|ReplacementHandoffOrigin{owner_reviewed:true,replacement_sequence:r.sequence,archived_source_status:r.old_status})
    }
    pub(super) fn validate_archived_replacement_source(&self,record:&HandoffRecord)->Result<bool>{
        let Some(r)=self.replacement_for_handoff(&record.id) else{return Ok(false)};
        let old=self.task(&r.old_task_id)?;
        ensure!(old.task.status==TaskStatus::Invalidated&&old.task.revision==r.sequence&&old.timeline.last_run.as_deref()==Some(r.old_attempt_id.as_str())
            &&record.project_id==r.project_id&&record.project_generation==r.project_generation&&record.sequence==r.sequence
            &&record.submission.source==(HandoffEndpoint::Task{task_id:r.old_task_id.clone(),revision:r.old_revision,attempt_id:Some(r.old_attempt_id.clone())})
            &&record.submission.target==(HandoffEndpoint::Task{task_id:r.new_task_id.clone(),revision:r.new_revision,attempt_id:None}),"Archived replacement source differs from exact owner receipt");
        Ok(true)
    }
    pub(super) fn replacement_target_unedited(&self,id:&str,revision:u64)->bool{
        // Prevent silent target-revision changes before the first exact
        // owner handoff is reviewed and claimed. Explicit Cancel/Invalidate
        // still stop this pending task; a later retry does not retarget it.
        self.replacements.by_new.get(id).and_then(|old|self.replacements.by_old.get(old)).is_none_or(|r|
            revision!=r.new_revision||!self.pending_handoff_for_task_revision(id,revision))
    }
}
fn graph_without_source(project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,result_guard:&ResultGuard)->Result<u64>{
    let revision=crate::prompt_framework::PromptGraphRegistry::latest_revision(project,snapshot)?;
    if revision>0{
        let graph=crate::prompt_framework::PromptGraphRegistry::inspect_revision(project,snapshot,revision,result_guard)?;
        ensure!(!graph.tasks.iter().any(|t|t.task_id==id),"Task belongs to current graph; explicit reviewed graph migration required");
    }
    Ok(revision)
}
fn validate_role(project:&StudyProject,snapshot:&ProjectSnapshot,agent:&TaskAgentChoice,role:&AttemptRoleReceipt)->Result<()>{
    let routes=project.role_routing()?;
    let binding=routes.find(snapshot,&role.binding_id).filter(|b|!b.retired&&b.revision==role.binding_revision&&b.profile_id==agent.profile_id
        &&b.role==role.role&&b.name==role.name).context("Exact replacement role binding no longer current")?;
    ensure!(agent.binding.as_ref()==Some(&(binding.id.clone(),binding.revision))&&role.project_id==snapshot.id&&role.project_generation==snapshot.generation,"Replacement role scope changed");
    Ok(())
}
impl StudyStore {
    fn replacement_eligibility(&self,project:&StudyProject,snapshot:&ProjectSnapshot,old:&str,expected:u64,result_guard:&ResultGuard)->Result<ReplacementEligibility>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&project.try_snapshot()?==*snapshot,"Replacement project changed");
        let manual=project.lock_manual_activity(true)?;ensure!(project.manual_activity_current(&manual),"Live manual history actor must close before replacement");
        let graph_revision=graph_without_source(project,snapshot,old,result_guard)?;
        let record=self.state.replacement_source(old,expected)?;
        let agent=record.task.assigned_agent.clone().context("Replacement Agent choice unavailable")?;
        let role=record.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).cloned().context("Replacement role unavailable")?;
        validate_role(project,snapshot,&agent,&role)?;
        if let Some(config)=&record.task.prompt_config{config.validate_target(&snapshot.id,snapshot.generation,role.role,&role.binding_id,role.binding_revision)?;}
        self.state.validate_spec(old,&TaskSpec{title:record.task.title.clone(),prompt:record.task.prompt.clone(),dependencies:record.task.dependencies.clone(),parent_id:record.task.parent_id.clone(),prompt_config:None},true)?;
        let old_attempt=record.timeline.last_run.clone().context("Replacement prior attempt unavailable")?;
        ensure!(project.manual_activity_current(&manual)&&project.try_snapshot()?==*snapshot,"Replacement eligibility changed");
        Ok(ReplacementEligibility{manual,graph_revision,agent,role,old_attempt})
    }
    /// Exact eligibility only; does not invent a draft, issue a review,
    /// modify the scheduler or launch a worker. The short manual activity
    /// lock is released before returning; actual Apply always reacquires it.
    pub(crate) fn task_replacement_eligibility(&self,project:&StudyProject,snapshot:&ProjectSnapshot,old:&str,expected:u64,result_guard:&ResultGuard)->Result<(TaskAgentChoice,AttemptRoleReceipt,String)>{
        let e=self.replacement_eligibility(project,snapshot,old,expected,result_guard)?;
        Ok((e.agent,e.role,e.old_attempt))
    }
    pub(crate) fn prepare_task_replacement(&self,project:&StudyProject,snapshot:&ProjectSnapshot,old:&str,expected:u64,draft:TaskReplacementDraft,result_guard:&ResultGuard)->Result<ReviewedTaskReplacement>{
        let ReplacementEligibility{manual,graph_revision,agent,role,old_attempt}=self.replacement_eligibility(project,snapshot,old,expected,result_guard)?;
        let record=self.state.current(old,expected)?;let new=new_id();let handoff_id=new_id();
        let handoff=HandoffSubmission{idempotency_key:new_id(),source:HandoffEndpoint::Task{task_id:old.into(),revision:expected,attempt_id:Some(old_attempt.clone())},
            target:HandoffEndpoint::Task{task_id:new.clone(),revision:self.head.seq+1,attempt_id:None},kind:HandoffKind::PhaseReport,summary:draft.summary,
            references:draft.references,artifacts:draft.artifacts,remaining_todo_ids:self.state.replacement_remaining_todos(old),verification:None};
        handoff.validate_replacement_references(snapshot)?;
        let event=TaskReplacementEvent{project_id:snapshot.id.clone(),project_generation:snapshot.generation,old:old.into(),expected,old_status:record.task.status,old_attempt,
            new,title:draft.title,prompt:draft.prompt,reason:draft.reason,agent,role,handoff_id,handoff};
        result_guard.check_json(&serde_json::to_value(&event)?)?;
        self.state.clone().apply(self.head.seq+1,&Action::TaskReplacement{operation:event.clone()},true)?;
        let board=self.snapshot()?;
        let task_view=|id:&str|->Result<ReplacementTaskView>{
            let t=board.tasks.iter().find(|t|t.id==id).context("Replacement task preview changed")?;
            Ok(ReplacementTaskView{id:t.id.clone(),revision:t.revision,authored_title:t.title.clone(),permanent_title:self.state.task(id)?.permanent_descriptor_title.clone(),status:t.status,result_usable:t.result_usable})
        };
        let remaining_todos=event.handoff.remaining_todo_ids.iter().map(|id|{
            let todo=self.state.todos.get(id).context("Replacement checklist preview unavailable")?;
            Ok(ReplacementTodoView{id:todo.id.clone(),revision:todo.revision,title:todo.title.clone(),status:todo.status})
        }).collect::<Result<Vec<_>>>()?;
        let preview=TaskReplacementPreview{project_id:snapshot.id.clone(),project_generation:snapshot.generation,schedule_revision:self.head.seq,graph_revision,
            old:task_view(old)?,old_attempt_id:event.old_attempt.clone(),new_task_id:event.new.clone(),new_title:event.title.clone(),new_prompt:event.prompt.clone(),reason:event.reason.clone(),role:event.role.clone(),
            dependencies:record.task.dependencies.iter().map(|id|task_view(id)).collect::<Result<Vec<_>>>()?,parent:record.task.parent_id.as_deref().map(task_view).transpose()?,handoff_id:event.handoff_id.clone(),handoff:event.handoff.clone(),remaining_todos};
        result_guard.check_json(&serde_json::to_value(&preview)?)?;
        ensure!(project.manual_activity_current(&manual)&&project.try_snapshot()?==*snapshot,"Replacement review changed");
        Ok(ReviewedTaskReplacement{root:self.root.clone(),snapshot:snapshot.clone(),head:self.head.clone(),graph_revision,event,preview})
    }
    pub(crate) fn apply_task_replacement(&mut self,project:&StudyProject,review:ReviewedTaskReplacement,approved:bool,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<TaskReplacementReceipt>{
        self.healthy()?;ensure!(approved&&guard()&&self.root==review.root&&self.root==project.root().join("schedule")&&self.head==review.head,"Replacement review stale or denied");
        let manual=project.lock_manual_activity(true)?;
        ensure!(graph_without_source(project,&review.snapshot,&review.event.old,result_guard)?==review.graph_revision,"Replacement graph changed; review again");
        validate_role(project,&review.snapshot,&review.event.agent,&review.event.role)?;
        review.event.handoff.validate_replacement_references(&review.snapshot)?;
        let payload=serde_json::to_value(&review.event)?;result_guard.check_json(&payload)?;
        let old=review.event.old.clone();let current=||guard()&&project.manual_activity_current(&manual)&&result_guard.check_json(&payload).is_ok();
        project.try_with_reviewed_snapshot(&review.snapshot,||self.append_guarded(vec![Action::TaskReplacement{operation:review.event}],&current))?;
        self.state.replacements.by_old.get(&old).cloned().context("Committed replacement receipt unavailable")
    }
    pub(crate) fn requires_replacement_handoff(&self,task:&str)->Result<bool>{self.healthy()?;Ok(self.state.required_pending_replacement_handoff(task)?.is_some())}
    pub fn task_replacement_history(&self,task:&str)->Result<Vec<TaskReplacementReceipt>>{
        self.healthy()?;self.state.task(task)?;Ok(self.state.replacements.by_old.values().filter(|r|r.old_task_id==task||r.new_task_id==task).cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study_project::StudyAgentRole;
    fn spec(name:&str,deps:Vec<String>)->TaskSpec{TaskSpec{title:name.into(),prompt:"Original authored work".into(),dependencies:deps,parent_id:None,prompt_config:None}}
    fn draft()->TaskReplacementDraft{TaskReplacementDraft{title:"续接证据".into(),prompt:"Continue the reviewed evidence plan without replaying tools".into(),
        reason:"Owner requested a fresh continuation".into(),summary:"Review the unfinished evidence and continue independently".into(),references:vec![],artifacts:vec![]}}
    fn task(store:&StudyStore,id:&str)->StudyTask{store.snapshot().unwrap().tasks.into_iter().find(|t|t.id==id).unwrap()}
    #[test]
    fn sqlite_terminal_leaf_replacement_archives_once_and_binds_one_handoff()->Result<()>{
        let temp=tempfile::tempdir()?;let library=litshop_core::Library::open(temp.path().join("library"))?;
        let base=temp.path().join("projects");fs::create_dir(&base)?;let project=StudyProject::create(&base,library.root(),"Research","Fixture")?;
        let profile=new_id();let ps=project.declare_agent(project.snapshot()?.generation,StudyAgentRole::Executor,"Executor",&profile,"Fixture Agent")?;
        let role=ps.agent_bindings[0].clone();let agent=TaskAgentChoice{profile_id:profile.clone(),profile_revision:1,binding:Some((role.id.clone(),role.revision))};
        let actual=AttemptAgentReceipt{prompt_graph:None,profile_id:profile,profile_revision:1,profile_name:"Fixture Agent".into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),
            role:Some(AttemptRoleReceipt{project_id:ps.id.clone(),project_generation:ps.generation,binding_id:role.id.clone(),binding_revision:role.revision,role:role.role,name:role.name})};
        let control=project.root().join("schedule");fs::create_dir(&control)?;let mut store=StudyStore::create(&control,"Research","Fixture")?;
        let prereq=store.add_task(spec("Prior prerequisite",vec![]))?;
        let claim=store.claim_ready(1,&BTreeMap::from([(prereq.clone(),task(&store,&prereq).revision)]))?.remove(0);
        store.mark_running(&prereq,&claim.run_id)?;store.finish(&prereq,&claim.run_id,TaskStatus::Succeeded,"Retained prior evidence")?;
        let old=store.add_task(spec("Original task",vec![prereq.clone()]))?;
        store.assign_agent(&old,task(&store,&old).revision,agent.clone())?;
        let claim=store.claim_ready(1,&BTreeMap::from([(old.clone(),task(&store,&old).revision)]))?.remove(0);
        store.mark_running_with_agent(&old,&claim.run_id,Some(actual.clone()))?;
        let todo=store.add_todo(store.snapshot()?.revision,&old,task(&store,&old).revision,Some(claim.run_id.clone()),"Unfinished evidence",&||true)?;
        let guard=ResultGuard::default();let prepare=|s:&StudyStore|s.prepare_task_replacement(&project,&ps,&old,task(s,&old).revision,draft(),&guard);
        assert!(prepare(&store).is_err()); // never archive a live old attempt
        store.finish(&old,&claim.run_id,TaskStatus::Cancelled,"Retained partial evidence")?;
        let original=task(&store,&old);let before=store.history(0,128)?;
        let manual=crate::agent_chat_catalog::hold_manual_activity(&project)?;
        assert!(prepare(&store).is_err());drop(manual);
        let refused=prepare(&store)?;assert!(store.apply_task_replacement(&project,refused,false,&guard,&||true).is_err());
        assert_eq!(store.history(0,128)?,before);
        let dependent=store.add_task(spec("Dependent",vec![old.clone()]))?;
        assert!(prepare(&store).is_err());store.invalidate(&dependent,task(&store,&dependent).revision,"Explicit abandon dependent")?;
        let stale=prepare(&store)?;store.add_task(spec("Unrelated change",vec![]))?;
        assert!(store.apply_task_replacement(&project,stale,true,&guard,&||true).is_err());assert_eq!(task(&store,&old),original);
        let first=prepare(&store)?;let duplicate=prepare(&store)?;let new=first.new_task_id().to_owned();let old_history=store.history(0,128)?;
        let receipt=store.apply_task_replacement(&project,first,true,&guard,&||true)?;
        assert_eq!(receipt.old_attempt_id,claim.run_id);assert_eq!(receipt.old_status,TaskStatus::Cancelled);assert_eq!(receipt.new_task_id,new);
        assert!(store.apply_task_replacement(&project,duplicate,true,&guard,&||true).is_err());assert!(prepare(&store).is_err());
        let archived=task(&store,&old);let successor=task(&store,&new);
        assert_eq!(archived.status,TaskStatus::Invalidated);assert_eq!(archived.last_output,original.last_output);assert_eq!(archived.title,original.title);
        assert_eq!(successor.status,TaskStatus::Pending);assert_eq!(successor.dependencies,vec![prereq]);assert_eq!(successor.assigned_agent,Some(agent.clone()));
        assert_eq!(store.permanent_task_descriptor_title(&new)?.as_deref(),Some("续接证据"));assert!(successor.active_run.is_none());
        assert_eq!(&store.history(0,128)?[..old_history.len()],old_history.as_slice());
        assert!(store.retry(&old,archived.revision,"No ordinary reclaim").is_err());
        assert!(store.edit_task(&new,successor.revision,spec("Changed",vec![])).is_err());
        let retained=store.handoff_page(&project,&ps,&new,0,10,&guard,&||true)?.records.remove(0);
        assert_eq!(retained.id,receipt.handoff_id);assert_eq!(retained.submission.remaining_todo_ids,vec![todo]);
        assert!(store.offer_handoff(&project,&ps,&retained.id,retained.revision,&guard,&||true).is_err());
        let origin=ReplacementHandoffOrigin{owner_reviewed:true,replacement_sequence:receipt.sequence,archived_source_status:TaskStatus::Cancelled};
        let page=store.handoff_history_page(&project,&ps,&new,0,10,&guard,&||true)?;
        assert_eq!(page.records[0].owner_replacement,Some(origin.clone()));
        assert_eq!(store.state.handoff_progress_summaries()?[0].owner_replacement,Some(origin.clone()));
        // The read-only detail uses the immutable atomic replacement event,
        // not a second Enqueue row or a guessed owner marker.
        let reader=StudyScheduleBinding::open(&control)?;let captured=reader.capture_progress()?;
        let row=captured.handoffs.iter().find(|r|r.event_id==receipt.handoff_id).context("Replacement detail witness unavailable")?;
        assert_eq!(reader.handoff_payload(row,&captured.stamp)?,retained.submission);
        let mut forged=row.clone();forged.owner_replacement=None;assert!(reader.handoff_payload(&forged,&captured.stamp).is_err());
        let mut forged=row.clone();forged.owner_replacement.as_mut().unwrap().archived_source_status=TaskStatus::Succeeded;assert!(reader.handoff_payload(&forged,&captured.stamp).is_err());
        let mut forged=row.clone();forged.payload_sha256="0".repeat(64);assert!(reader.handoff_payload(&forged,&captured.stamp).is_err());
        let batch=store.prepare_pending_handoffs(&project,&ps,&new,successor.revision,&guard,&||true)?.unwrap();
        assert_eq!(batch.items().len(),1);assert_eq!(batch.items()[0].owner_replacement,Some(ReplacementHandoffOrigin{owner_reviewed:true,replacement_sequence:receipt.sequence,archived_source_status:TaskStatus::Cancelled}));
        let next=store.claim_ready(1,&BTreeMap::from([(new.clone(),successor.revision)]))?.remove(0);
        store.mark_running_with_agent(&new,&next.run_id,Some(actual.clone()))?;
        // Deterministic scheduler-only host claim, not a fabricated physical
        // provider success. Unknown outcome is consumed once, never replayed.
        let recipient=HandoffApiRecipient{task_id:new.clone(),pending_revision:successor.revision,task_revision:task(&store,&new).revision,attempt_id:next.run_id.clone(),session_epoch:new_id()};
        let claimed=store.claim_reviewed_handoff_delivery(&project,&ps,batch,recipient,new_id(),&guard,&||true)?;
        assert_eq!(claimed.claims().count(),1);store.resolve_handoff_delivery(&project,&ps,claimed,None,&||true)?;
        store.finish(&new,&next.run_id,TaskStatus::Failed,"Fixture outcome unknown")?;
        let history=store.task_replacement_history(&old)?;assert_eq!(history,vec![receipt.clone()]);assert_eq!(store.task_replacement_history(&new)?,history);
        assert!(reader.handoff_payload(row,&captured.stamp).is_err()); // exact old head stale
        let fresh=reader.capture_progress()?;let fresh_row=fresh.handoffs.iter().find(|r|r.event_id==receipt.handoff_id).unwrap();
        assert_eq!(reader.handoff_payload(fresh_row,&fresh.stamp)?,retained.submission);
        drop(store);let mut store=StudyStore::open(&control)?;
        assert_eq!(store.task_replacement_history(&old)?,vec![receipt]);assert_eq!(task(&store,&old),archived);
        assert_eq!(store.handoff_history_page(&project,&ps,&new,0,10,&guard,&||true)?.records[0].owner_replacement,Some(origin.clone()));
        assert_eq!(store.state.handoff_progress_summaries()?[0].owner_replacement,Some(origin));
        assert!(matches!(store.handoff_page(&project,&ps,&new,0,10,&guard,&||true)?.records[0].state,HandoffState::ApiUncertain{..}));
        store.retry(&new,task(&store,&new).revision,"Explicit new attempt")?;
        assert!(store.prepare_pending_handoffs(&project,&ps,&new,task(&store,&new).revision,&guard,&||true)?.is_none());
        // A still-queued replacement is different from an uncertain consumed
        // one. Cancel/retry cannot silently drop or retarget its context.
        let second=store.add_task(spec("Second original",vec![]))?;store.assign_agent(&second,task(&store,&second).revision,agent)?;
        let run=store.claim_ready(1,&BTreeMap::from([(second.clone(),task(&store,&second).revision)]))?.remove(0);
        store.mark_running_with_agent(&second,&run.run_id,Some(actual))?;store.finish(&second,&run.run_id,TaskStatus::Failed,"Partial source")?;
        let review=store.prepare_task_replacement(&project,&ps,&second,task(&store,&second).revision,draft(),&guard)?;
        let second_new=store.apply_task_replacement(&project,review,true,&guard,&||true)?.new_task_id;
        assert!(store.prepare_pending_handoffs(&project,&ps,&second_new,task(&store,&second_new).revision,&guard,&||true)?.is_some());
        store.cancel(&second_new,task(&store,&second_new).revision,"Owner stopped pending continuation")?;
        store.retry(&second_new,task(&store,&second_new).revision,"Owner requests another attempt")?;
        assert!(store.prepare_pending_handoffs(&project,&ps,&second_new,task(&store,&second_new).revision,&guard,&||true).is_err());
        Ok(())
    }
}
