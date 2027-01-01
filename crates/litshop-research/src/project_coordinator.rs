//! Main research identity and owner-side coordinator journal. This state is
//! hosted by the *same* exclusive StudyStore as child tasks, not a second
//! scheduler. A reservation is not a running provider; only a Ready,
//! project-bound SessionManager actor can activate it. No tool grant, process
//! launch, permission or claim is implied by any of these persistent rows.
use super::*;
pub use litshop_plugins::todo_wire::DelegationIntent;
use crate::research_result_tools::{ResultProposal,ResultProposalRequest,MAX_PROPOSALS};
use crate::study_project::{StudyAgentBinding,StudyAgentRole};
use litshop_plugins::{acp_sessions::{SessionManager,SessionPhase},agent_profiles::{AgentLaunchReview,AgentProfile}};
const MAX_MAIN_TODOS:usize=256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum CoordinatorPhase { Reserved, RecordedActive, Closed, Interrupted }
impl CoordinatorPhase { pub(super) fn is_open(self)->bool { matches!(self,Self::Reserved|Self::RecordedActive) } }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorActor {
    pub project_id:String,pub project_generation:u64,pub conversation_id:String,
    pub session_epoch:String,pub agent:AttemptAgentReceipt,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorNativeReceipt {
    pub logical_id:String,pub permit_sequence:u64,pub call_sha256:String,
}
/// Exact claimed XML effect receipt from SessionManager's logical loop.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorXmlReceipt{
    pub logical_id:String,pub permit_sequence:u64,pub call_sha256:String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorControl {
    /// Exact host-admitted control/tool receipt, not supplied by model args.
    pub actor:CoordinatorActor,pub turn:u64,pub request_id:String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub native:Option<CoordinatorNativeReceipt>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub xml:Option<CoordinatorXmlReceipt>,
}
impl CoordinatorControl{
    /// New model-driven effects must carry exactly one accepted transport
    /// receipt. Generic historical owner controls may predate this proof.
    pub(crate) fn has_transport_receipt(&self)->bool{self.native.is_some()!=self.xml.is_some()}
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorText {
    pub value:String,pub source:CoordinatorControl,pub sequence:u64,pub committed_ms:u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorTodo {
    pub id:String,pub title:String,pub revision:u64,pub status:TodoStatus,
    pub created_ms:u64,pub updated_ms:u64,pub started_ms:Option<u64>,
    pub ended_ms:Option<u64>,pub invalidated_ms:Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorDelegation {
    pub task_id:String,pub sequence:u64,pub origin:CoordinatorControl,pub target_role:AttemptRoleReceipt,pub created_ms:u64,
    #[serde(default,skip_serializing_if="DelegationIntent::is_one_shot")]
    pub intent:DelegationIntent,
}
/// One durable creation-time reservation, before any owner launch approval.
/// Original delegation remains immutable; only explicit owner rebind updates
/// the current coordinator receipt. No executable/reference/network grant.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResidentVerifierReservation{
    pub task_id:String,pub origin_sequence:u64,pub sequence:u64,pub task_revision:u64,
    pub coordinator:CoordinatorActor,pub target_role:AttemptRoleReceipt,pub committed_ms:u64,
}
/// Latest owner-reviewed assignment of the one persistent literature
/// verifier. Earlier assignments remain immutable Coordinator journal events.
/// This binds task/actor only, not a process launch or external permission.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResidentVerifierBinding{
    pub task_id:String,pub coordinator:CoordinatorActor,pub target_role:AttemptRoleReceipt,
    pub association_revision:Option<String>,pub sequence:u64,pub committed_ms:u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorProgress {
    pub project_id:String,pub conversation_id:String,pub revision:u64,
    /// Durable observation, NOT an assertion that the OS process is live now.
    pub phase:CoordinatorPhase,pub agent:AttemptAgentReceipt,pub actor:Option<CoordinatorActor>,
    pub auxiliary_fingerprint:Option<String>,
    pub title:Option<CoordinatorText>,pub summary:Option<CoordinatorText>,
    pub checklist:BTreeMap<String,CoordinatorTodo>,pub delegations:BTreeMap<String,CoordinatorDelegation>,
    pub updated_ms:u64,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub resident_verifier:Option<ResidentVerifierBinding>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub resident_reservation:Option<ResidentVerifierReservation>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub result_proposals:BTreeMap<String,ResultProposal>,
}
impl CoordinatorProgress{
    /// Canonical one-slot identity, including already approved legacy residents.
    pub fn resident_task_id(&self)->Option<&str>{self.resident_reservation.as_ref().map(|r|r.task_id.as_str()).or_else(||self.resident_verifier.as_ref().map(|r|r.task_id.as_str()))}
}
#[derive(Clone,Default)]
pub(super) struct CoordinatorProjection {
    pub(super) main:Option<CoordinatorProgress>,
    epochs:BTreeSet<String>, requests:BTreeSet<(String,String)>,
    native_requests:BTreeSet<(String,String,u64,u64,String)>,
    xml_requests:BTreeSet<(String,String,u64,u64,String)>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="snake_case",deny_unknown_fields)]
pub(super) enum CoordinatorEvent {
    Reserve{project:String,conversation:String,expected:Option<u64>,agent:AttemptAgentReceipt,auxiliary_fingerprint:Option<String>},
    Activate{expected:u64,actor:CoordinatorActor},
    Close{expected:u64}, Recover{expected:u64},
    Title{expected:u64,source:CoordinatorControl,value:String},
    Summary{expected:u64,source:CoordinatorControl,value:String},
    TodoAdd{expected:u64,source:CoordinatorControl,id:String,title:String},
    TodoStatus{expected:u64,source:Option<CoordinatorControl>,id:String,item_revision:u64,status:TodoStatus,reason:String},
    Delegate{expected:u64,source:CoordinatorControl,id:String,spec:TaskSpec,agent:TaskAgentChoice,target_role:AttemptRoleReceipt,#[serde(default,skip_serializing_if="DelegationIntent::is_one_shot")] intent:DelegationIntent},
    RebindResidentReservation{expected:u64,previous:u64,actor:CoordinatorActor,task:String,task_revision:u64,target_role:AttemptRoleReceipt},
    ProposeResult{expected:u64,source:CoordinatorControl,id:String,request:ResultProposalRequest},
    ResidentVerifier{expected:u64,previous:Option<u64>,actor:CoordinatorActor,task:String,task_revision:u64,target_role:AttemptRoleReceipt,association_revision:Option<String>,#[serde(default,skip_serializing_if="is_false")]owner_renewal:bool},
}
fn nonblank(s:&str,max:usize)->bool {
    !s.is_empty()&&s.trim()==s&&s.chars().count()<=max&&!s.chars().any(char::is_control)
}
impl CoordinatorProjection {
    fn exact(&self,expected:u64)->Result<&CoordinatorProgress>{
        let m=self.main.as_ref().context("No explicit main Coordinator")?;
        ensure!(m.revision==expected,"Main Coordinator revision changed");Ok(m)
    }
    pub(super) fn control(&mut self,expected:u64,source:&CoordinatorControl)->Result<()> {
        let m=self.exact(expected)?;
        ensure!(m.phase==CoordinatorPhase::RecordedActive&&m.actor.as_ref()==Some(&source.actor)
            &&source.turn>0&&valid_id(&source.request_id),"Stale Coordinator actor or control");
        ensure!(!(source.native.is_some()&&source.xml.is_some()),"Coordinator control cannot combine two transport receipts");
        if let Some(n)=&source.native{
            ensure!(valid_id(&n.logical_id)&&n.permit_sequence>0&&n.call_sha256.len()==64&&n.call_sha256.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c)),
                "Invalid accepted native Coordinator receipt");
            ensure!(self.native_requests.insert((source.actor.session_epoch.clone(),n.logical_id.clone(),source.turn,n.permit_sequence,n.call_sha256.clone())),
                "Accepted native Coordinator receipt already used");
        }
        if let Some(x)=&source.xml{
            ensure!(valid_id(&x.logical_id)&&x.permit_sequence>0&&x.call_sha256.len()==64&&x.call_sha256.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c)),
                "Invalid claimed XML Coordinator receipt");
            ensure!(self.xml_requests.insert((source.actor.session_epoch.clone(),x.logical_id.clone(),source.turn,x.permit_sequence,x.call_sha256.clone())),
                "Claimed XML Coordinator receipt already used");
        }
        ensure!(self.requests.insert((source.actor.session_epoch.clone(),source.request_id.clone())),
            "Coordinator control receipt already used");
        Ok(())
    }
}
impl Projection {
    pub(super) fn apply_coordinator(&mut self,seq:u64,event:&CoordinatorEvent,current:bool)->Result<()> {
        use CoordinatorEvent::*;
        match event {
            Reserve{project,conversation,expected,agent,auxiliary_fingerprint}=>{
                ensure!(auxiliary_fingerprint.as_ref().is_none_or(|v|v.len()==64&&v.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))),"Invalid Coordinator auxiliary fingerprint");
                ensure!(!self.tasks.values().any(|t|t.task.status.is_active()&&t.timeline.last_agent.as_ref().and_then(|a|a.role.as_ref()).is_some_and(|r|r.role==StudyAgentRole::Coordinator)),"Legacy Coordinator still active");
                agent.validate()?;
                ensure!(valid_id(project)&&valid_id(conversation)&&agent.role.as_ref().is_some_and(|r|r.project_id==*project&&r.role==StudyAgentRole::Coordinator),"Invalid Coordinator role receipt");
                if let Some(m)=self.coordinator.main.as_mut(){
                    ensure!(Some(m.revision)==*expected&&!m.phase.is_open()&&m.project_id==*project&&m.conversation_id==*conversation,
                        "Main Coordinator already reserved or identity changed");
                    m.phase=CoordinatorPhase::Reserved;m.agent=agent.clone();m.actor=None;m.auxiliary_fingerprint=auxiliary_fingerprint.clone();
                    // Permanent title retained; old summary remains attributed
                    // to its actual historical actor until a new control commits.
                }else{
                    ensure!(expected.is_none()&&!self.tasks.contains_key(conversation),"Main Coordinator identity collision");
                    self.coordinator.main=Some(CoordinatorProgress{project_id:project.clone(),
                        conversation_id:conversation.clone(),revision:seq,phase:CoordinatorPhase::Reserved,
                        agent:agent.clone(),actor:None,auxiliary_fingerprint:auxiliary_fingerprint.clone(),title:None,summary:None,checklist:BTreeMap::new(),
                        delegations:BTreeMap::new(),updated_ms:0,resident_verifier:None,resident_reservation:None,result_proposals:BTreeMap::new()});
                }
            },
            Activate{expected,actor}=>{
                let m=self.coordinator.exact(*expected)?;
                ensure!(m.phase==CoordinatorPhase::Reserved&&actor.project_id==m.project_id&&actor.conversation_id==m.conversation_id
                    &&actor.agent==m.agent&&valid_id(&actor.session_epoch)
                    &&actor.agent.role.as_ref().is_some_and(|r|r.project_generation==actor.project_generation),"Invalid Coordinator activation");
                ensure!(self.coordinator.epochs.insert(actor.session_epoch.clone()),"Coordinator epoch replay");
                let m=self.coordinator.main.as_mut().unwrap();m.actor=Some(actor.clone());m.phase=CoordinatorPhase::RecordedActive;
            },
            Close{expected}|Recover{expected}=>{
                ensure!(self.coordinator.exact(*expected)?.phase.is_open(),"Coordinator already terminal");
                let m=self.coordinator.main.as_mut().unwrap();
                m.phase=if matches!(event,Close{..}){CoordinatorPhase::Closed}else{CoordinatorPhase::Interrupted};
            },
            Title{expected,source,value}|Summary{expected,source,value}=>{
                self.coordinator.control(*expected,source)?;
                let m=self.coordinator.main.as_mut().unwrap();
                let slot=if matches!(event,Title{..}){
                    ensure!(m.title.is_none()&&nonblank(value,16),"Permanent title already committed or invalid");&mut m.title
                }else{
                    ensure!(nonblank(value,128),"Invalid progress summary");&mut m.summary
                };
                *slot=Some(CoordinatorText{value:value.clone(),source:source.clone(),sequence:seq,committed_ms:0});
            },
            TodoAdd{expected,source,id,title}=>{
                self.coordinator.control(*expected,source)?;
                let m=self.coordinator.main.as_mut().unwrap();
                ensure!(valid_id(id)&&nonblank(title,128)&&m.checklist.len()<MAX_MAIN_TODOS&&!m.checklist.contains_key(id),"Invalid Coordinator checklist item");
                m.checklist.insert(id.clone(),CoordinatorTodo{id:id.clone(),title:title.clone(),revision:seq,status:crate::study_scheduler::TodoStatus::Pending,
                    created_ms:0,updated_ms:0,started_ms:None,ended_ms:None,invalidated_ms:None});
            },
            TodoStatus{expected,source,id,item_revision,status,reason}=>{
                if let Some(source)=source { self.coordinator.control(*expected,source)?; }else{self.coordinator.exact(*expected)?;}
                bounded(reason,MAX_TEXT,true,"Coordinator checklist reason")?;
                let item=self.coordinator.main.as_mut().unwrap().checklist.get_mut(id).context("Unknown Coordinator checklist item")?;
                ensure!(item.revision==*item_revision&&item.status!=crate::study_scheduler::TodoStatus::Invalidated&&item.status!=*status,"Stale or terminal Coordinator checklist item");
                if *status==crate::study_scheduler::TodoStatus::Invalidated {ensure!(!reason.trim().is_empty(),"Invalidation reason required");}
                item.status=*status;item.revision=seq;
            },
            ProposeResult{expected,source,id,request}=>{
                self.coordinator.control(*expected,source)?;
                request.validate()?;
                let main=self.coordinator.main.as_mut().unwrap();
                ensure!(request.expected_main_revision==*expected&&source.has_transport_receipt()&&valid_id(id)&&main.result_proposals.len()<MAX_PROPOSALS&&!main.result_proposals.contains_key(id),"invalid/replayed result proposal");
                main.result_proposals.insert(id.clone(),ResultProposal{id:id.clone(),request:request.clone(),origin:source.clone(),sequence:seq,created_ms:0});
            },
            ResidentVerifier{expected,previous,actor,task,task_revision,target_role,association_revision,owner_renewal}=>{
                let main=self.coordinator.exact(*expected)?;
                ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(actor)&&target_role.project_id==actor.project_id&&target_role.project_generation==actor.project_generation&&target_role.role==StudyAgentRole::Verifier,"Resident verifier Coordinator/role mismatch");
                let original=main.delegations.get(task).context("Missing original resident delegation")?;
                ensure!(original.target_role.role==StudyAgentRole::Verifier,"Original task was not a Verifier");
                let t=self.current(task,*task_revision)?;
                ensure!(t.task.parent_id.is_none()&&t.task.dependencies.is_empty()&&t.task.assigned_agent.as_ref().is_some_and(|a|a.binding.as_ref()==Some(&(target_role.binding_id.clone(),target_role.binding_revision))),"Resident verifier task assignment changed");
                if let Some(old)=&main.resident_verifier{
                    ensure!(*owner_renewal||!current&&main.resident_reservation.is_none()&&self.typed_resident_task.as_deref()!=Some(task.as_str()),"Resident renewal requires a new explicit owner marker");
                    if *owner_renewal{
                        ensure!(old.coordinator.project_generation<=actor.project_generation&&old.target_role.binding_id==target_role.binding_id&&old.target_role.binding_revision==target_role.binding_revision
                            &&t.graph_pin.is_none()&&!self.tasks.values().any(|r|r.task.id!=*task&&(r.task.dependencies.contains(task)||r.task.parent_id.as_ref()==Some(task))),"Resident renewal cannot change role, regress generation or acquire task dependencies");
                    }
                    ensure!(*previous==Some(old.sequence)&&old.task_id==*task&&matches!(t.task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed|TaskStatus::Pending)
                        &&association_revision.as_ref().is_some_and(|v|v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))
                        &&(old.coordinator!=*actor||old.association_revision!=*association_revision||matches!(t.task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed)),"Stale resident scope renewal or different task");
                }else{
                    ensure!(!*owner_renewal&&previous.is_none()&&association_revision.as_ref().is_none_or(|r|r.len()==64&&r.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))&&t.task.status==TaskStatus::Pending,"Invalid first resident assignment");
                    if let Some(reserved)=&main.resident_reservation{
                        ensure!(association_revision.is_some()&&reserved.task_id==*task&&reserved.task_revision==*task_revision&&reserved.coordinator==*actor&&reserved.target_role==*target_role&&original.intent==DelegationIntent::ResidentVerifier&&original.sequence==reserved.origin_sequence&&t.graph_pin.is_none(),"First resident assignment needs the exact current reserved task and actor");
                    }else{ensure!(!current&&original.origin.actor==*actor&&original.target_role==*target_role,"New resident must be explicitly reserved by Coordinator; legacy history only");}
                }
                let config=if *owner_renewal{t.task.prompt_config.as_ref().map(|c|c.resident_rebind(&actor.project_id,actor.project_generation,&actor.conversation_id,&target_role.binding_id,target_role.binding_revision)).transpose()?}else{t.task.prompt_config.clone()};
                // A newly reviewed association on a Pending resident is an
                // actual task authority change even when the preserved prompt
                // text/generation is identical. Advance its revision so all
                // old launch/manual reviews become stale and the owner RPC
                // can return an unambiguous strictly newer receipt. A terminal
                // renewal already advances through its subsequent typed Retry.
                let pending_renewal=*owner_renewal&&t.task.status==TaskStatus::Pending;
                if pending_renewal||config!=t.task.prompt_config{self.update(task,seq,|r|r.task.prompt_config=config);}
                if *owner_renewal{self.typed_resident_task=Some(task.clone());}
                self.coordinator.main.as_mut().unwrap().resident_verifier=Some(ResidentVerifierBinding{task_id:task.clone(),coordinator:actor.clone(),target_role:target_role.clone(),association_revision:association_revision.clone(),sequence:seq,committed_ms:0});
            },
            RebindResidentReservation{expected,previous,actor,task,task_revision,target_role}=>{
                let main=self.coordinator.exact(*expected)?;let reserved=main.resident_reservation.as_ref().context("No dedicated reservation")?;
                let t=self.current(task,*task_revision)?;
                ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(actor)&&main.resident_verifier.is_none()&&reserved.sequence==*previous&&reserved.task_id==*task&&reserved.task_revision==*task_revision&&reserved.coordinator!=*actor
                    &&t.task.status==TaskStatus::Pending&&t.task.parent_id.is_none()&&t.task.dependencies.is_empty()&&t.graph_pin.is_none()
                    &&target_role.project_id==actor.project_id&&target_role.project_generation==actor.project_generation&&target_role.role==StudyAgentRole::Verifier
                    &&reserved.target_role.binding_id==target_role.binding_id&&reserved.target_role.binding_revision==target_role.binding_revision
                    &&t.task.assigned_agent.as_ref().is_some_and(|a|a.binding.as_ref()==Some(&(target_role.binding_id.clone(),target_role.binding_revision))),"Stale or conflicting resident reservation rebind");
                let config=t.task.prompt_config.as_ref().map(|c|c.resident_rebind(&actor.project_id,actor.project_generation,&actor.conversation_id,&target_role.binding_id,target_role.binding_revision)).transpose()?;
                self.update(task,seq,|r|r.task.prompt_config=config);
                let r=self.coordinator.main.as_mut().unwrap().resident_reservation.as_mut().unwrap();r.coordinator=actor.clone();r.target_role=target_role.clone();r.sequence=seq;r.task_revision=seq;r.committed_ms=0;
            },
            Delegate{expected,source,id,spec,agent,target_role,intent}=>{
                self.coordinator.control(*expected,source)?;
                let m=self.coordinator.main.as_ref().unwrap();
                ensure!(id!=&m.conversation_id&&spec.parent_id.is_none()&&agent.binding.is_some(),"Coordinator delegation needs exact child role, not dummy parent");
                agent.validate()?;
                ensure!(target_role.project_id==source.actor.project_id&&target_role.project_generation==source.actor.project_generation
                    &&agent.binding.as_ref()==Some(&(target_role.binding_id.clone(),target_role.binding_revision))
                    &&target_role.role.is_delegatable()
                    &&nonblank(&target_role.name,128),"Invalid child role provenance");
                if *intent==DelegationIntent::ResidentVerifier{ensure!(target_role.role==StudyAgentRole::Verifier&&spec.dependencies.is_empty()&&m.resident_task_id().is_none(),"Research already has a resident reservation/assignment or candidate is not an independent Verifier");}
                // Same canonical pending-task insertion and dependency checks.
                let mut authored=spec.clone();let config=authored.prompt_config.take();
                if let Some(config)=&config{config.validate_origin(&source.actor.project_id,source.actor.project_generation,&m.conversation_id,&target_role.binding_id,target_role.binding_revision,Some(target_role.role))?;}
                self.apply(seq,&Action::Add{id:id.clone(),spec:authored},current)?;
                let task=&mut self.tasks.get_mut(id).expect("inserted child").task;task.assigned_agent=Some(agent.clone());task.prompt_config=config;
                let m=self.coordinator.main.as_mut().unwrap();
                m.delegations.insert(id.clone(),CoordinatorDelegation{task_id:id.clone(),sequence:seq,origin:source.clone(),target_role:target_role.clone(),created_ms:0,intent:*intent});
                if *intent==DelegationIntent::ResidentVerifier{m.resident_reservation=Some(ResidentVerifierReservation{task_id:id.clone(),origin_sequence:seq,sequence:seq,task_revision:seq,coordinator:source.actor.clone(),target_role:target_role.clone(),committed_ms:0});}
            },
        }
        self.coordinator.main.as_mut().expect("validated Coordinator").revision=seq;
        Ok(())
    }
    pub(super) fn observe_coordinator(&mut self,event:&CoordinatorEvent,time:u64){
        use CoordinatorEvent::*;
        let Some(m)=self.coordinator.main.as_mut() else{return};
        m.updated_ms=time;
        match event{
            Title{..}=>m.title.as_mut().unwrap().committed_ms=time,
            Summary{..}=>m.summary.as_mut().unwrap().committed_ms=time,
            TodoAdd{id,..}=>{let i=m.checklist.get_mut(id).unwrap();i.created_ms=time;i.updated_ms=time;},
            TodoStatus{id,status,..}=>{let i=m.checklist.get_mut(id).unwrap();i.updated_ms=time;
                match status{crate::study_scheduler::TodoStatus::Pending=>{i.started_ms=None;i.ended_ms=None},crate::study_scheduler::TodoStatus::Running=>{i.started_ms=Some(time);i.ended_ms=None},crate::study_scheduler::TodoStatus::Done=>i.ended_ms=Some(time),crate::study_scheduler::TodoStatus::Invalidated=>i.invalidated_ms=Some(time)}},
            ProposeResult{id,..}=>m.result_proposals.get_mut(id).unwrap().created_ms=time,
            ResidentVerifier{..}=>m.resident_verifier.as_mut().unwrap().committed_ms=time,
            RebindResidentReservation{..}=>m.resident_reservation.as_mut().unwrap().committed_ms=time,
            Delegate{id,intent,..}=>{m.delegations.get_mut(id).unwrap().created_ms=time;if *intent==DelegationIntent::ResidentVerifier{m.resident_reservation.as_mut().unwrap().committed_ms=time;}let t=&mut self.tasks.get_mut(id).unwrap().timeline;t.created_ms=time;t.updated_ms=time;},
            _=>{},
        }
    }
}

