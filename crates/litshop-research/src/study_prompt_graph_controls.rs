//! Exact owner-reviewed task graph pin, stored in the sole scheduler journal.
//! New registered revisions never implicitly replace saved pins or active
//! attempts. Configuration history is independent of progress/work time.
use super::*;
use crate::prompt_framework::{PromptGraphRegistry,PromptGraphAttemptReceipt,registered_task_config_digest,PromptGraphEdit,PromptGraphEditRequest,ReviewedPromptGraphConfig};
use litshop_plugins::execution_result_guard::ResultGuard;

#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedTaskGraphPin{
    pub project_id:String,pub project_generation:u64,pub graph:PromptGraphAttemptReceipt,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphPinRequest{pub task_id:String,pub expected_task_revision:u64}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct GraphPinReceipt{pub task_id:String,pub task_revision:u64,pub pin:SavedTaskGraphPin,pub changed:bool}
pub struct ReviewedTaskGraphPins{
    root:PathBuf,project:ProjectSnapshot,revision:u64,items:Vec<(GraphPinRequest,SavedTaskGraphPin)>,
}
impl ReviewedTaskGraphPins{
    pub fn revision(&self)->u64{self.revision}
    pub fn items(&self)->&[(GraphPinRequest,SavedTaskGraphPin)]{&self.items}
}
impl Projection{
    pub(super) fn apply_graph_pin(&mut self,seq:u64,id:&str,expected:u64,pin:&SavedTaskGraphPin)->Result<()>{
        let r=self.current(id,expected)?;
        ensure!(r.task.status==TaskStatus::Pending&&r.task.assigned_agent.as_ref().is_some_and(|a|a.binding.is_some())
            &&valid_id(&pin.project_id)&&pin.project_generation>0&&r.graph_pin.as_ref()!=Some(pin),"Invalid or duplicate pending task graph pin");
        pin.graph.validate()?;
        ensure!(registered_task_config_digest(&r.task)?==pin.graph.task_config_digest,"Pinned task structural configuration differs");
        ensure!(!self.pending_handoff_for_task_revision(id,expected),"Pending handoff already targets this exact task revision; cannot change graph");
        // Graph configuration has its own reviewed commit; it neither
        // edits the assigned Task nor replaces its original work admission
        // provenance. The actual claim still uses this new exact revision.
        let record=self.tasks.get_mut(id).expect("validated pending graph pin");
        record.graph_pin=Some(pin.clone());record.task.revision=seq;Ok(())
    }
}
impl StudyStore{
    pub fn task_graph_pin(&self,task:&str)->Result<Option<SavedTaskGraphPin>>{
        self.healthy()?;Ok(self.state.task(task)?.graph_pin.clone())
    }
    pub fn review_graph_pins(&self,project:&StudyProject,snapshot:&ProjectSnapshot,revision:u64,requests:Vec<GraphPinRequest>,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReviewedTaskGraphPins>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&(1..=32).contains(&requests.len())&&guard(),"Invalid graph pin review");
        project.try_with_reviewed_snapshot(snapshot,||{
            let mut seen=BTreeSet::new();let mut items=Vec::new();
            for request in requests{
                ensure!(!self.is_resident_task(&request.task_id)?,"Dedicated resident cannot have a task graph pin");
                let task=&self.state.current(&request.task_id,request.expected_task_revision)?.task;
                ensure!(seen.insert(request.task_id.clone())&&task.status==TaskStatus::Pending,"Graph pin target not pending or duplicate");
                let binding=PromptGraphRegistry::load_task(project,snapshot,self,revision,&request.task_id,result_guard)?;
                let graph=binding.durable_receipt().context("Graph revision not registered")?.clone();
                let pin=SavedTaskGraphPin{project_id:snapshot.id.clone(),project_generation:snapshot.generation,graph};
                let old=self.state.task(&request.task_id)?.graph_pin.as_ref();
                ensure!(old==Some(&pin)||!self.state.pending_handoff_for_task_revision(&request.task_id,request.expected_task_revision),"Pending handoff already targets exact task; cannot change graph");
                items.push((request,pin));
            }
            ensure!(guard(),"Graph pin review revoked");
            Ok(ReviewedTaskGraphPins{root:self.root.clone(),project:snapshot.clone(),revision,items})
        })
    }
    fn graph_pin_actions(&self,project:&StudyProject,review:&ReviewedTaskGraphPins,result_guard:&ResultGuard)->Result<(Vec<Action>,Vec<(String,SavedTaskGraphPin,bool)>)>{
        let mut actions=Vec::new();let mut result=Vec::new();
        for (request,pin) in &review.items{
            let r=self.state.current(&request.task_id,request.expected_task_revision)?;
            ensure!(r.task.status==TaskStatus::Pending,"Graph pin task changed");
            let binding=PromptGraphRegistry::load_task(project,&review.project,self,review.revision,&request.task_id,result_guard)?;
            ensure!(binding.durable_receipt()==Some(&pin.graph),"Reviewed graph pin changed");
            let changed=r.graph_pin.as_ref()!=Some(pin);
            if changed{actions.push(Action::PromptGraphPin{id:request.task_id.clone(),expected:request.expected_task_revision,pin:pin.clone()});}
            result.push((request.task_id.clone(),pin.clone(),changed));
        }
        Ok((actions,result))
    }
    pub fn apply_graph_pins(&mut self,project:&StudyProject,review:ReviewedTaskGraphPins,approved:bool,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Vec<GraphPinReceipt>>{
        self.healthy()?;ensure!(approved&&guard()&&review.root==self.root&&self.root==project.root().join("schedule"),"Explicit graph pin review required");
        project.try_with_reviewed_snapshot(&review.project,||{
            let (actions,result)=self.graph_pin_actions(project,&review,result_guard)?;
            ensure!(guard(),"Graph pin review revoked");self.append_guarded(actions,guard)?;
            result.into_iter().map(|(task_id,pin,changed)|Ok(GraphPinReceipt{task_revision:self.state.task(&task_id)?.task.revision,task_id,pin,changed})).collect()
        })
    }
}

