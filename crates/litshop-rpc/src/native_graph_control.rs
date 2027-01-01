//! Private native GraphControl over the already-owned StudyRunner. There is
//! no independent scheduler, model profile selector, workspace or run grant.
use crate::*;
use litshop_plugins::execution_result_guard::ResultGuard;
use litshop_research::{
    prompt_framework::{PromptGraphRegistry,PromptGraphEdit,SignalKind,SignalSchema},
    study_project::{StudyAgentBinding,StudyAgentRole,StudyProject,StudySnapshot},
    study_runner::StudyRunner,
    study_scheduler::{StudySnapshot as ScheduleSnapshot,GraphControlPolicy,GraphControlScopeRecord,GraphControlSelection,GraphProposalRecord,GraphProposalState,GraphProposalApplyOutcome,GraphPinRequest,ReviewedGraphControlScope,ReviewedGraphProposal,ReviewedTaskGraphPins,TaskStatus},
};
use prost::Message;
use sha2::{Digest,Sha256};
use std::collections::{BTreeMap,BTreeSet};
use uuid::Uuid;
use native_graph_control_request::Action;
use native_graph_control_result::Outcome;
use review_native_graph_action::Preview;

type Wire<T>=Result<T,RpcError>;
fn unavailable()->RpcError{RpcError::new(-32160,"Native GraphControl unavailable")}
fn stale()->RpcError{RpcError::new(-32161,"Graph view, scope or task revision changed; reload")}
fn denied()->RpcError{RpcError::new(-32162,"Exact native GraphControl owner review denied or unavailable")}
fn invalid()->RpcError{RpcError::new(-32602,"Invalid native GraphControl request")}
fn uncertain()->RpcError{RpcError::new(-32163,"GraphControl outcome cannot be verified; inspect current graph and journal, do not replay")}
fn oversized()->RpcError{RpcError::new(-32004,"Native graph view exceeds frame budget; request smaller pages")}
fn id()->String{Uuid::new_v4().to_string()}
fn uuid(s:&str)->bool{Uuid::parse_str(s).is_ok_and(|v|!v.is_nil()&&v.to_string()==s)}
fn sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn digest(m:&impl Message)->String{format!("{:x}",Sha256::digest(m.encode_to_vec()))}
fn review_digest(v:&ReviewNativeGraphAction)->String{let mut copy=v.clone();copy.review_sha256.clear();digest(&copy)}
fn text(s:&str,max:usize,guard:&ResultGuard)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.chars().any(|c|c.is_control()&&!matches!(c,'\r'|'\n'|'\t'))&&guard.check_bytes(s.as_bytes()).is_ok()}
fn port(s:&str)->bool{!s.is_empty()&&s.len()<=64&&s.as_bytes()[0].is_ascii_lowercase()&&s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_')}
fn role(r:StudyAgentRole)->i32{(match r{StudyAgentRole::Coordinator=>ResearchRole::Coordinator,StudyAgentRole::Executor=>ResearchRole::Executor,StudyAgentRole::Verifier=>ResearchRole::Verifier,StudyAgentRole::Writer=>ResearchRole::Writer,StudyAgentRole::Reviewer=>ResearchRole::Reviewer,StudyAgentRole::Researcher=>ResearchRole::Researcher,StudyAgentRole::Custom=>ResearchRole::Custom}) as i32}
fn child_role(r:i32)->bool{matches!(ResearchRole::try_from(r),Ok(ResearchRole::Executor|ResearchRole::Verifier|ResearchRole::Writer|ResearchRole::Reviewer|ResearchRole::Researcher))}
fn signal(s:SignalKind)->i32{(match s{SignalKind::ExperimentPlan=>NativeGraphSignalKind::ExperimentPlan,SignalKind::Result=>NativeGraphSignalKind::Result,SignalKind::Verification=>NativeGraphSignalKind::Verification,SignalKind::Note=>NativeGraphSignalKind::Note,SignalKind::VerificationFailed=>NativeGraphSignalKind::VerificationFailed,SignalKind::VerificationSupported=>NativeGraphSignalKind::VerificationSupported,SignalKind::VerificationInconclusive=>NativeGraphSignalKind::VerificationInconclusive})as i32}
fn signal_known(s:i32)->bool{NativeGraphSignalKind::try_from(s).is_ok_and(|v|v!=NativeGraphSignalKind::Unspecified)}
fn wire_port(id:&str,s:&SignalSchema)->NativeGraphPort{NativeGraphPort{id:id.into(),kind:signal(s.kind),schema_version:u32::from(s.version),schema_sha256:s.sha256.clone()}}
fn scope_main(s:&NativeResearchScope)->bool{uuid(&s.owner_session)&&uuid(&s.project_id)&&s.project_generation>0&&s.target==NativeResearchTarget::Main as i32&&s.task_id.is_none()&&s.task_revision.is_none()}
fn valid_choice(v:&NativeGraphRoleChoice,guard:&ResultGuard)->bool{v.binding_revision>0&&ResearchRole::try_from(v.role).is_ok_and(|r|!matches!(r,ResearchRole::Unspecified|ResearchRole::Custom))&&v.selection_id.as_ref().is_none_or(|s|uuid(s))&&v.name.as_ref().is_none_or(|s|text(s,256,guard))&&v.selection_id.is_some()==v.name.is_some()}
fn valid_policy(p:&NativeGraphPolicy,guard:&ResultGuard)->bool{p.coordinator.as_ref().is_some_and(|c|valid_choice(c,guard)&&c.role==ResearchRole::Coordinator as i32)&&(1..=32).contains(&p.children.len())&&p.children.iter().all(|c|valid_choice(c,guard)&&child_role(c.role))&&(p.topology||p.task_rules||p.role_template)&&(1..=32).contains(&p.max_pins)&&{
    let mut seen=BTreeSet::new();p.children.iter().filter_map(|c|c.selection_id.as_ref()).all(|id|seen.insert(id))}}
fn valid_scope_state(s:&NativeGraphScopeState,guard:&ResultGuard)->bool{s.revision>0&&s.project_generation>0&&s.policy.as_ref().is_none_or(|p|valid_policy(p,guard))&&(!s.active||s.policy.is_some())}
fn valid_pin_task(p:&NativeGraphPinTask)->bool{uuid(&p.task_id)&&p.expected_task_revision>0}
fn valid_action(req:&NativeGraphControlRequest)->bool{
    req.scope.as_ref().is_some_and(scope_main)&&uuid(&req.view_id)&&match req.action.as_ref(){
        Some(Action::SetScope(s))=>s.expected_scope_revision.is_none_or(|r|r>0)&&uuid(&s.coordinator_selection_id)&&(1..=32).contains(&s.child_selection_ids.len())&&s.child_selection_ids.iter().all(|id|uuid(id)&&id!=&s.coordinator_selection_id)&&s.child_selection_ids.iter().collect::<BTreeSet<_>>().len()==s.child_selection_ids.len()&&(s.topology||s.task_rules||s.role_template)&&(1..=32).contains(&s.max_pins),
        Some(Action::RevokeScope(r))=>r.expected_scope_revision>0,
        Some(Action::ProposalDecision(p))=>uuid(&p.proposal_id)&&p.expected_proposal_revision>0,
        Some(Action::PinTasks(p))=>p.graph_revision>0&&p.graph_revision<=128&&(1..=32).contains(&p.items.len())&&p.items.iter().all(valid_pin_task)&&p.items.iter().map(|v|&v.task_id).collect::<BTreeSet<_>>().len()==p.items.len(),None=>false}
}
fn wire_edit(edit:&PromptGraphEdit)->NativeGraphEdit{
    use PromptGraphEdit as E;use NativeGraphEditKind as K;
    let mut out=NativeGraphEdit::default();
    let (kind,task)=match edit{
        E::IncludeTask{task_id}=>(K::IncludeTask,task_id),E::RemoveTask{task_id}=>(K::RemoveTask,task_id),
        E::DeclareInput{task_id,slot_id,kind}=>{out.port_id=Some(slot_id.clone());out.signal_kind=signal(*kind);(K::DeclareInput,task_id)},
        E::DeclareOutput{task_id,port_id,kind}=>{out.port_id=Some(port_id.clone());out.signal_kind=signal(*kind);(K::DeclareOutput,task_id)},
        E::RemoveInput{task_id,slot_id}=>{out.port_id=Some(slot_id.clone());(K::RemoveInput,task_id)},
        E::RemoveOutput{task_id,port_id}=>{out.port_id=Some(port_id.clone());(K::RemoveOutput,task_id)},
        E::Link{source_task,output_port,target_task,input_slot}|E::Unlink{source_task,output_port,target_task,input_slot}=>{out.port_id=Some(output_port.clone());out.target_task_id=Some(target_task.clone());out.input_slot=Some(input_slot.clone());(if matches!(edit,E::Link{..}){K::Link}else{K::Unlink},source_task)},
        E::SetTaskRules{task_id,rules}=>{out.task_rules=rules.clone();(K::SetTaskRules,task_id)},
        E::SetRolePromptOverride{task_id,text}=>{out.role_prompt_override=text.clone();(K::SetRolePromptOverride,task_id)},
    };out.kind=kind as i32;out.task_id=task.clone();out
}
fn valid_edit(e:&NativeGraphEdit,guard:&ResultGuard)->bool{
    use NativeGraphEditKind as K;let Ok(k)=K::try_from(e.kind)else{return false};
    let has_port=matches!(k,K::DeclareInput|K::DeclareOutput|K::RemoveInput|K::RemoveOutput|K::Link|K::Unlink);
    let linked=matches!(k,K::Link|K::Unlink);let declared=matches!(k,K::DeclareInput|K::DeclareOutput);
    k!=K::Unspecified&&uuid(&e.task_id)&&e.port_id.is_some()==has_port&&e.port_id.as_ref().is_none_or(|s|port(s))&&e.target_task_id.is_some()==linked&&e.target_task_id.as_ref().is_none_or(|s|uuid(s)&&s!=&e.task_id)&&e.input_slot.is_some()==linked&&e.input_slot.as_ref().is_none_or(|s|port(s))&&(if declared{signal_known(e.signal_kind)}else{e.signal_kind==NativeGraphSignalKind::Unspecified as i32})
        &&(if k==K::SetTaskRules{e.task_rules.len()<=8&&e.task_rules.iter().all(|s|text(s,1024,guard))}else{e.task_rules.is_empty()})&&(if k==K::SetRolePromptOverride{e.role_prompt_override.as_ref().is_none_or(|s|text(s,4096,guard))}else{e.role_prompt_override.is_none()})
}
fn wire_proposal(r:&GraphProposalRecord)->NativeGraphProposal{
    use NativeGraphProposalState as S;
    let (state,rev,digest,scope)=match &r.state{GraphProposalState::Pending=>(S::Pending,None,None,None),GraphProposalState::Rejected=>(S::Rejected,None,None,None),GraphProposalState::Applied{graph_revision,digest,pins_complete,scope_revision}=>(if *pins_complete{S::Applied}else{S::CommittedAwaitingPins},Some(*graph_revision),Some(digest.clone()),*scope_revision)};
    NativeGraphProposal{proposal_id:r.id.clone(),revision:r.revision,sequence:r.sequence,project_generation:r.project_generation,base_revision:r.request.base_revision,draft_digest:r.draft_digest.clone(),coordinator_conversation_id:r.coordinator_id.clone(),coordinator_epoch:r.coordinator_epoch.clone(),source_turn:r.source_turn,edits:r.request.edits.iter().map(wire_edit).collect(),pins:r.pin_requests.iter().map(|p|NativeGraphPinTask{task_id:p.task_id.clone(),expected_task_revision:p.expected_task_revision}).collect(),state:state as i32,applied_graph_revision:rev,applied_graph_digest:digest,auto_scope_revision:scope,created_ms:r.created_ms,updated_ms:r.updated_ms}
}
fn valid_proposal(p:&NativeGraphProposal,guard:&ResultGuard)->bool{
    let state=NativeGraphProposalState::try_from(p.state);let committed=matches!(state,Ok(NativeGraphProposalState::Applied|NativeGraphProposalState::CommittedAwaitingPins));
    uuid(&p.proposal_id)&&p.revision>0&&p.sequence>0&&p.revision>=p.sequence&&p.project_generation>0&&p.base_revision<=128&&sha(&p.draft_digest)&&uuid(&p.coordinator_conversation_id)&&uuid(&p.coordinator_epoch)&&p.source_turn>0&&(1..=64).contains(&p.edits.len())&&p.edits.iter().all(|e|valid_edit(e,guard))&&p.pins.len()<=32&&p.pins.iter().all(valid_pin_task)&&p.pins.iter().map(|v|&v.task_id).collect::<BTreeSet<_>>().len()==p.pins.len()&&state.is_ok_and(|v|v!=NativeGraphProposalState::Unspecified)&&p.applied_graph_revision.is_some()==committed&&p.applied_graph_digest.is_some()==committed&&p.applied_graph_revision.is_none_or(|r|r>0&&r<=128)&&p.applied_graph_digest.as_ref().is_none_or(|d|d==&p.draft_digest)&&p.auto_scope_revision.is_none_or(|r|committed&&r>0)
}
fn proposal_task_ids(p:&NativeGraphProposal)->BTreeSet<String>{p.edits.iter().flat_map(|e|std::iter::once(e.task_id.clone()).chain(e.target_task_id.clone())).chain(p.pins.iter().map(|v|v.task_id.clone())).collect()}
fn valid_labels(labels:&[NativeGraphTaskLabel],ids:&BTreeSet<String>,guard:&ResultGuard)->bool{
    labels.len()<=512&&labels.iter().map(|l|l.task_id.clone()).collect::<BTreeSet<_>>()==*ids&&labels.len()==ids.len()&&labels.iter().all(|l|uuid(&l.task_id)&&l.title.as_ref().is_none_or(|v|text(v,256,guard))&&l.task_revision.is_none_or(|r|r>0)&&l.title.as_ref().is_none_or(|_|l.task_revision.is_some())&&(l.role==ResearchRole::Unspecified as i32||child_role(l.role)))
}
fn valid_pin_review(p:&NativeGraphPinReviewItem,guard:&ResultGuard)->bool{uuid(&p.task_id)&&p.expected_task_revision>0&&p.graph_revision>0&&p.graph_revision<=128&&sha(&p.graph_digest)&&sha(&p.task_config_digest)&&text(&p.title,256,guard)&&child_role(p.role)}
/// Both sides independently validate exact request/preview structure and the
/// canonical protobuf digest. No fallback raw JSON or implicit approval.
pub(crate) fn valid_review(req:&NativeGraphControlRequest,v:&ReviewNativeGraphAction)->bool{
    let guard=ResultGuard::default();if !valid_action(req)||!uuid(&v.review_id)||v.request.as_ref()!=Some(req)||v.request_sha256!=digest(req)||v.review_sha256!=review_digest(v){return false}
    match (req.action.as_ref(),v.preview.as_ref()){
        (Some(Action::SetScope(s)),Some(Preview::ScopePolicy(p)))=>valid_policy(p,&guard)&&p.coordinator.as_ref().and_then(|v|v.selection_id.as_ref())==Some(&s.coordinator_selection_id)&&p.children.iter().filter_map(|v|v.selection_id.as_ref()).collect::<BTreeSet<_>>()==s.child_selection_ids.iter().collect::<BTreeSet<_>>()&&p.children.len()==s.child_selection_ids.len()&&p.topology==s.topology&&p.task_rules==s.task_rules&&p.role_template==s.role_template&&p.max_pins==s.max_pins,
        (Some(Action::RevokeScope(_)),Some(Preview::ScopePolicy(p)))=>valid_policy(p,&guard),
        (Some(Action::ProposalDecision(d)),Some(Preview::Proposal(r)))=>r.proposal.as_ref().is_some_and(|p|valid_proposal(p,&guard)&&p.proposal_id==d.proposal_id&&p.revision==d.expected_proposal_revision&&p.state==NativeGraphProposalState::Pending as i32&&r.reviewed_digest==p.draft_digest&&valid_labels(&r.task_labels,&proposal_task_ids(p),&guard)),
        (Some(Action::PinTasks(d)),Some(Preview::Pins(r)))=>r.items.len()==d.items.len()&&r.items.iter().zip(&d.items).all(|(p,s)|valid_pin_review(p,&guard)&&p.task_id==s.task_id&&p.expected_task_revision==s.expected_task_revision&&p.graph_revision==d.graph_revision),_=>false,
    }
}
fn valid_graph(g:&NativeGraphRevision,guard:&ResultGuard)->bool{
    g.revision>0&&g.revision<=128&&sha(&g.digest)&&g.project_generation>0&&!g.tasks.is_empty()&&g.tasks.len()<=128&&g.links.len()<=256&&g.tasks.iter().map(|t|&t.task_id).collect::<BTreeSet<_>>().len()==g.tasks.len()&&g.tasks.iter().all(|t|uuid(&t.task_id)&&text(&t.title,256,guard)&&child_role(t.role)&&(!t.pending||t.task_revision>0)&&t.owner_task_rule_count<=8&&t.coordinator_rule_count<=8&&t.saved_graph_revision.is_none_or(|v|v>0&&v<=128)&&[&t.inputs,&t.outputs].iter().all(|ports|ports.len()<=16&&ports.iter().all(|p|port(&p.id)&&signal_known(p.kind)&&p.schema_version>0&&sha(&p.schema_sha256))))&&g.links.iter().all(|l|l.source_task_id!=l.target_task_id&&port(&l.output_port)&&port(&l.input_slot)&&g.tasks.iter().any(|t|t.task_id==l.source_task_id&&t.outputs.iter().any(|p|p.id==l.output_port))&&g.tasks.iter().any(|t|t.task_id==l.target_task_id&&t.inputs.iter().any(|p|p.id==l.input_slot)))
}
pub(crate) fn valid_view(req:&NativeGraphViewRequest,v:&NativeGraphView)->bool{
    let guard=ResultGuard::default();req.scope.as_ref().is_some_and(scope_main)&&v.scope==req.scope&&uuid(&v.view_id)&&v.latest_revision<=128&&v.role_choices.len()<=128&&v.role_choices.iter().all(|c|valid_choice(c,&guard)&&c.selection_id.is_some())&&v.role_choices.iter().filter_map(|c|c.selection_id.as_ref()).collect::<BTreeSet<_>>().len()==v.role_choices.len()&&v.scope_state.as_ref().is_none_or(|s|valid_scope_state(s,&guard))&&v.graph.as_ref().map(|g|g.revision)==req.graph_revision&&v.graph.as_ref().is_none_or(|g|g.revision<=v.latest_revision&&valid_graph(g,&guard))&&v.proposals.len()<=req.proposal_limit as usize&&v.proposals.iter().all(|p|valid_proposal(p,&guard)&&p.sequence>req.proposal_after)&&v.proposals.windows(2).all(|p|p[0].sequence<p[1].sequence)&&v.next_proposal_after.is_none_or(|n|v.proposals.last().is_some_and(|p|p.sequence==n))&&valid_labels(&v.task_labels,&v.proposals.iter().flat_map(proposal_task_ids).chain(v.graph.iter().flat_map(|g|g.tasks.iter().map(|t|t.task_id.clone()))).collect(),&guard)
}
pub(crate) fn valid_result(req:&NativeGraphControlRequest,v:&NativeGraphControlResult)->bool{
    let guard=ResultGuard::default();if !valid_action(req){return false}match (req.action.as_ref(),v.outcome.as_ref()){
        (Some(Action::SetScope(s)),Some(Outcome::ScopeState(r)))=>valid_scope_state(r,&guard)&&r.policy.as_ref().is_some_and(|p|p.topology==s.topology&&p.task_rules==s.task_rules&&p.role_template==s.role_template&&p.max_pins==s.max_pins&&p.children.len()==s.child_selection_ids.len())&&r.revision>s.expected_scope_revision.unwrap_or(0),
        (Some(Action::RevokeScope(s)),Some(Outcome::ScopeState(r)))=>valid_scope_state(r,&guard)&&r.policy.is_none()&&!r.active&&r.revision>s.expected_scope_revision,
        (Some(Action::ProposalDecision(s)),Some(Outcome::Proposal(r)))=>r.proposal_id==s.proposal_id&&if !s.apply{r.state==NativeGraphProposalState::Rejected as i32&&r.graph_revision.is_none()&&r.graph_digest.is_none()&&r.pinned_task_ids.is_empty()&&r.journal_outcome_recorded}else{matches!(NativeGraphProposalState::try_from(r.state),Ok(NativeGraphProposalState::Applied|NativeGraphProposalState::CommittedAwaitingPins))&&r.graph_revision.is_some_and(|v|(1..=128).contains(&v))&&r.graph_digest.as_ref().is_some_and(|d|sha(d))&&r.pinned_task_ids.len()<=32&&r.pinned_task_ids.iter().all(|id|uuid(id))&&if r.state==NativeGraphProposalState::Applied as i32{r.journal_outcome_recorded}else{r.pinned_task_ids.is_empty()}},
        (Some(Action::PinTasks(s)),Some(Outcome::Pins(r)))=>r.items.len()==s.items.len()&&r.items.iter().zip(&s.items).all(|(p,w)|p.task_id==w.task_id&&p.task_revision>=w.expected_task_revision&&(p.changed==(p.task_revision>w.expected_task_revision))&&p.graph_revision==s.graph_revision&&sha(&p.graph_digest)&&sha(&p.task_config_digest)),_=>false,
    }
}

/// A typed result must also match the actual immutable reverse review, not
/// merely the public requested action. Never accept substituted pins, scope
/// aliases, graph digests or a claimed completed batch different from review.
pub(crate) fn valid_result_review(req:&NativeGraphControlRequest,v:&NativeGraphControlResult,review:&ReviewNativeGraphAction)->bool{
    if !valid_result(req,v)||!valid_review(req,review){return false}
    match (req.action.as_ref(),v.outcome.as_ref(),review.preview.as_ref()){
        (Some(Action::SetScope(_)),Some(Outcome::ScopeState(r)),Some(Preview::ScopePolicy(p)))=>r.policy.as_ref()==Some(p),
        (Some(Action::RevokeScope(_)),Some(Outcome::ScopeState(r)),Some(Preview::ScopePolicy(_)))=>r.policy.is_none()&&!r.active,
        (Some(Action::ProposalDecision(d)),Some(Outcome::Proposal(r)),Some(Preview::Proposal(p)))=>{
            if !d.apply{return true}let Some(record)=&p.proposal else{return false};
            r.graph_digest.as_ref()==Some(&p.reviewed_digest)&&if r.state==NativeGraphProposalState::Applied as i32{r.pinned_task_ids.iter().collect::<BTreeSet<_>>()==record.pins.iter().map(|p|&p.task_id).collect::<BTreeSet<_>>()&&r.pinned_task_ids.len()==record.pins.len()}else{r.pinned_task_ids.is_empty()}
        },
        (Some(Action::PinTasks(_)),Some(Outcome::Pins(r)),Some(Preview::Pins(p)))=>r.items.len()==p.items.len()&&r.items.iter().zip(&p.items).all(|(r,p)|r.task_id==p.task_id&&r.graph_revision==p.graph_revision&&r.graph_digest==p.graph_digest&&r.task_config_digest==p.task_config_digest),_=>false,
    }
}

struct Roles{choices:BTreeMap<String,StudyAgentBinding>}
impl Roles{
    fn new(project:&StudyProject,snapshot:&StudySnapshot,guard:&ResultGuard)->Wire<Self>{
        let routes=project.role_routing().map_err(|_|stale())?;let mut choices=BTreeMap::new();
        for b in routes.bindings(snapshot).into_iter().filter(|b|!b.retired&&(b.role==StudyAgentRole::Coordinator||b.role.is_delegatable())){if choices.len()>=128{return Err(oversized())}if text(&b.name,256,guard){choices.insert(id(),b);}}
        Ok(Self{choices})
    }
    fn choice(&self,binding:&str,revision:u64,r:StudyAgentRole)->NativeGraphRoleChoice{
        let exact=self.choices.iter().find(|(_,b)|b.id==binding&&b.revision==revision&&b.role==r);
        NativeGraphRoleChoice{selection_id:exact.map(|(id,_)|id.clone()),binding_revision:revision,role:role(r),name:exact.map(|(_,b)|b.name.clone())}
    }
    fn available(&self)->Vec<NativeGraphRoleChoice>{let mut rows=self.choices.values().map(|b|self.choice(&b.id,b.revision,b.role)).collect::<Vec<_>>();rows.sort_by(|a,b|(a.role,&a.name,a.binding_revision).cmp(&(b.role,&b.name,b.binding_revision)));rows}
    fn labels(&self,board:&ScheduleSnapshot,ids:&BTreeSet<String>,guard:&ResultGuard)->Wire<Vec<NativeGraphTaskLabel>>{
        if ids.len()>512{return Err(oversized())}
        Ok(ids.iter().map(|id|{let task=board.tasks.iter().find(|t|&t.id==id);let binding=task.and_then(|t|t.assigned_agent.as_ref()).and_then(|a|a.binding.as_ref());
            let registered=binding.and_then(|(id,rev)|self.choices.values().find(|b|b.id==*id&&b.revision==*rev&&b.role.is_delegatable()));
            NativeGraphTaskLabel{task_id:id.clone(),title:task.map(|t|t.title.clone()).filter(|t|text(t,256,guard)),task_revision:task.map(|t|t.revision),role:registered.map_or(ResearchRole::Unspecified as i32,|b|role(b.role))}
        }).collect())
    }
    fn policy(&self,p:&GraphControlPolicy)->NativeGraphPolicy{let role=|b:&litshop_research::study_scheduler::GraphControlBinding|self.choice(&b.binding_id,b.binding_revision,b.role);NativeGraphPolicy{coordinator:Some(role(&p.coordinator)),children:p.children.iter().map(role).collect(),topology:p.topology,task_rules:p.task_rules,role_template:p.role_template,max_pins:u32::from(p.max_pins)}}
    fn state(&self,r:&GraphControlScopeRecord,active:bool)->NativeGraphScopeState{NativeGraphScopeState{revision:r.revision,project_generation:r.generation,active,policy:r.policy.as_ref().map(|p|self.policy(p))}}
}
struct Witness{scope:NativeResearchScope,id:String,roles:Roles,scope_record:Option<GraphControlScopeRecord>,graph:Option<NativeGraphRevision>,proposals:BTreeMap<String,GraphProposalRecord>}
enum Effect{Scope(ReviewedGraphControlScope),Proposal(ReviewedGraphProposal),Dismiss{proposal_id:String,revision:u64},Pins(ReviewedTaskGraphPins)}
pub(crate) struct PreparedGraph{pub challenge:ReviewNativeGraphAction,effect:Effect,roles:Roles}
#[derive(Default)] pub(crate) struct GraphLane{enabled:bool,view:Option<Witness>}
impl GraphLane{
    pub(crate) fn enable(&mut self,v:bool){self.enabled=v;self.view=None;}
    pub(crate) fn enabled(&self)->bool{self.enabled}
    pub(crate) fn view(&mut self,project:&StudyProject,snapshot:&StudySnapshot,runner:&StudyRunner,req:NativeGraphViewRequest,guard:&ResultGuard)->Wire<NativeGraphView>{
        self.view=None;if !self.enabled{return Err(unavailable())}let scope=req.scope.clone().filter(scope_main).ok_or_else(invalid)?;
        if req.proposal_limit>16||req.proposal_limit==0&&req.graph_revision.is_none(){return Err(invalid())}
        let roles=Roles::new(project,snapshot,guard)?;
        let record=runner.graph_control_scope(project,snapshot).map_err(|_|stale())?;
        let active=runner.graph_control_scope_active(project,snapshot).map_err(|_|stale())?&&!runner.faulted();
        let latest=PromptGraphRegistry::latest_revision(project,snapshot).map_err(|_|stale())?;let board=runner.snapshot().map_err(|_|stale())?;
        let graph=if let Some(revision)=req.graph_revision{
            let v=PromptGraphRegistry::inspect_revision(project,snapshot,revision,guard).map_err(|_|stale())?;
            let tasks=v.tasks.iter().map(|t|{
                let row=board.tasks.iter().find(|r|r.id==t.task_id);
                let pin=if row.is_some(){runner.native_saved_task_graph_pin(&t.task_id).map_err(|_|stale())?}else{None};
                let title=row.map(|r|r.title.clone()).filter(|v|text(v,256,guard)).unwrap_or_else(||"Historical task".into());
                Ok(NativeGraphTask{task_id:t.task_id.clone(),title,task_revision:row.map_or(0,|r|r.revision),role:role(t.role),pending:row.is_some_and(|r|r.status==TaskStatus::Pending),inputs:t.inputs.iter().map(|p|wire_port(&p.id,&p.schema)).collect(),outputs:t.outputs.iter().map(|p|wire_port(&p.id,&p.schema)).collect(),owner_task_rule_count:t.task_rule_count.try_into().map_err(|_|oversized())?,coordinator_rule_count:t.coordinator_rule_count.try_into().map_err(|_|oversized())?,role_overridden:t.role_overridden,saved_graph_revision:pin.map(|p|p.graph.revision)})
            }).collect::<Wire<Vec<_>>>()?;
            Some(NativeGraphRevision{revision:v.revision,digest:v.digest,project_generation:v.project_generation,tasks,links:v.links.into_iter().map(|l|NativeGraphLink{source_task_id:l.source_task.to_string(),output_port:l.output_port,target_task_id:l.target_task.to_string(),input_slot:l.input_slot}).collect(),requires_role_rebind:v.requires_role_rebind})
        }else{None};
        let mut response=NativeGraphView{scope:Some(scope.clone()),view_id:id(),latest_revision:latest,role_choices:roles.available(),scope_state:record.as_ref().map(|r|roles.state(r,active)),graph:graph.clone(),proposals:vec![],next_proposal_after:None,scheduler_available:!runner.faulted(),task_labels:vec![]};
        if response.encoded_len()+128>MAX_FRAME_BYTES{return Err(oversized())}
        let mut proposals=BTreeMap::new();
        let graph_ids=response.graph.iter().flat_map(|g|g.tasks.iter().map(|t|t.task_id.clone())).collect::<BTreeSet<_>>();
        response.task_labels=roles.labels(&board,&graph_ids,guard)?;
        if response.encoded_len()+128>MAX_FRAME_BYTES{return Err(oversized())}
        if req.proposal_limit>0{let rows=runner.graph_proposals(project,snapshot,req.proposal_after,req.proposal_limit as usize+1).map_err(|_|stale())?;let total=rows.len();
            for r in rows.into_iter().take(req.proposal_limit as usize){let p=wire_proposal(&r);if !valid_proposal(&p,guard){return Err(denied())}response.proposals.push(p);
                let all_ids=graph_ids.iter().cloned().chain(response.proposals.iter().flat_map(proposal_task_ids)).collect::<BTreeSet<_>>();
                let labels=roles.labels(&board,&all_ids,guard)?;let prior=std::mem::replace(&mut response.task_labels,labels);
                if response.encoded_len()+128>MAX_FRAME_BYTES{response.proposals.pop();response.task_labels=prior;if response.proposals.is_empty(){return Err(oversized())}break}proposals.insert(r.id.clone(),r);}
            if total>response.proposals.len(){response.next_proposal_after=response.proposals.last().map(|p|p.sequence);}
        }
        if !valid_view(&req,&response)||response.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}
        self.view=Some(Witness{scope,id:response.view_id.clone(),roles,scope_record:record,graph,proposals});Ok(response)
    }
    pub(crate) fn prepare(&mut self,project:&StudyProject,snapshot:&StudySnapshot,runner:&StudyRunner,request:NativeGraphControlRequest,guard:&ResultGuard)->Wire<PreparedGraph>{
        if !self.enabled||runner.faulted(){return Err(unavailable())}let witness=self.view.take();if !valid_action(&request){return Err(invalid())}
        let view=witness.filter(|v|request.scope.as_ref()==Some(&v.scope)&&request.view_id==v.id).ok_or_else(stale)?;
        let (effect,preview)=match request.action.as_ref().unwrap(){
            Action::SetScope(s)=>{
                if s.expected_scope_revision!=view.scope_record.as_ref().map(|r|r.revision){return Err(stale())}
                let c=view.roles.choices.get(&s.coordinator_selection_id).filter(|b|b.role==StudyAgentRole::Coordinator).ok_or_else(stale)?;
                let children=s.child_selection_ids.iter().map(|id|view.roles.choices.get(id).filter(|b|b.role.is_delegatable()).map(|b|b.id.clone()).ok_or_else(stale)).collect::<Wire<Vec<_>>>()?;
                let selected=GraphControlSelection{coordinator_binding_id:c.id.clone(),child_binding_ids:children,topology:s.topology,task_rules:s.task_rules,role_template:s.role_template,max_pins:s.max_pins.try_into().map_err(|_|invalid())?};
                let review=runner.review_graph_control_scope(project,snapshot,s.expected_scope_revision,Some(selected)).map_err(|_|stale())?;
                let policy=view.roles.policy(review.policy().ok_or_else(stale)?);(Effect::Scope(review),Preview::ScopePolicy(policy))
            },
            Action::RevokeScope(s)=>{
                let old=view.scope_record.as_ref().filter(|v|v.revision==s.expected_scope_revision).and_then(|v|v.policy.as_ref()).ok_or_else(stale)?;
                let review=runner.review_graph_control_scope(project,snapshot,Some(s.expected_scope_revision),None).map_err(|_|stale())?;
                (Effect::Scope(review),Preview::ScopePolicy(view.roles.policy(old)))
            },
            Action::ProposalDecision(p)=>{
                let witnessed=view.proposals.get(&p.proposal_id).filter(|v|v.revision==p.expected_proposal_revision&&v.state==GraphProposalState::Pending).ok_or_else(stale)?;
                let actual=runner.graph_proposals(project,snapshot,witnessed.sequence.saturating_sub(1),1).map_err(|_|stale())?.into_iter().next().filter(|r|r==witnessed).ok_or_else(stale)?;
                let pview=wire_proposal(&actual);let labels=view.roles.labels(&runner.snapshot().map_err(|_|stale())?,&proposal_task_ids(&pview),guard)?;let preview=Preview::Proposal(NativeGraphProposalReview{proposal:Some(pview),reviewed_digest:actual.draft_digest.clone(),task_labels:labels});
                let effect=if p.apply{let review=runner.review_graph_proposal(project,snapshot,&p.proposal_id,p.expected_proposal_revision).map_err(|_|stale())?;if review.config().digest()!=actual.draft_digest{return Err(stale())}Effect::Proposal(review)}else{Effect::Dismiss{proposal_id:p.proposal_id.clone(),revision:p.expected_proposal_revision}};
                (effect,preview)
            },
            Action::PinTasks(p)=>{
                let graph=view.graph.as_ref().filter(|g|g.revision==p.graph_revision&&!g.requires_role_rebind).ok_or_else(stale)?;
                let requests=p.items.iter().map(|i|{if !graph.tasks.iter().any(|t|t.task_id==i.task_id&&t.pending&&t.task_revision==i.expected_task_revision){return Err(stale())}Ok(GraphPinRequest{task_id:i.task_id.clone(),expected_task_revision:i.expected_task_revision})}).collect::<Wire<Vec<_>>>()?;
                let review=runner.review_graph_pins(project,snapshot,p.graph_revision,requests).map_err(|_|stale())?;
                let items=review.items().iter().map(|(r,p)|{let task=graph.tasks.iter().find(|t|t.task_id==r.task_id).ok_or_else(stale)?;Ok(NativeGraphPinReviewItem{task_id:r.task_id.clone(),expected_task_revision:r.expected_task_revision,graph_revision:p.graph.revision,graph_digest:p.graph.graph_digest.clone(),task_config_digest:p.graph.task_config_digest.clone(),title:task.title.clone(),role:task.role})}).collect::<Wire<Vec<_>>>()?;
                (Effect::Pins(review),Preview::Pins(NativeGraphPinReview{items}))
            }
        };
        let mut challenge=ReviewNativeGraphAction{review_id:id(),request_sha256:digest(&request),review_sha256:String::new(),request:Some(request.clone()),preview:Some(preview)};challenge.review_sha256=review_digest(&challenge);
        let safe=match challenge.preview.as_ref().unwrap(){Preview::ScopePolicy(p)=>valid_policy(p,guard),Preview::Proposal(r)=>r.proposal.as_ref().is_some_and(|p|valid_proposal(p,guard)),Preview::Pins(p)=>p.items.iter().all(|v|valid_pin_review(v,guard))};
        if !safe||!valid_review(&request,&challenge)||challenge.encoded_len()+128>MAX_FRAME_BYTES{return Err(denied())}
        Ok(PreparedGraph{challenge,effect,roles:view.roles})
    }
    pub(crate) fn finish(&mut self,project:&StudyProject,snapshot:&StudySnapshot,runner:&mut StudyRunner,prepared:PreparedGraph,decision:NativeGraphActionDecision)->Wire<NativeGraphControlResult>{
        if !self.enabled||runner.faulted(){return Err(unavailable())}let c=prepared.challenge;
        if !decision.approved||decision.review_id!=c.review_id||decision.request_sha256!=c.request_sha256||decision.review_sha256!=c.review_sha256{return Err(denied())}
        let request=c.request.clone().ok_or_else(invalid)?;
        let outcome=match prepared.effect{
            Effect::Scope(review)=>{let r=runner.apply_graph_control_scope(project,review,true).map_err(|_|uncertain())?;let active=runner.graph_control_scope_active(project,snapshot).map_err(|_|uncertain())?;Outcome::ScopeState(prepared.roles.state(&r,active))},
            Effect::Proposal(review)=>{let proposal_id=review.id().to_owned();let receipt=runner.apply_graph_proposal(project,review,true).map_err(|_|uncertain())?;let (state,revision,digest,pins,recorded)=match receipt{GraphProposalApplyOutcome::Rejected=>(NativeGraphProposalState::Rejected,None,None,vec![],true),GraphProposalApplyOutcome::Applied{graph_revision,digest,pinned_tasks}=>(NativeGraphProposalState::Applied,Some(graph_revision),Some(digest),pinned_tasks,true),GraphProposalApplyOutcome::GraphCommittedAwaitingPins{graph_revision,digest,journal_outcome_recorded}=>(NativeGraphProposalState::CommittedAwaitingPins,Some(graph_revision),Some(digest),vec![],journal_outcome_recorded)};Outcome::Proposal(NativeGraphProposalOutcome{proposal_id,state:state as i32,graph_revision:revision,graph_digest:digest,pinned_task_ids:pins,journal_outcome_recorded:recorded})},
            Effect::Dismiss{proposal_id,revision}=>{runner.dismiss_graph_proposal(project,snapshot,&proposal_id,revision,true).map_err(|_|uncertain())?;Outcome::Proposal(NativeGraphProposalOutcome{proposal_id,state:NativeGraphProposalState::Rejected as i32,journal_outcome_recorded:true,..Default::default()})},
            Effect::Pins(review)=>{let r=runner.apply_graph_pins(project,review,true).map_err(|_|uncertain())?;Outcome::Pins(NativeGraphPinReceipts{items:r.into_iter().map(|p|NativeGraphPinReceipt{task_id:p.task_id,task_revision:p.task_revision,graph_revision:p.pin.graph.revision,graph_digest:p.pin.graph.graph_digest,task_config_digest:p.pin.graph.task_config_digest,changed:p.changed}).collect()})},
        };
        let result=NativeGraphControlResult{outcome:Some(outcome)};
        // A failed post-commit projection is not safe to automatically retry.
        if !valid_result_review(&request,&result,&c){return Err(uncertain())}
        Ok(result)
    }
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn partial_graph_outcome_never_claims_unreviewed_pins_or_digest(){
        let task=id();let proposal=id();let scope=NativeResearchScope{owner_session:id(),project_id:id(),project_generation:1,target:NativeResearchTarget::Main as i32,task_id:None,task_revision:None};
        let req=NativeGraphControlRequest{scope:Some(scope),view_id:id(),action:Some(Action::ProposalDecision(NativeGraphProposalDecision{proposal_id:proposal.clone(),expected_proposal_revision:2,apply:true}))};
        let graph_digest="a".repeat(64);let record=NativeGraphProposal{proposal_id:proposal.clone(),revision:2,sequence:2,project_generation:1,base_revision:0,draft_digest:graph_digest.clone(),coordinator_conversation_id:id(),coordinator_epoch:id(),source_turn:1,edits:vec![NativeGraphEdit{kind:NativeGraphEditKind::IncludeTask as i32,task_id:task.clone(),..Default::default()}],pins:vec![NativeGraphPinTask{task_id:task.clone(),expected_task_revision:1}],state:NativeGraphProposalState::Pending as i32,..Default::default()};
        let mut review=ReviewNativeGraphAction{review_id:id(),request_sha256:digest(&req),review_sha256:String::new(),request:Some(req.clone()),preview:Some(Preview::Proposal(NativeGraphProposalReview{proposal:Some(record),reviewed_digest:graph_digest.clone(),task_labels:vec![NativeGraphTaskLabel{task_id:task.clone(),title:Some("Fixture task".into()),task_revision:Some(1),role:ResearchRole::Researcher as i32}]}))};review.review_sha256=review_digest(&review);assert!(valid_review(&req,&review));
        let result=|state,pins,graph_digest,recorded|NativeGraphControlResult{outcome:Some(Outcome::Proposal(NativeGraphProposalOutcome{proposal_id:proposal.clone(),state,graph_revision:Some(1),graph_digest:Some(graph_digest),pinned_task_ids:pins,journal_outcome_recorded:recorded}))};
        let partial=NativeGraphProposalState::CommittedAwaitingPins as i32;let applied=NativeGraphProposalState::Applied as i32;
        assert!(valid_result_review(&req,&result(partial,vec![],graph_digest.clone(),false),&review));assert!(!valid_result_review(&req,&result(partial,vec![task.clone()],graph_digest.clone(),true),&review));assert!(!valid_result_review(&req,&result(applied,vec![id()],graph_digest.clone(),true),&review));assert!(!valid_result_review(&req,&result(applied,vec![task.clone()],"b".repeat(64),true),&review));assert!(valid_result_review(&req,&result(applied,vec![task],graph_digest,true),&review));
    }
}