/// Owner launch review is an inert proposal. Calling approve must happen
/// from the trusted local owner host after displaying the exact profile/role.
pub struct MainCoordinatorReview {
    snapshot:ProjectSnapshot,binding:StudyAgentBinding,review:AgentLaunchReview,
    conversation_id:String,expected:Option<u64>,agent:AttemptAgentReceipt,
}
impl MainCoordinatorReview{
    pub fn conversation_id(&self)->&str{&self.conversation_id}
    pub fn profile(&self)->&AgentProfile{self.review.profile()}
    /// Exact native-only executable/hash/route review, never serialized.
    pub fn launch(&self)->&AgentLaunchReview{&self.review}
    pub fn binding(&self)->&StudyAgentBinding{&self.binding}
}
/// No callback under the project lock; this is only the final actor fence.
impl CoordinatorActor {
    pub(crate) fn ready_on(&self,sessions:&SessionManager)->bool{
        sessions.project_main_ready_status(&self.conversation_id,&self.project_id,self.project_generation,&self.session_epoch).is_some_and(|s|
            s.binding.profile_id==self.agent.profile_id&&s.binding.profile_revision==self.agent.profile_revision&&s.binding.executable_sha256==self.agent.executable_sha256)
    }
    pub(crate) fn checked_ready_guard(&self,sessions:&SessionManager)->Result<litshop_plugins::acp::OwnedTurnGuard>{
        ensure!(self.ready_on(sessions),"Exact ready Coordinator unavailable");
        let guard=sessions.live_project_main_actor_guard(&self.conversation_id,&self.project_id,self.project_generation,&self.session_epoch)?;
        ensure!(guard()&&self.ready_on(sessions),"Exact ready Coordinator changed");Ok(guard)
    }
}
fn check_scope(project:&StudyProject,snapshot:&ProjectSnapshot,actor:&CoordinatorActor)->Result<()>{
    ensure!(actor.project_id==snapshot.id&&actor.project_generation==snapshot.generation&&actor.agent.role.as_ref().is_some_and(|r|
        r.project_id==snapshot.id&&r.project_generation==snapshot.generation&&project.role_routing().is_ok_and(|routes|routes.find(snapshot,&r.binding_id).is_some_and(|b|b.role==StudyAgentRole::Coordinator&&b.revision==r.binding_revision&&b.profile_id==actor.agent.profile_id))),
        "Coordinator project or role changed");
    project.revalidate()
}
impl StudyStore {
    pub fn coordinator_progress(&self)->Result<Option<CoordinatorProgress>>{self.healthy()?;Ok(self.state.coordinator.main.clone())}
    pub fn is_resident_task(&self,task:&str)->Result<bool>{self.healthy()?;Ok(self.state.resident_task(task,true))}
    pub fn resident_task_id(&self)->Result<Option<String>>{self.healthy()?;Ok(self.state.coordinator.main.as_ref().and_then(|m|m.resident_task_id().map(str::to_owned)))}
    pub fn prepare_main_coordinator(&self,project:&StudyProject,snapshot:&ProjectSnapshot,binding:&StudyAgentBinding,
        review:AgentLaunchReview,prompt_sha256:String)->Result<MainCoordinatorReview>{
        let conversation_id=self.coordinator_progress()?.map(|m|m.conversation_id).unwrap_or_else(new_id);
        self.prepare_main_coordinator_with_id(project,snapshot,binding,review,prompt_sha256,conversation_id)
    }
    /// The initial conversation UUID must exist before the task-level
    /// capability directory is frozen into the reviewed prompt. This is only
    /// an inert local identifier; the later Reserve transaction remains the
    /// sole admission and compare-and-swap point.
    pub(crate) fn prepare_main_coordinator_with_id(&self,project:&StudyProject,snapshot:&ProjectSnapshot,binding:&StudyAgentBinding,
        review:AgentLaunchReview,prompt_sha256:String,conversation_id:String)->Result<MainCoordinatorReview>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&project.is_agent_binding_current(&snapshot.id,snapshot.generation,binding)
            &&review.cwd().is_none()&&binding.role==StudyAgentRole::Coordinator&&binding.role.allows_profile(review.profile())&&binding.profile_id==review.profile().id,
            "Invalid exact project Coordinator profile");
        let old=self.state.coordinator.main.as_ref();ensure!(old.is_none_or(|m|!m.phase.is_open()),"Main Coordinator already reserved or open");
        ensure!(uuid::Uuid::parse_str(&conversation_id).is_ok_and(|id|id.get_version_num()==4&&id.to_string()==conversation_id)
            &&old.is_none_or(|m|m.conversation_id==conversation_id),"Coordinator conversation changed");
        let agent=AttemptAgentReceipt{prompt_graph:None, profile_id:review.profile().id.clone(),profile_revision:review.profile().revision,
            profile_name:review.profile().name.clone(),executable_sha256:review.sha256().into(),prompt_sha256,
            role:Some(AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:binding.id.clone(),
                binding_revision:binding.revision,role:StudyAgentRole::Coordinator,name:binding.name.clone()})};agent.validate()?;
        Ok(MainCoordinatorReview{snapshot:snapshot.clone(),binding:binding.clone(),review,conversation_id,expected:old.map(|m|m.revision),agent})
    }
    pub fn reserve_main_coordinator(&mut self,project:&StudyProject,review:MainCoordinatorReview,approved:bool,guard:&dyn Fn()->bool)->Result<(String,AgentLaunchReview)>{
        ensure!(approved&&self.root==project.root().join("schedule"),"Coordinator launch not approved");
        let id=review.conversation_id;project.try_with_reviewed_snapshot(&review.snapshot,||{
            self.append_guarded(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:review.snapshot.id.clone(),conversation:id.clone(),
                expected:review.expected,agent:review.agent,auxiliary_fingerprint:review.review.auxiliary_fingerprint()}}],guard)
        })?;Ok((id,review.review))
    }
    /// The host opens the reserved ID using existing SessionManager then binds
    /// exact main TranscriptScope. Provider must genuinely reach Ready.
    pub fn activate_main_coordinator(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,sessions:&SessionManager,guard:&dyn Fn()->bool)->Result<CoordinatorActor>{
        let m=self.coordinator_progress()?.context("Missing reservation")?;
        let status=sessions.project_main_status(&m.conversation_id,&snapshot.id,snapshot.generation).context("No exact project ACP actor")?;
        ensure!(status.phase==SessionPhase::Ready&&status.remote_id.is_some()&&status.binding.profile_id==m.agent.profile_id
            &&status.binding.profile_revision==m.agent.profile_revision&&status.binding.executable_sha256==m.agent.executable_sha256
            &&status.binding.auxiliary_fingerprint==m.auxiliary_fingerprint&&status.binding.cwd_fingerprint.is_none(),
            "Coordinator ACP actor not ready or differs from reviewed profile");
        let actor=CoordinatorActor{project_id:snapshot.id.clone(),project_generation:snapshot.generation,conversation_id:m.conversation_id,
            session_epoch:status.session_epoch,agent:m.agent};
        check_scope(project,snapshot,&actor)?;
        self.write_main(project,snapshot,CoordinatorEvent::Activate{expected:m.revision,actor:actor.clone()},guard)?;
        Ok(actor)
    }
    /// Closure must follow actual worker reap. Reserved launch failure can
    /// close only if there is no actor entry or a returned worker.
    pub fn close_main_coordinator(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,sessions:&SessionManager,guard:&dyn Fn()->bool)->Result<()>{
        let m=self.coordinator_progress()?.context("Unknown Coordinator")?;
        let status=sessions.status(&m.conversation_id);
        ensure!(match (&m.actor,status){(Some(a),Some(s))=>a.session_epoch==s.session_epoch&&sessions.worker_reaped(&m.conversation_id,&s.session_epoch),
            (None,Some(s))=>sessions.worker_reaped(&m.conversation_id,&s.session_epoch),(None,None)=>true,_=>false},"Coordinator worker not reaped");
        self.write_main(project,snapshot,CoordinatorEvent::Close{expected:m.revision},guard)
    }
    fn write_main(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,operation:CoordinatorEvent,guard:&dyn Fn()->bool)->Result<()>{
        ensure!(project.root().join("schedule")==self.root&&self.state.coordinator.main.as_ref().is_some_and(|m|m.project_id==snapshot.id),"Coordinator scope mismatch");
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(vec![Action::Coordinator{operation}],guard))
    }
    /// Host must supply receipt of the accepted *same actor* dedicated control
    /// reply. This is a durable sink, not a timer or provider control transport.
    /// No user message or invented summary is written by this module.
    pub fn commit_main_metadata(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:u64,source:CoordinatorControl,title:bool,value:String,guard:&dyn Fn()->bool)->Result<()>{
        check_scope(project,snapshot,&source.actor)?;
        let op=if title{CoordinatorEvent::Title{expected,source,value}}else{CoordinatorEvent::Summary{expected,source,value}};
        self.write_main(project,snapshot,op,guard)
    }
    pub fn add_main_todo(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:u64,source:CoordinatorControl,title:String,guard:&dyn Fn()->bool)->Result<String>{
        check_scope(project,snapshot,&source.actor)?;let id=new_id();
        self.write_main(project,snapshot,CoordinatorEvent::TodoAdd{expected,source,id:id.clone(),title},guard)?;Ok(id)
    }
    pub fn set_main_todo(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:u64,source:Option<CoordinatorControl>,owner_approved:bool,id:String,item_revision:u64,status:TodoStatus,reason:String,guard:&dyn Fn()->bool)->Result<()>{
        if let Some(source)=&source{check_scope(project,snapshot,&source.actor)?;}else{ensure!(owner_approved,"Owner checkbox not approved");}
        self.write_main(project,snapshot,CoordinatorEvent::TodoStatus{expected,source,id,item_revision,status,reason},guard)
    }
    /// An admitted main Coordinator may record an exact selected result
    /// candidate. No publication or workspace mutation occurs.
    pub(crate) fn propose_main_result(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,source:CoordinatorControl,request:ResultProposalRequest,guard:&dyn Fn()->bool)->Result<String>{
        // Everything in this block is a read-only preflight. A bad hash,
        // stale actor or revoked lease proves no proposal was appended, so
        // report a definite denial and permit a corrected later tool call.
        // Do not classify errors from the actual journal append this way:
        // a failed post-commit observation may have recorded the proposal.
        let preflight=(||->Result<u64>{
            check_scope(project,snapshot,&source.actor)?;
            let main=self.coordinator_progress()?.context("Coordinator unavailable")?;
            ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(&source.actor)&&main.revision==request.expected_main_revision&&main.result_proposals.len()<MAX_PROPOSALS&&source.has_transport_receipt(),"proposal actor or revision unavailable");
            crate::research_result_tools::verify_proposal(project,&request,guard)?;
            Ok(main.revision)
        })().map_err(|_|litshop_plugins::acp::native_research_denied())?;
        let id=new_id();
        self.write_main(project,snapshot,CoordinatorEvent::ProposeResult{expected:preflight,source,id:id.clone(),request},guard)?;
        Ok(id)
    }
    /// Pending child creation only. Caller independently authorizes this
    /// native/XML invocation and pins the exact candidate profile/revision.
    /// No result claim, launch or grant happens here.
    pub fn delegate_main_task(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:u64,source:CoordinatorControl,
        spec:TaskSpec,binding:&StudyAgentBinding,profile:&AgentProfile,guard:&dyn Fn()->bool)->Result<String>{
        self.delegate_main_task_with_intent(project,snapshot,expected,source,spec,binding,profile,DelegationIntent::OneShot,guard)
    }
    pub fn delegate_main_task_with_intent(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,expected:u64,source:CoordinatorControl,
        spec:TaskSpec,binding:&StudyAgentBinding,profile:&AgentProfile,intent:DelegationIntent,guard:&dyn Fn()->bool)->Result<String>{
        check_scope(project,snapshot,&source.actor)?;
        ensure!(intent.is_one_shot()||(binding.role==StudyAgentRole::Verifier&&spec.dependencies.is_empty()&&spec.parent_id.is_none()&&self.resident_task_id()?.is_none()),"Dedicated resident reservation unavailable");
        ensure!(binding.role.is_delegatable()
            &&!binding.retired&&project.role_routing()?.find(snapshot,&binding.id)==Some(binding)&&binding.profile_id==profile.id&&profile.enabled&&binding.role.allows_profile(profile),"Invalid child role/profile");
        profile.validate()?;
        let id=new_id();let agent=TaskAgentChoice{profile_id:profile.id.clone(),profile_revision:profile.revision,binding:Some((binding.id.clone(),binding.revision))};
        let target_role=AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:binding.id.clone(),binding_revision:binding.revision,role:binding.role,name:binding.name.clone()};
        self.write_main(project,snapshot,CoordinatorEvent::Delegate{expected,source,id:id.clone(),spec,agent,target_role,intent},guard)?;Ok(id)
    }
    /// First persistent assignment recorded only after explicit task launch
    /// approval. Does not authorize a provider or create a task.
    pub(crate) fn record_resident_verifier(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,task:&StudyTask,role:&AttemptRoleReceipt,association:Option<&crate::resident_associations::ResidentAssociationLease>,guard:&dyn Fn()->bool)->Result<()> {
        ensure!(guard()&&association.is_some_and(|a|a.belongs_to(project,snapshot)&&a.current()),"Exact reviewed resident association required");
        // write_main holds the exact project snapshot lock; check sources
        // and revocation without recursively acquiring that same lock.
        let scoped=||guard()&&association.is_none_or(|a|a.sources_current());
        let revision=association.map(|a|a.revision().association_revision.clone());
        let main=self.coordinator_progress()?.context("Coordinator unavailable")?;let actor=main.actor.as_ref().context("Coordinator inactive")?;
        if let Some(old)=&main.resident_verifier{ensure!(old.task_id==task.id&&old.coordinator==*actor&&old.target_role==*role&&revision.as_ref().is_none_or(|r|old.association_revision.as_ref()==Some(r)),"Resident verifier requires explicit same-task renewal");return Ok(())}
        check_scope(project,snapshot,actor)?;
        self.write_main(project,snapshot,CoordinatorEvent::ResidentVerifier{expected:main.revision,previous:None,actor:actor.clone(),task:task.id.clone(),task_revision:task.revision,target_role:role.clone(),association_revision:revision,owner_renewal:false},&scoped)
    }
    /// Explicit owner action over the pre-first-launch reservation. No
    /// association/route approval or process claim is transferred by this event.
    pub(crate) fn rebind_resident_reservation(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,coordinator_sessions:&SessionManager,task_id:&str,expected_task:u64,expected_reservation:u64,approved:bool,guard:&dyn Fn()->bool)->Result<String>{
        ensure!(approved&&guard()&&self.root==project.root().join("schedule"),"Resident reservation rebind not approved");
        let main=self.coordinator_progress()?.context("Coordinator unavailable")?;let actor=main.actor.as_ref().context("Coordinator inactive")?;check_scope(project,snapshot,actor)?;
        let reserved=main.resident_reservation.as_ref().context("No reserved Verifier")?;
        ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.resident_verifier.is_none()&&reserved.task_id==task_id&&reserved.sequence==expected_reservation&&reserved.task_revision==expected_task&&reserved.coordinator!=*actor,"Reservation rebind changed");
        let authority=actor.checked_ready_guard(coordinator_sessions)?;
        let live=||actor.ready_on(coordinator_sessions);
        let t=self.state.current(task_id,expected_task)?;ensure!(t.task.status==TaskStatus::Pending,"Reservation no longer pending");
        let assigned=t.task.assigned_agent.as_ref().context("Reserved role missing")?;let (id,rev)=assigned.binding.as_ref().context("Reserved role missing")?;
        let routes=project.role_routing()?;let role=routes.find(snapshot,id).context("Reserved role not available")?;
        ensure!(role.role==StudyAgentRole::Verifier&&!role.retired&&role.revision==*rev&&role.profile_id==assigned.profile_id,"Reserved role changed; explicit owner role repair required");
        let target_role=AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:role.id.clone(),binding_revision:role.revision,role:role.role,name:role.name.clone()};
        ensure!(authority()&&live(),"Current ready Coordinator changed before reservation rebind");
        self.write_main(project,snapshot,CoordinatorEvent::RebindResidentReservation{expected:main.revision,previous:expected_reservation,actor:actor.clone(),task:task_id.into(),task_revision:expected_task,target_role},&||guard()&&live())?;
        Ok(task_id.into())
    }
    /// Explicit owner-reviewed scope renewal after the old attempt is
    /// terminal. Existing task ID and historical delegation are preserved;
    /// no model-origin receipt is fabricated. A genuinely active new main
    /// Coordinator, current role binding and exact independently reviewed
    /// association scope are required. Retrying the same task is atomic with
    /// recording the renewal. The caller still reviews the next launch.
    pub fn renew_resident_verifier(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,coordinator_sessions:&SessionManager,
        association:&crate::resident_associations::ResidentAssociationLease,approved:bool,guard:&dyn Fn()->bool)->Result<String>{
        ensure!(approved&&guard()&&association.belongs_to(project,snapshot)&&association.current()&&self.root==project.root().join("schedule"),"Resident scope renewal not approved");
        let main=self.coordinator_progress()?.context("Coordinator unavailable")?;let actor=main.actor.as_ref().context("Coordinator inactive")?;
        let prior=main.resident_verifier.as_ref().context("No persistent verifier to renew")?;check_scope(project,snapshot,actor)?;
        ensure!(main.phase==CoordinatorPhase::RecordedActive,"No exact live Coordinator for renewal");
        let authority=actor.checked_ready_guard(coordinator_sessions)?;
        let task=self.state.task(&prior.task_id)?.task.clone();
        ensure!(matches!(task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed|TaskStatus::Pending)&&task.active_run.is_none(),"Old resident attempt must be reaped first");
        let choice=task.assigned_agent.as_ref().context("Missing assigned verifier profile")?;let (id,rev)=choice.binding.as_ref().context("Missing assigned verifier role")?;
        let routes=project.role_routing()?;let binding=routes.find(snapshot,id).context("Assigned verifier role unavailable")?;
        ensure!(binding.role==StudyAgentRole::Verifier&&binding.revision==*rev&&binding.profile_id==choice.profile_id,"Verifier assignment changed; review task selection explicitly");
        let role=AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:binding.id.clone(),binding_revision:binding.revision,role:StudyAgentRole::Verifier,name:binding.name.clone()};
        // Local pending rows must survive waiting for the next reviewed ACP
        // launch; this enqueue has no authority to disclose them.
        association.enqueue_pending()?;
        let mut actions=vec![Action::Coordinator{operation:CoordinatorEvent::ResidentVerifier{expected:main.revision,previous:Some(prior.sequence),actor:actor.clone(),task:task.id.clone(),task_revision:task.revision,target_role:role,association_revision:Some(association.revision().association_revision.clone()),owner_renewal:true}}];
        if task.status!=TaskStatus::Pending{
            let changed=task.prompt_config.as_ref().map(|c|c.resident_rebind(&actor.project_id,actor.project_generation,&actor.conversation_id,&binding.id,binding.revision)).transpose()?!=task.prompt_config;
            let sequence=self.state.revision+1;
            actions.push(Action::Retry{id:task.id.clone(),expected:if changed{sequence}else{task.revision},reason:"Owner-reviewed resident association renewal".into(),resident_binding:Some(sequence)});
        }
        ensure!(authority()&&actor.ready_on(coordinator_sessions),"Coordinator changed before scope renewal");
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(actions,&||guard()&&association.sources_current()&&actor.ready_on(coordinator_sessions)))?;Ok(task.id)
    }

}