const MAX_GRAPH_PROPOSALS:usize=128;
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum GraphProposalState{
    Pending,Rejected,
    Applied{graph_revision:u64,digest:String,pins_complete:bool,
        #[serde(default,skip_serializing_if="Option::is_none")]
        scope_revision:Option<u64>},
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphProposalRecord{
    pub id:String,pub project_id:String,pub project_generation:u64,pub coordinator_id:String,pub coordinator_epoch:String,
    pub source_turn:u64,pub coordinator_binding_id:String,pub coordinator_binding_revision:u64,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub native_origin:Option<CoordinatorNativeReceipt>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub xml_origin:Option<CoordinatorXmlReceipt>,
    pub request:PromptGraphEditRequest,pub draft_digest:String,pub pin_requests:Vec<GraphPinRequest>,
    pub sequence:u64,pub revision:u64,pub created_ms:u64,pub updated_ms:u64,pub state:GraphProposalState,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="step",rename_all="snake_case",deny_unknown_fields)]
pub(super) enum GraphProposalEvent{
    Create{id:String,expected_main:u64,source:CoordinatorControl,request:PromptGraphEditRequest,digest:String,pins:Vec<GraphPinRequest>},
    Resolve{id:String,expected:u64,state:GraphProposalState},
    SetScope{project_id:String,generation:u64,expected:Option<u64>,policy:Option<GraphControlPolicy>},
}
pub struct ReviewedGraphProposal{
    root:PathBuf,snapshot:ProjectSnapshot,id:String,expected:u64,
    config:ReviewedPromptGraphConfig,pins:Vec<GraphPinRequest>,
}
impl ReviewedGraphProposal{
    pub fn id(&self)->&str{&self.id}
    pub fn expected_revision(&self)->u64{self.expected}
    pub fn config(&self)->&ReviewedPromptGraphConfig{&self.config}
    pub fn pins(&self)->&[GraphPinRequest]{&self.pins}
}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum GraphProposalApplyOutcome{
    Rejected,
    Applied{graph_revision:u64,digest:String,pinned_tasks:Vec<String>},
    /// Immutable registry commit succeeded, but no claim of completed task
    /// pins is made. Owner can review explicit pins again; never auto-latest.
    GraphCommittedAwaitingPins{graph_revision:u64,digest:String,journal_outcome_recorded:bool},
}
impl Projection{
    pub(super) fn apply_graph_proposal(&mut self,seq:u64,event:&GraphProposalEvent,current:bool)->Result<()>{
        match event{
            GraphProposalEvent::Create{id,expected_main,source,request,digest,pins}=>{
                request.validate()?;
                if let Some(id)=self.coordinator.main.as_ref().and_then(|m|m.resident_task_id()).filter(|id|self.resident_task(id,current)){ensure!(request.admits_resident_exclusion(id),"Dedicated resident cannot join task graph");}
                ensure!(valid_id(id)&&(source.native.is_some()!=source.xml.is_some())&&self.graph_proposals.len()<MAX_GRAPH_PROPOSALS&&!self.graph_proposals.contains_key(id)
                    &&digest.len()==64&&digest.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))
                    &&pins.iter().map(|p|&p.task_id).eq(request.pin_task_ids.iter()),"Invalid/replayed graph proposal");
                let role=source.actor.agent.role.as_ref().context("Graph Coordinator role unavailable")?;
                ensure!(role.role==crate::study_project::StudyAgentRole::Coordinator&&role.project_id==source.actor.project_id&&role.project_generation==source.actor.project_generation,"Invalid graph Coordinator lineage");
                for pin in pins{ensure!(self.current(&pin.task_id,pin.expected_task_revision)?.task.status==TaskStatus::Pending
                    &&!self.pending_handoff_for_task_revision(&pin.task_id,pin.expected_task_revision),"Graph proposal pin target changed or has pending handoff");}
                self.coordinator.control(*expected_main,source)?;
                self.coordinator.main.as_mut().expect("accepted control").revision=seq;
                self.graph_proposals.insert(id.clone(),GraphProposalRecord{id:id.clone(),project_id:source.actor.project_id.clone(),project_generation:source.actor.project_generation,
                    coordinator_id:source.actor.conversation_id.clone(),coordinator_epoch:source.actor.session_epoch.clone(),source_turn:source.turn,
                    coordinator_binding_id:role.binding_id.clone(),coordinator_binding_revision:role.binding_revision,native_origin:source.native.clone(),xml_origin:source.xml.clone(),request:request.clone(),draft_digest:digest.clone(),pin_requests:pins.clone(),
                    sequence:seq,revision:seq,created_ms:0,updated_ms:0,state:GraphProposalState::Pending});
            }
            GraphProposalEvent::Resolve{id,expected,state}=>{
                let r=self.graph_proposals.get(id).context("Graph proposal unavailable")?;
                if let GraphProposalState::Applied{scope_revision:Some(scope),..}=state{
                    self.check_graph_scope(r,*scope,false)?;
                }
                let r=self.graph_proposals.get_mut(id).expect("validated proposal");
                ensure!(r.revision==*expected&&r.state==GraphProposalState::Pending,"Graph proposal already decided or stale");
                ensure!(match state{GraphProposalState::Rejected=>true,GraphProposalState::Applied{graph_revision,digest,..}=>*graph_revision>0&&*graph_revision>=r.request.base_revision&&digest==&r.draft_digest,_=>false},"Invalid graph proposal decision");
                r.state=state.clone();r.revision=seq;
            }
            GraphProposalEvent::SetScope{project_id,generation,expected,policy}=>{
                ensure!(valid_id(project_id)&&*generation>0&&self.graph_control_scope.as_ref().map(|r|r.revision)==*expected
                    &&self.graph_control_scope.as_ref().is_none_or(|r|r.project_id==*project_id&&r.generation<=*generation),"Graph control scope changed or foreign");
                if let Some(p)=policy{p.validate()?;}
                else{ensure!(self.graph_control_scope.as_ref().is_some_and(|r|r.policy.is_some()),"No active graph scope to revoke");}
                self.graph_control_scope=Some(GraphControlScopeRecord{project_id:project_id.clone(),generation:*generation,revision:seq,policy:policy.clone(),updated_ms:0});
            }
        }Ok(())
    }
    pub(super) fn observe_graph_proposal(&mut self,event:&GraphProposalEvent,time:u64){
        match event{
            GraphProposalEvent::Create{id,..}=>{let r=self.graph_proposals.get_mut(id).unwrap();r.created_ms=time;r.updated_ms=time;if let Some(c)=self.coordinator.main.as_mut(){c.updated_ms=time;}}
            GraphProposalEvent::Resolve{id,..}=>self.graph_proposals.get_mut(id).unwrap().updated_ms=time,
            GraphProposalEvent::SetScope{..}=>self.graph_control_scope.as_mut().unwrap().updated_ms=time,
        }
    }
}
impl StudyStore{
    /// Actual accepted Coordinator invocation only. Inert journal proposal:
    /// no graph registry write, task pin, permission or provider action.
    pub(crate) fn propose_graph_edits(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected_main:u64,source:CoordinatorControl,request:PromptGraphEditRequest,
        result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<GraphProposalRecord>{
        self.healthy()?;
        // All of these operations are read-only. Rejection before entering
        // append is definite; a failure after durable append starts is not.
        let (id,action,data)=(||->Result<_>{
            ensure!(self.root==project.root().join("schedule")&&guard(),"Graph proposal scope unavailable");
            let role=source.actor.agent.role.as_ref().context("Coordinator binding unavailable")?;
            let config=PromptGraphRegistry::prepare_edits(project,snapshot,self,&role.binding_id,&request,result_guard)?;
            let pins=request.pin_task_ids.iter().map(|id|Ok(GraphPinRequest{task_id:id.clone(),expected_task_revision:self.state.task(id)?.task.revision})).collect::<Result<Vec<_>>>()?;
            let id=new_id();let data=serde_json::to_value(&request)?;result_guard.check_json(&data)?;
            let action=Action::GraphProposal{operation:GraphProposalEvent::Create{id:id.clone(),expected_main,source,request,digest:config.digest().into(),pins}};
            // Actor, revision, receipt reuse, and pending pin conflicts are
            // checked on a disposable projection before a transaction exists.
            let mut projected=self.state.clone();
            projected.apply(self.head.seq.checked_add(1).context("Graph proposal sequence exhausted")?,&action,true)?;
            Ok((id,action,data))
        })().map_err(|_|litshop_plugins::acp::native_research_denied())?;
        let current=||guard()&&result_guard.check_json(&data).is_ok();
        let mut entered_append=false;
        let result=project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(current(),"Graph proposal scope revoked before append");
            entered_append=true;
            self.append_guarded(vec![action],&current)?;
            Ok(self.state.graph_proposals[&id].clone())
        });
        if entered_append{result}else{result.map_err(|_|litshop_plugins::acp::native_research_denied())}
    }
    pub(crate) fn graph_proposal_revision(&self,id:&str)->Result<Option<u64>>{
        self.healthy()?;Ok(self.state.graph_proposals.get(id).map(|row|row.revision))
    }
    pub fn graph_proposals(&self,project:&StudyProject,snapshot:&ProjectSnapshot,after:u64,limit:usize,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<Vec<GraphProposalRecord>>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&(1..=32).contains(&limit),"Invalid graph proposal page");
        project.try_with_reviewed_snapshot(snapshot,||{
            ensure!(guard(),"Graph proposal read revoked");let mut rows=self.state.graph_proposals.values().filter(|r|r.project_id==snapshot.id&&r.sequence>after).collect::<Vec<_>>();
            rows.sort_by_key(|r|r.sequence);rows.truncate(limit);
            let rows=rows.into_iter().map(|r|{result_guard.check_json(&serde_json::to_value(r)?)?;Ok(r.clone())}).collect::<Result<Vec<_>>>()?;
            ensure!(guard(),"Graph proposal read revoked");Ok(rows)
        })
    }
    pub fn review_graph_proposal(&self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,expected:u64,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<ReviewedGraphProposal>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&guard(),"Graph proposal unavailable");
        let r=self.state.graph_proposals.get(id).context("Graph proposal missing")?;
        ensure!(r.project_id==snapshot.id&&r.project_generation==snapshot.generation&&r.revision==expected&&r.state==GraphProposalState::Pending,"Graph proposal stale");
        let routes=project.role_routing()?;let role=routes.find(snapshot,&r.coordinator_binding_id).filter(|b|b.revision==r.coordinator_binding_revision&&b.role==crate::study_project::StudyAgentRole::Coordinator).context("Coordinator binding changed")?;
        let config=PromptGraphRegistry::prepare_edits(project,snapshot,self,&role.id,&r.request,result_guard)?;
        ensure!(config.digest()==r.draft_digest,"Graph proposal exact reviewed digest changed");
        for pin in &r.pin_requests{ensure!(self.state.current(&pin.task_id,pin.expected_task_revision)?.task.status==TaskStatus::Pending,"Graph proposal pin task changed");}
        ensure!(guard(),"Graph proposal review revoked");
        Ok(ReviewedGraphProposal{root:self.root.clone(),snapshot:snapshot.clone(),id:id.into(),expected,config,pins:r.pin_requests.clone()})
    }
    /// Owner may dismiss an inert proposal even after its graph base or
    /// task revision became stale. No configuration mutation follows.
    pub fn dismiss_graph_proposal(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,id:&str,expected:u64,approved:bool,guard:&dyn Fn()->bool)->Result<()>{
        self.healthy()?;ensure!(approved&&guard()&&self.root==project.root().join("schedule"),"Explicit graph proposal dismissal required");
        project.try_with_reviewed_snapshot(snapshot,||{
            let p=self.state.graph_proposals.get(id).context("Unknown graph proposal")?;
            ensure!(p.project_id==snapshot.id&&p.project_generation<=snapshot.generation&&p.revision==expected&&p.state==GraphProposalState::Pending,"Graph proposal dismissal stale or foreign");
            self.append_guarded(vec![Action::GraphProposal{operation:GraphProposalEvent::Resolve{id:id.into(),expected,state:GraphProposalState::Rejected}}],guard)
        })
    }
    pub fn apply_graph_proposal(&mut self,project:&StudyProject,review:ReviewedGraphProposal,approved:bool,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<GraphProposalApplyOutcome>{
        self.apply_graph_proposal_inner(project,review,approved,None,result_guard,guard)
    }
    fn apply_graph_proposal_inner(&mut self,project:&StudyProject,review:ReviewedGraphProposal,approved:bool,scope_revision:Option<u64>,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->Result<GraphProposalApplyOutcome>{
        self.healthy()?;ensure!(review.root==self.root&&self.root==project.root().join("schedule")&&guard(),"Graph proposal owner review unavailable");
        let r=self.state.graph_proposals.get(&review.id).context("Graph proposal missing")?;
        ensure!(r.project_id==review.snapshot.id&&r.project_generation==review.snapshot.generation&&r.revision==review.expected&&r.state==GraphProposalState::Pending&&r.draft_digest==review.config.digest(),"Graph proposal changed");
        if let Some(scope)=scope_revision{
            ensure!(approved,"Automatic graph scope cannot reject owner proposal");
            self.state.check_graph_scope(r,scope,true)?;
        }
        if !approved{
            project.try_with_reviewed_snapshot(&review.snapshot,||self.append_guarded(vec![Action::GraphProposal{operation:GraphProposalEvent::Resolve{id:review.id,expected:review.expected,state:GraphProposalState::Rejected}}],guard))?;
            return Ok(GraphProposalApplyOutcome::Rejected)
        }
        for pin in &review.pins{ensure!(self.state.current(&pin.task_id,pin.expected_task_revision)?.task.status==TaskStatus::Pending
            &&!self.state.pending_handoff_for_task_revision(&pin.task_id,pin.expected_task_revision),"Graph proposal pin task changed or now has handoff");}
        // This immutable registry commit may already succeed on disk even if
        // the subsequent independent journal transaction is unavailable.
        let graph=PromptGraphRegistry::commit(project,&review.snapshot,self,review.config,true,result_guard,guard)?;
        let pins_result=(||->Result<Vec<String>>{
            let reviewed=if review.pins.is_empty(){None}else{Some(self.review_graph_pins(project,&review.snapshot,graph.revision,review.pins,result_guard,guard)?)};
            project.try_with_reviewed_snapshot(&review.snapshot,||{
                let (mut actions,pinned)=if let Some(reviewed)=&reviewed{self.graph_pin_actions(project,reviewed,result_guard)?}else{(vec![],vec![])};
                actions.push(Action::GraphProposal{operation:GraphProposalEvent::Resolve{id:review.id.clone(),expected:review.expected,
                    state:GraphProposalState::Applied{graph_revision:graph.revision,digest:graph.digest.clone(),pins_complete:true,scope_revision}}});
                self.append_guarded(actions,guard)?;
                Ok(pinned.into_iter().map(|(id,_,_)|id).collect())
            })
        })();
        match pins_result{
            Ok(pinned_tasks)=>Ok(GraphProposalApplyOutcome::Applied{graph_revision:graph.revision,digest:graph.digest,pinned_tasks}),
            Err(_)=>{
                let journal_outcome_recorded=project.try_with_reviewed_snapshot(&review.snapshot,||self.append_guarded(vec![Action::GraphProposal{operation:GraphProposalEvent::Resolve{id:review.id,expected:review.expected,
                    state:GraphProposalState::Applied{graph_revision:graph.revision,digest:graph.digest.clone(),pins_complete:false,scope_revision}}}],guard)).is_ok();
                Ok(GraphProposalApplyOutcome::GraphCommittedAwaitingPins{graph_revision:graph.revision,digest:graph.digest,journal_outcome_recorded})
            }
        }
    }
}

// Explicit, revocable owner configuration authority. It is deliberately
// separate from workspace, execution, model profile and dispatch admission.
// It can never assign or change a registered role, run or stop a task,
// modify an actual dependency, or replace owner-authored rules.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphControlBinding{
    pub binding_id:String,pub binding_revision:u64,pub role:crate::study_project::StudyAgentRole,
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphControlPolicy{
    pub coordinator:GraphControlBinding,pub children:Vec<GraphControlBinding>,
    pub topology:bool,pub task_rules:bool,pub role_template:bool,pub max_pins:u8,
}
impl GraphControlPolicy{
    fn validate(&self)->Result<()>{
        let valid=|b:&GraphControlBinding|valid_id(&b.binding_id)&&b.binding_revision>0;
        ensure!(valid(&self.coordinator)&&self.coordinator.role==crate::study_project::StudyAgentRole::Coordinator
            &&(1..=32).contains(&self.children.len())&&self.children.iter().all(|b|valid(b)&&b.role.is_delegatable())
            &&self.children.iter().map(|b|&b.binding_id).collect::<BTreeSet<_>>().len()==self.children.len()
            &&(self.topology||self.task_rules||self.role_template)&&(1..=32).contains(&self.max_pins),"Invalid graph control scope");
        Ok(())
    }
    fn current(&self,project:&StudyProject,snapshot:&ProjectSnapshot)->Result<()>{
        self.validate()?;let routes=project.role_routing()?;
        for bound in std::iter::once(&self.coordinator).chain(&self.children){
            ensure!(routes.find(snapshot,&bound.binding_id).is_some_and(|b|b.revision==bound.binding_revision&&b.role==bound.role&&!b.retired),"Reviewed graph role assignment is no longer current");
        }
        Ok(())
    }
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphControlScopeRecord{
    pub project_id:String,pub generation:u64,pub revision:u64,pub policy:Option<GraphControlPolicy>,pub updated_ms:u64,
}
/// Owner UI selects exact existing registered bindings, not user-provided
/// provider paths, role names or model-facing IDs.
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct GraphControlSelection{
    pub coordinator_binding_id:String,pub child_binding_ids:Vec<String>,
    pub topology:bool,pub task_rules:bool,pub role_template:bool,pub max_pins:u8,
}
pub struct ReviewedGraphControlScope{
    root:PathBuf,snapshot:ProjectSnapshot,expected:Option<u64>,policy:Option<GraphControlPolicy>,
}
impl ReviewedGraphControlScope{
    pub fn expected_revision(&self)->Option<u64>{self.expected}
    pub fn policy(&self)->Option<&GraphControlPolicy>{self.policy.as_ref()}
}
/// This typed response must never imply pins or launch on an unresolved
/// operation. An explicit scope violation keeps the inert proposal intact.
pub(crate) enum GraphAutoOutcome{
    PendingOwnerReview,
    Applied(GraphProposalApplyOutcome),
    Unresolved,
}
impl Projection{
    fn check_graph_scope(&self,proposal:&GraphProposalRecord,scope_revision:u64,check_pin_revision:bool)->Result<()>{
        let scope=self.graph_control_scope.as_ref().filter(|s|s.revision==scope_revision&&s.project_id==proposal.project_id&&s.generation==proposal.project_generation).context("Graph control scope missing or changed")?;
        let policy=scope.policy.as_ref().context("Graph control scope revoked")?;
        let main=self.coordinator.main.as_ref().context("Coordinator unavailable")?;
        let actor=main.actor.as_ref().context("Coordinator inactive")?;
        ensure!(main.phase==CoordinatorPhase::RecordedActive&&actor.project_id==proposal.project_id&&actor.project_generation==proposal.project_generation
            &&actor.conversation_id==proposal.coordinator_id&&actor.session_epoch==proposal.coordinator_epoch
            &&policy.coordinator.binding_id==proposal.coordinator_binding_id&&policy.coordinator.binding_revision==proposal.coordinator_binding_revision
            &&actor.agent.role.as_ref().is_some_and(|b|b.binding_id==policy.coordinator.binding_id&&b.binding_revision==policy.coordinator.binding_revision&&b.role==policy.coordinator.role),"Graph proposal lacks current Coordinator scope");
        ensure!(proposal.pin_requests.len()<=usize::from(policy.max_pins),"Graph scope pin bound exceeded");
        let mut touched=BTreeSet::new();
        for edit in &proposal.request.edits{
            match edit{
                PromptGraphEdit::SetTaskRules{task_id,..}=>{ensure!(policy.task_rules,"Task rules outside graph scope");touched.insert(task_id.as_str());},
                PromptGraphEdit::SetRolePromptOverride{task_id,..}=>{ensure!(policy.role_template,"Task role template outside graph scope");touched.insert(task_id.as_str());},
                PromptGraphEdit::Link{source_task,target_task,..}|PromptGraphEdit::Unlink{source_task,target_task,..}=>{
                    ensure!(policy.topology,"Task links outside graph scope");touched.insert(source_task.as_str());touched.insert(target_task.as_str());
                },
                PromptGraphEdit::IncludeTask{task_id}|PromptGraphEdit::RemoveTask{task_id}|PromptGraphEdit::DeclareInput{task_id,..}|PromptGraphEdit::DeclareOutput{task_id,..}
                |PromptGraphEdit::RemoveInput{task_id,..}|PromptGraphEdit::RemoveOutput{task_id,..}=>{
                    ensure!(policy.topology,"Graph topology outside scope");touched.insert(task_id.as_str());
                }
            }
        }
        for pin in &proposal.pin_requests{
            touched.insert(pin.task_id.as_str());
            if check_pin_revision{self.current(&pin.task_id,pin.expected_task_revision)?;}
        }
        for id in touched{
            let task=&self.task(id)?.task;
            ensure!(task.status==TaskStatus::Pending&&task.active_run.is_none()&&!self.pending_handoff_for_task_revision(id,task.revision),"Graph scope cannot modify running, terminal or handoff-targeted tasks");
            let (binding_id,binding_revision)=task.assigned_agent.as_ref().and_then(|a|a.binding.as_ref()).context("Graph scope needs a registered task role")?;
            ensure!(policy.children.iter().any(|b|b.binding_id==*binding_id&&b.binding_revision==*binding_revision),"Task role outside approved graph scope");
        }
        Ok(())
    }
}
impl StudyStore{
    pub fn graph_control_scope(&self,project:&StudyProject,snapshot:&ProjectSnapshot)->Result<Option<GraphControlScopeRecord>>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule"),"Foreign graph scope");
        project.try_with_reviewed_snapshot(snapshot,||{
            if let Some(r)=&self.state.graph_control_scope{ensure!(r.project_id==snapshot.id&&r.generation<=snapshot.generation,"Foreign graph scope");}
            Ok(self.state.graph_control_scope.clone())
        })
    }
    pub fn graph_control_scope_active(&self,project:&StudyProject,snapshot:&ProjectSnapshot)->Result<bool>{
        let record=self.graph_control_scope(project,snapshot)?;
        Ok(record.as_ref().is_some_and(|r|r.generation==snapshot.generation&&Some(r.revision)==self.active_graph_scope_revision
            &&r.policy.as_ref().is_some_and(|p|p.current(project,snapshot).is_ok())))
    }
    /// Selection None is an explicit revocation. Review is move-only and
    /// exactly project/scheduler-bound; merely opening a UI changes nothing.
    pub fn review_graph_control_scope(&self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:Option<u64>,selection:Option<GraphControlSelection>)->Result<ReviewedGraphControlScope>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule"),"Foreign graph control review");
        project.try_with_reviewed_snapshot(snapshot,||{
            let previous=self.state.graph_control_scope.as_ref();
            ensure!(previous.map(|r|r.revision)==expected&&previous.is_none_or(|r|r.project_id==snapshot.id&&r.generation<=snapshot.generation),"Graph control review stale");
            let policy=if let Some(selection)=selection{
                let routes=project.role_routing()?;
                let resolve=|id:&str|->Result<GraphControlBinding>{
                    let b=routes.find(snapshot,id).context("Registered graph role unavailable")?;
                    Ok(GraphControlBinding{binding_id:b.id.clone(),binding_revision:b.revision,role:b.role})
                };
                let mut children=selection.child_binding_ids.iter().map(|id|resolve(id)).collect::<Result<Vec<_>>>()?;
                children.sort_by(|a,b|a.binding_id.cmp(&b.binding_id));
                let policy=GraphControlPolicy{coordinator:resolve(&selection.coordinator_binding_id)?,children,
                    topology:selection.topology,task_rules:selection.task_rules,role_template:selection.role_template,max_pins:selection.max_pins};
                policy.validate()?;Some(policy)
            }else{ensure!(previous.is_some_and(|r|r.policy.is_some()),"No graph scope to revoke");None};
            Ok(ReviewedGraphControlScope{root:self.root.clone(),snapshot:snapshot.clone(),expected,policy})
        })
    }
    pub fn apply_graph_control_scope(&mut self,project:&StudyProject,review:ReviewedGraphControlScope,approved:bool,guard:&dyn Fn()->bool)->Result<GraphControlScopeRecord>{
        self.healthy()?;ensure!(approved&&guard()&&self.root==review.root&&self.root==project.root().join("schedule"),"Explicit graph control review required");
        project.try_with_reviewed_snapshot(&review.snapshot,||{
            if let Some(policy)=&review.policy{policy.current(project,&review.snapshot)?;}
            self.append_guarded(vec![Action::GraphProposal{operation:GraphProposalEvent::SetScope{project_id:review.snapshot.id.clone(),generation:review.snapshot.generation,expected:review.expected,policy:review.policy.clone()}}],&||guard()&&review.policy.as_ref().is_none_or(|p|p.current(project,&review.snapshot).is_ok()))?;
            let receipt=self.state.graph_control_scope.clone().context("Graph control scope receipt unavailable")?;
            self.active_graph_scope_revision=receipt.policy.as_ref().map(|_|receipt.revision);
            Ok(receipt)
        })
    }
    /// Immediate native callback following durable proposal creation only.
    /// No retries, no old event replay and no new model-supplied authority.
    pub(crate) fn try_auto_apply_graph_proposal(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,record:&GraphProposalRecord,result_guard:&ResultGuard,guard:&dyn Fn()->bool)->GraphAutoOutcome{
        let checked=(||->Result<_>{
            ensure!(guard()&&self.state.graph_proposals.get(&record.id)==Some(record),"Graph proposal changed");
            let scope=self.state.graph_control_scope.as_ref().context("No graph control scope")?;
            ensure!(Some(scope.revision)==self.active_graph_scope_revision,"Historical or imported graph scope is not activated");
            self.state.check_graph_scope(record,scope.revision,true)?;
            let policy=scope.policy.as_ref().context("Revoked graph control scope")?.clone();
            policy.current(project,snapshot)?;
            let review=self.review_graph_proposal(project,snapshot,&record.id,record.revision,result_guard,guard)?;
            Ok((scope.revision,policy,review))
        })();
        let Ok((scope_revision,policy,review))=checked else{return GraphAutoOutcome::PendingOwnerReview};
        let current=||guard()&&policy.current(project,snapshot).is_ok();
        match self.apply_graph_proposal_inner(project,review,true,Some(scope_revision),result_guard,&current){
            Ok(result)=>GraphAutoOutcome::Applied(result),
            Err(_)=>GraphAutoOutcome::Unresolved,
        }
    }
}