#[derive(Clone,Debug)]
pub struct CoordinatorReadSnapshot {
    pub project_id:String,pub project_generation:u64,
    pub schedule_revision:u64,pub schedule_digest:String,
    pub main:Option<CoordinatorProgress>,
}
/// Read-only verified journal view, no auto-recovery or main inference.
/// Consumers must bind these exact head and project receipts to other pages.
pub fn read_main_coordinator(project:&StudyProject,snapshot:&ProjectSnapshot)->Result<CoordinatorReadSnapshot>{
    project.try_with_reviewed_snapshot(snapshot,||{
        let binding=StudyScheduleBinding::open(&project.root().join("schedule"))?;
        let view=binding.read(None)?;
        let (schedule_revision,schedule_digest)=view.stamp();
        let value=view.state.coordinator.main;
        ensure!(value.as_ref().is_none_or(|m|m.project_id==snapshot.id),"Coordinator journal belongs to another project");
        Ok(CoordinatorReadSnapshot{project_id:snapshot.id.clone(),project_generation:snapshot.generation,schedule_revision,schedule_digest,main:value})
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    fn agent(project:&str)->AttemptAgentReceipt{AttemptAgentReceipt{prompt_graph:None, profile_id:"coordinator".into(),profile_revision:1,profile_name:"Synthetic coordinator".into(),
        executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),role:Some(AttemptRoleReceipt{project_id:project.into(),project_generation:1,binding_id:new_id(),binding_revision:1,role:StudyAgentRole::Coordinator,name:"Coordinator".into()})}}
    #[test]
    fn xml_coordinator_receipt_is_distinct_single_use_and_replayed_as_history()->Result<()>{
        // Real SQLite reducer only. An actual claimed permit is produced in
        // the controlled XML ACP transport fixture, not by this reducer test.
        let temp=tempfile::tempdir()?;let project=new_id();let chat=new_id();let a=agent(&project);
        let mut store=StudyStore::create(temp.path(),"Study","")?;
        store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project,project_generation:1,conversation_id:chat,session_epoch:new_id(),agent:a};
        let main=store.coordinator_progress()?.unwrap();
        store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:main.revision,actor:actor.clone()}}])?;
        let receipt=CoordinatorXmlReceipt{logical_id:new_id(),permit_sequence:2,call_sha256:"a".repeat(64)};
        let source=CoordinatorControl{actor,turn:1,request_id:new_id(),native:None,xml:Some(receipt.clone())};
        let main=store.coordinator_progress()?.unwrap();
        store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Title{expected:main.revision,source:source.clone(),value:"XML Coordinator".into()}}])?;
        let mut stale=source.clone();stale.request_id=new_id();
        let main=store.coordinator_progress()?.unwrap();
        assert!(store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Summary{expected:main.revision,source:stale,value:"Replay".into()}}]).is_err());
        let mut mixed=source.clone();mixed.request_id=new_id();mixed.xml.as_mut().unwrap().permit_sequence=3;
        mixed.native=Some(CoordinatorNativeReceipt{logical_id:new_id(),permit_sequence:3,call_sha256:"b".repeat(64)});
        assert!(store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Summary{expected:main.revision,source:mixed,value:"Mixed proof".into()}}]).is_err());
        assert!(store.coordinator_progress()?.unwrap().summary.is_none());
        drop(store);
        let replayed=StudyStore::open(temp.path())?.coordinator_progress()?.unwrap();
        let origin=replayed.title.unwrap().source;
        assert_eq!(origin.xml,Some(receipt));assert!(origin.native.is_none());Ok(())
    }
    #[test]
    fn main_reservation_unique_and_recovered_with_no_dummy_child()->Result<()>{
        let d=tempfile::tempdir()?;let project=new_id();let chat=new_id();let a=agent(&project);
        let mut store=StudyStore::create(d.path(),"Study","")?;
        let reserve=CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None};
        store.append(vec![Action::Coordinator{operation:reserve.clone()}])?;
        assert!(store.append(vec![Action::Coordinator{operation:reserve}]).is_err());
        let m=store.coordinator_progress()?.unwrap();assert_eq!(m.phase,CoordinatorPhase::Reserved);
        assert!(store.snapshot()?.tasks.is_empty());drop(store);
        let mut store=StudyStore::open(d.path())?;let m=store.coordinator_progress()?.unwrap();
        assert_eq!(m.phase,CoordinatorPhase::Interrupted);assert_eq!(m.conversation_id,chat);
        store.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project,conversation:chat,expected:Some(m.revision),agent:a,auxiliary_fingerprint:None}}])?;
        assert!(store.snapshot()?.tasks.is_empty());Ok(())
    }
    #[test]
    fn exact_main_checklist_running_done_and_owner_reopen_keep_history()->Result<()>{
        let d=tempfile::tempdir()?;let project=new_id();let chat=new_id();let a=agent(&project);
        let mut s=StudyStore::create(d.path(),"Study","")?;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project,project_generation:1,conversation_id:chat,session_epoch:new_id(),agent:a};
        let m=s.coordinator_progress()?.unwrap();
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:m.revision,actor:actor.clone()}}])?;
        let source=||CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None};
        let item=new_id();let m=s.coordinator_progress()?.unwrap();
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::TodoAdd{expected:m.revision,source:source(),id:item.clone(),title:"检测".into()}}])?;
        let first_revision=s.coordinator_progress()?.unwrap().checklist[&item].revision;
        for status in [crate::study_scheduler::TodoStatus::Running,crate::study_scheduler::TodoStatus::Done,crate::study_scheduler::TodoStatus::Pending] {
            let m=s.coordinator_progress()?.unwrap();
            let op=CoordinatorEvent::TodoStatus{expected:m.revision,source:None,id:item.clone(),item_revision:m.checklist[&item].revision,status,reason:"Owner review".into()};
            s.append(vec![Action::Coordinator{operation:op}])?;
        }
        let m=s.coordinator_progress()?.unwrap();let i=&m.checklist[&item];
        assert_eq!(i.status,crate::study_scheduler::TodoStatus::Pending);
        assert!(i.started_ms.is_none()&&i.ended_ms.is_none());assert!(i.revision>first_revision);
        assert!(s.append(vec![Action::Coordinator{operation:CoordinatorEvent::TodoStatus{expected:m.revision,source:None,id:item.clone(),item_revision:first_revision,status:crate::study_scheduler::TodoStatus::Done,reason:String::new()}}]).is_err());
        let seqs=s.history(0,32)?.into_iter().filter(|e|e.kind=="coordinator").map(|e|e.seq).collect::<Vec<_>>();
        assert_eq!(seqs.len(),6);drop(s);
        let s=StudyStore::open(d.path())?;assert_eq!(s.coordinator_progress()?.unwrap().checklist[&item].revision,i.revision);
        assert_eq!(s.history(0,32)?.iter().filter(|e|e.kind=="coordinator").count(),7);Ok(())
    }
    #[test]
    fn canonical_journal_main_metadata_todo_and_delegation_are_separate()->Result<()>{
        // Reducer/real SQLite fixture only: no provider process or fake live proof.
        let d=tempfile::tempdir()?;let project=new_id();let chat=new_id();let a=agent(&project);
        let mut s=StudyStore::create(d.path(),"Study","")?;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project,project_generation:1,conversation_id:chat,session_epoch:new_id(),agent:a};
        let m=s.coordinator_progress()?.unwrap();s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:m.revision,actor:actor.clone()}}])?;
        let source=||CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None};
        let m=s.coordinator_progress()?.unwrap();
        assert!(s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Title{expected:m.revision,source:source(),value:"研".repeat(17)}}]).is_err());
        let control=source();
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Title{expected:m.revision,source:control.clone(),value:"研".repeat(16)}}])?;
        let m=s.coordinator_progress()?.unwrap();assert!(s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Summary{expected:m.revision,source:control,value:"重复".into()}}]).is_err());
        assert!(s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Summary{expected:m.revision,source:source(),value:"研".repeat(129)}}]).is_err());
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Summary{expected:m.revision,source:source(),value:"研".repeat(128)}}])?;
        let todo=new_id();let m=s.coordinator_progress()?.unwrap();s.append(vec![Action::Coordinator{operation:CoordinatorEvent::TodoAdd{expected:m.revision,source:source(),id:todo.clone(),title:"检查".into()}}])?;
        let m=s.coordinator_progress()?.unwrap();s.append(vec![Action::Coordinator{operation:CoordinatorEvent::TodoStatus{expected:m.revision,source:None,id:todo.clone(),item_revision:m.checklist[&todo].revision,status:crate::study_scheduler::TodoStatus::Invalidated,reason:"取消".into()}}])?;
        let child=new_id();let m=s.coordinator_progress()?.unwrap();
        let target_binding=new_id();
        let op=CoordinatorEvent::Delegate{intent:DelegationIntent::OneShot,target_role:AttemptRoleReceipt{project_id:actor.project_id.clone(),project_generation:1,binding_id:target_binding.clone(),binding_revision:1,role:StudyAgentRole::Executor,name:"Executor".into()},expected:m.revision,source:source(),id:child.clone(),spec:TaskSpec{prompt_config:None, title:"Validate".into(),prompt:"Check".into(),dependencies:vec![],parent_id:None},agent:TaskAgentChoice{profile_id:"executor".into(),profile_revision:1,binding:Some((target_binding,1))}};
        assert!(s.append_guarded(vec![Action::Coordinator{operation:op.clone()}],&||false).is_err());
        s.append(vec![Action::Coordinator{operation:op}])?;
        assert_eq!(s.snapshot()?.tasks.len(),1);assert!(s.dashboard()?.todos.is_empty());drop(s);
        let s=StudyStore::open(d.path())?;let m=s.coordinator_progress()?.unwrap();
        assert_eq!(m.phase,CoordinatorPhase::Interrupted);assert_eq!(m.title.unwrap().value.chars().count(),16);
        assert_eq!(m.summary.unwrap().value.chars().count(),128);assert_eq!(m.checklist[&todo].status,crate::study_scheduler::TodoStatus::Invalidated);
        assert!(m.checklist[&todo].invalidated_ms.is_some());assert_eq!(m.delegations[&child].origin.actor,actor);Ok(())
    }
    #[test]
    fn reservation_is_atomic_and_excludes_ordinary_claim_even_in_replay()->Result<()>{
        let d=tempfile::tempdir()?;let project=new_id();let chat=new_id();let a=agent(&project);let mut s=StudyStore::create(d.path(),"Reservation","")?;
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:None,agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let actor=CoordinatorActor{project_id:project.clone(),project_generation:1,conversation_id:chat.clone(),session_epoch:new_id(),agent:a.clone()};
        let revision=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:revision,actor:actor.clone()}}])?;
        let role=AttemptRoleReceipt{project_id:project.clone(),project_generation:1,binding_id:new_id(),binding_revision:1,role:StudyAgentRole::Verifier,name:"Verifier".into()};
        let assignment=TaskAgentChoice{profile_id:"verifier".into(),profile_revision:1,binding:Some((role.binding_id.clone(),role.binding_revision))};
        let make=|r:u64,id:String,intent:DelegationIntent,dependencies:Vec<String>|CoordinatorEvent::Delegate{expected:r,source:CoordinatorControl{actor:actor.clone(),turn:1,request_id:new_id(),native:None,xml:None},id,spec:TaskSpec{prompt_config:None,title:"Verifier task".into(),prompt:"Read exact sources".into(),dependencies,parent_id:None},agent:assignment.clone(),target_role:role.clone(),intent};
        let ordinary=new_id();let old=make(s.coordinator_progress()?.unwrap().revision,ordinary.clone(),DelegationIntent::OneShot,vec![]);
        let old_body=serde_json::to_string(&old)?;assert!(!old_body.contains("\"intent\""));assert_eq!(serde_json::to_string(&serde_json::from_str::<CoordinatorEvent>(&old_body)?)?,old_body);
        s.append(vec![Action::Coordinator{operation:old}])?;
        let resident=new_id();let op=make(s.coordinator_progress()?.unwrap().revision,resident.clone(),DelegationIntent::ResidentVerifier,vec![]);
        s.append(vec![Action::Coordinator{operation:op}])?;
        let m=s.coordinator_progress()?.unwrap();let reserve=m.resident_reservation.as_ref().unwrap();let seq=reserve.sequence;let rev=reserve.task_revision;
        assert_eq!(m.resident_task_id(),Some(resident.as_str()));assert!(m.resident_verifier.is_none());assert_eq!(s.snapshot()?.tasks.len(),2);
        assert_eq!(m.delegations[&ordinary].intent,DelegationIntent::OneShot);assert_eq!(m.delegations[&resident].intent,DelegationIntent::ResidentVerifier);
        assert!(s.append(vec![Action::Coordinator{operation:make(m.revision,new_id(),DelegationIntent::ResidentVerifier,vec![])}]).is_err());
        assert!(s.append(vec![Action::Coordinator{operation:make(m.revision,new_id(),DelegationIntent::OneShot,vec![resident.clone()])}]).is_err());
        assert!(s.claim_ready(2,&BTreeMap::from([(resident.clone(),rev)]))?.is_empty());
        assert!(s.cancel(&resident,rev,"ordinary cancel").is_err());
        // Even a syntactically valid/rehashed action is not a valid new-intent
        // replay transition: no hash mismatch is needed to reject it.
        let mut replay=s.state.clone();let bad=Action::Claim{id:resident.clone(),expected:rev,run:new_id(),dependencies:vec![],resident_binding:None};
        assert!(replay.apply(replay.revision+1,&bad,false).is_err());
        // Model exactly a pre-feature legacy binding. Its historic ordinary
        // Claim can replay, but the first new typed claim permanently changes
        // the replay-derived restriction; even correctly shaped later ordinary
        // edits/claims cannot use the old permissive parser path.
        let mut legacy=s.state.clone();let main=legacy.coordinator.main.as_mut().unwrap();main.resident_reservation=None;main.delegations.get_mut(&resident).unwrap().intent=DelegationIntent::OneShot;
        main.resident_verifier=Some(ResidentVerifierBinding{task_id:resident.clone(),coordinator:actor.clone(),target_role:role.clone(),association_revision:Some("a".repeat(64)),sequence:seq,committed_ms:1});
        // Legacy pending configured resident: old renewal bytes still replay
        // as before, but a newly owner-reviewed renewal carries the unchanged
        // task-local rule/override into the exact newer generation. It also
        // makes replay restrictions active *before* any subsequent Claim.
        let mut pending=legacy.clone();let rules=vec!["Use exact retained evidence".into()];let override_text=Some("Verifier role instructions".into());
        let config=crate::prompt_framework::PromptTaskConfig::coordinator(&project,1,&chat,StudyAgentRole::Verifier,&role.binding_id,role.binding_revision,rules.clone(),override_text.clone())?.unwrap();
        pending.tasks.get_mut(&resident).unwrap().task.prompt_config=Some(config.clone());
        let r=pending.revision;pending.apply(r+1,&Action::Coordinator{operation:CoordinatorEvent::Close{expected:r}},false)?;
        let mut next_agent=a.clone();next_agent.role.as_mut().unwrap().project_generation=2;
        let r=pending.revision;pending.apply(r+1,&Action::Coordinator{operation:CoordinatorEvent::Reserve{project:project.clone(),conversation:chat.clone(),expected:Some(r),agent:next_agent.clone(),auxiliary_fingerprint:None}},false)?;
        let next_actor=CoordinatorActor{project_generation:2,session_epoch:new_id(),agent:next_agent,..actor.clone()};let r=pending.revision;
        pending.apply(r+1,&Action::Coordinator{operation:CoordinatorEvent::Activate{expected:r,actor:next_actor.clone()}},false)?;
        let next_role=AttemptRoleReceipt{project_generation:2,..role.clone()};let r=pending.revision;
        let renewal=|owner_renewal|CoordinatorEvent::ResidentVerifier{expected:r,previous:Some(seq),actor:next_actor.clone(),task:resident.clone(),task_revision:rev,target_role:next_role.clone(),association_revision:Some("b".repeat(64)),owner_renewal};
        let old=renewal(false);let old_body=serde_json::to_string(&old)?;assert!(!old_body.contains("owner_renewal"));assert_eq!(serde_json::to_string(&serde_json::from_str::<CoordinatorEvent>(&old_body)?)?,old_body);
        let mut old_replay=pending.clone();old_replay.apply(r+1,&Action::Coordinator{operation:old},false)?;assert_eq!(old_replay.task(&resident)?.task.prompt_config.as_ref(),Some(&config));assert!(!old_replay.resident_task(&resident,false));
        pending.apply(r+1,&Action::Coordinator{operation:renewal(true)},true)?;
        let expected_config=crate::prompt_framework::PromptTaskConfig::coordinator(&project,2,&chat,StudyAgentRole::Verifier,&role.binding_id,role.binding_revision,rules,override_text)?.unwrap();
        assert_eq!(pending.task(&resident)?.task.prompt_config.as_ref(),Some(&expected_config));assert_eq!(pending.task(&resident)?.task.revision,r+1);assert!(pending.resident_task(&resident,false));
        assert!(expected_config.resident_rebind(&project,1,&chat,&role.binding_id,role.binding_revision).is_err());
        let same_generation=CoordinatorEvent::ResidentVerifier{expected:r+1,previous:Some(r+1),actor:next_actor.clone(),task:resident.clone(),task_revision:r+1,target_role:next_role.clone(),association_revision:Some("c".repeat(64)),owner_renewal:true};
        let mut replay_same=pending.clone();pending.apply(r+2,&Action::Coordinator{operation:same_generation.clone()},true)?;
        replay_same.apply(r+2,&Action::Coordinator{operation:same_generation.clone()},false)?;
        assert_eq!(pending.task(&resident)?.task.revision,r+2);assert_eq!(replay_same.task(&resident)?.task.revision,r+2);
        assert_eq!(pending.task(&resident)?.task.prompt_config.as_ref(),Some(&expected_config));
        assert!(pending.apply(r+3,&Action::Coordinator{operation:same_generation},false).is_err());
        let untyped=CoordinatorEvent::ResidentVerifier{expected:r+2,previous:Some(r+2),actor:next_actor,task:resident.clone(),task_revision:r+2,target_role:next_role,association_revision:Some("d".repeat(64)),owner_renewal:false};
        assert!(pending.apply(r+3,&Action::Coordinator{operation:untyped},false).is_err());
        let mut historic=legacy.clone();assert!(historic.apply(historic.revision+1,&bad,false).is_ok());
        assert!(!historic.resident_task(&resident,false));
        let run=new_id();let upgraded=Action::Claim{id:resident.clone(),expected:rev,run:run.clone(),dependencies:vec![],resident_binding:Some(seq)};
        legacy.apply(legacy.revision+1,&upgraded,false)?;assert!(legacy.resident_task(&resident,false));
        let recover=Action::Recover{id:resident.clone(),run};legacy.apply(legacy.revision+1,&recover,false)?;
        let stale=Action::Invalidate{id:resident.clone(),expected:legacy.task(&resident)?.task.revision,reason:"Forged ordinary invalidation".into()};
        assert!(legacy.apply(legacy.revision+1,&stale,false).is_err());
        // A new coordinator epoch leaves the old task reserved; only an
        // explicit owner-side rebind updates its authority and revision.
        s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Close{expected:m.revision}}])?;
        let r=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Reserve{project,conversation:chat,expected:Some(r),agent:a.clone(),auxiliary_fingerprint:None}}])?;
        let actor2=CoordinatorActor{session_epoch:new_id(),..actor.clone()};let r=s.coordinator_progress()?.unwrap().revision;s.append(vec![Action::Coordinator{operation:CoordinatorEvent::Activate{expected:r,actor:actor2.clone()}}])?;
        let r=s.coordinator_progress()?.unwrap().revision;let rebind=CoordinatorEvent::RebindResidentReservation{expected:r,previous:seq,actor:actor2.clone(),task:resident.clone(),task_revision:rev,target_role:role};
        s.append(vec![Action::Coordinator{operation:rebind.clone()}])?;assert!(s.append(vec![Action::Coordinator{operation:rebind}]).is_err());
        let latest=s.coordinator_progress()?.unwrap();let reservation=latest.resident_reservation.unwrap();assert_eq!(reservation.task_id,resident);assert_eq!(reservation.origin_sequence,seq);assert!(reservation.task_revision>rev);assert_eq!(reservation.coordinator,actor2);assert!(latest.resident_verifier.is_none());
        drop(s);let s=StudyStore::open(d.path())?;assert_eq!(s.resident_task_id()?.as_deref(),Some(resident.as_str()));assert_eq!(s.snapshot()?.tasks.len(),2);Ok(())
    }

}