#[cfg(test)]
mod scope_tests{
    use super::*;
    use crate::study_project::StudyAgentRole;
    #[test]
    fn graph_control_scope_is_owner_reviewed_revocable_and_not_reanimated_on_reopen()->Result<()>{
        let temp=tempfile::tempdir()?;
        let library=temp.path().join("library");drop(litshop_core::Library::open(&library)?);
        let project=StudyProject::create(&temp.path().join("studies"),&library,"Graph scope fixture","")?;
        let snapshot=project.snapshot()?;
        let snapshot=project.declare_agent(snapshot.generation,StudyAgentRole::Coordinator,"Coord",&new_id(),"Coord")?;
        let snapshot=project.declare_agent(snapshot.generation,StudyAgentRole::Executor,"Exec",&new_id(),"Exec")?;
        let c=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Coordinator).unwrap();
        let e=snapshot.agent_bindings.iter().find(|b|b.role==StudyAgentRole::Executor).unwrap();
        let path=project.root().join("schedule");fs::create_dir(&path)?;
        let mut store=StudyStore::create(&path,"Graph scope fixture","")?;
        let selection=GraphControlSelection{coordinator_binding_id:c.id.clone(),child_binding_ids:vec![e.id.clone()],
            topology:true,task_rules:true,role_template:true,max_pins:4};
        let mut wrong=selection.clone();wrong.child_binding_ids=vec![c.id.clone()];
        assert!(store.review_graph_control_scope(&project,&snapshot,None,Some(wrong)).is_err());
        let denied=store.review_graph_control_scope(&project,&snapshot,None,Some(selection.clone()))?;
        assert!(store.apply_graph_control_scope(&project,denied,false,&||true).is_err());
        assert!(store.graph_control_scope(&project,&snapshot)?.is_none());
        let reviewed=store.review_graph_control_scope(&project,&snapshot,None,Some(selection.clone()))?;
        let recorded=store.apply_graph_control_scope(&project,reviewed,true,&||true)?;
        assert!(store.graph_control_scope_active(&project,&snapshot)?);
        drop(store);
        let mut store=StudyStore::open(&path)?;
        assert_eq!(store.graph_control_scope(&project,&snapshot)?,Some(recorded.clone()));
        assert!(!store.graph_control_scope_active(&project,&snapshot)?);
        let progress=crate::research_progress_service::ResearchProgressView::open_reviewed_archive(&project,&snapshot.id,snapshot.generation,None,&||true)?;
        let saved=progress.header(&||true)?.graph_control.unwrap();
        assert_eq!(saved.saved_revision,Some(recorded.revision));assert!(saved.saved_grant);
        assert_eq!(saved.child_roles,vec![StudyAgentRole::Executor]);assert_eq!(saved.max_pins,Some(4));
        assert!(saved.pending_proposals.is_empty());
        assert!(store.review_graph_control_scope(&project,&snapshot,None,Some(selection.clone())).is_err());
        let reviewed=store.review_graph_control_scope(&project,&snapshot,Some(recorded.revision),Some(selection))?;
        let active=store.apply_graph_control_scope(&project,reviewed,true,&||true)?;
        assert!(store.graph_control_scope_active(&project,&snapshot)?);
        let reviewed=store.review_graph_control_scope(&project,&snapshot,Some(active.revision),None)?;
        let revoked=store.apply_graph_control_scope(&project,reviewed,true,&||true)?;
        assert!(revoked.policy.is_none()&&!store.graph_control_scope_active(&project,&snapshot)?);
        assert!(progress.header(&||true).is_err(),"held graph policy snapshot must be stale");
        let read=crate::research_progress_service::ResearchProgressView::open_reviewed_archive(&project,&snapshot.id,snapshot.generation,None,&||true)?.header(&||true)?.graph_control.unwrap();
        assert!(!read.saved_grant&&read.max_pins.is_none()&&read.child_roles.is_empty());
        assert_eq!(read.saved_revision,Some(revoked.revision));
        Ok(())
    }
}
