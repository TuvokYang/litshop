//! Main research identity and owner-side coordinator journal. This state is
//! hosted by the *same* exclusive StudyStore as child tasks, not a second
//! scheduler. A reservation is not a running provider; only a Ready,
//! project-bound SessionManager actor can activate it. No tool grant, process
//! launch, permission or claim is implied by any of these persistent rows.
use super::*;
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
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub result_proposals:BTreeMap<String,ResultProposal>,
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
    Delegate{expected:u64,source:CoordinatorControl,id:String,spec:TaskSpec,agent:TaskAgentChoice,target_role:AttemptRoleReceipt},
    ProposeResult{expected:u64,source:CoordinatorControl,id:String,request:ResultProposalRequest},
    ResidentVerifier{expected:u64,previous:Option<u64>,actor:CoordinatorActor,task:String,task_revision:u64,target_role:AttemptRoleReceipt,association_revision:Option<String>},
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
                        delegations:BTreeMap::new(),updated_ms:0,resident_verifier:None,result_proposals:BTreeMap::new()});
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
                ensure!(request.expected_main_revision==*expected&&source.native.is_some()&&valid_id(id)&&main.result_proposals.len()<MAX_PROPOSALS&&!main.result_proposals.contains_key(id),"invalid/replayed result proposal");
                main.result_proposals.insert(id.clone(),ResultProposal{id:id.clone(),request:request.clone(),origin:source.clone(),sequence:seq,created_ms:0});
            },
            ResidentVerifier{expected,previous,actor,task,task_revision,target_role,association_revision}=>{
                let main=self.coordinator.exact(*expected)?;
                ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(actor)&&target_role.project_id==actor.project_id&&target_role.project_generation==actor.project_generation&&target_role.role==StudyAgentRole::Verifier,"Resident verifier Coordinator/role mismatch");
                let original=main.delegations.get(task).context("Missing original resident delegation")?;
                ensure!(original.target_role.role==StudyAgentRole::Verifier,"Original task was not a Verifier");
                let t=self.current(task,*task_revision)?;
                ensure!(t.task.parent_id.is_none()&&t.task.dependencies.is_empty()&&t.task.assigned_agent.as_ref().is_some_and(|a|a.binding.as_ref()==Some(&(target_role.binding_id.clone(),target_role.binding_revision))),"Resident verifier task assignment changed");
                if let Some(old)=&main.resident_verifier{
                    ensure!(*previous==Some(old.sequence)&&old.task_id==*task&&matches!(t.task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed|TaskStatus::Pending)
                        &&association_revision.as_ref().is_some_and(|v|v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))
                        &&(old.coordinator!=*actor||old.association_revision!=*association_revision||matches!(t.task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed)),"Stale resident scope renewal or different task");
                }else{
                    ensure!(previous.is_none()&&association_revision.as_ref().is_none_or(|r|r.len()==64&&r.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)))&&t.task.status==TaskStatus::Pending&&original.origin.actor==*actor&&original.target_role==*target_role,"First resident assignment must be this Coordinator's original exact delegation");
                }
                self.coordinator.main.as_mut().unwrap().resident_verifier=Some(ResidentVerifierBinding{task_id:task.clone(),coordinator:actor.clone(),target_role:target_role.clone(),association_revision:association_revision.clone(),sequence:seq,committed_ms:0});
            },
            Delegate{expected,source,id,spec,agent,target_role}=>{
                self.coordinator.control(*expected,source)?;
                let m=self.coordinator.main.as_ref().unwrap();
                ensure!(id!=&m.conversation_id&&spec.parent_id.is_none()&&agent.binding.is_some(),"Coordinator delegation needs exact child role, not dummy parent");
                agent.validate()?;
                ensure!(target_role.project_id==source.actor.project_id&&target_role.project_generation==source.actor.project_generation
                    &&agent.binding.as_ref()==Some(&(target_role.binding_id.clone(),target_role.binding_revision))
                    &&target_role.role.is_delegatable()
                    &&nonblank(&target_role.name,128),"Invalid child role provenance");
                // Same canonical pending-task insertion and dependency checks.
                let mut authored=spec.clone();let config=authored.prompt_config.take();
                if let Some(config)=&config{config.validate_origin(&source.actor.project_id,source.actor.project_generation,&m.conversation_id,&target_role.binding_id,target_role.binding_revision,Some(target_role.role))?;}
                self.apply(seq,&Action::Add{id:id.clone(),spec:authored},current)?;
                let task=&mut self.tasks.get_mut(id).expect("inserted child").task;task.assigned_agent=Some(agent.clone());task.prompt_config=config;
                self.coordinator.main.as_mut().unwrap().delegations.insert(id.clone(),CoordinatorDelegation{task_id:id.clone(),sequence:seq,origin:source.clone(),target_role:target_role.clone(),created_ms:0});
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
            Delegate{id,..}=>{m.delegations.get_mut(id).unwrap().created_ms=time;let t=&mut self.tasks.get_mut(id).unwrap().timeline;t.created_ms=time;t.updated_ms=time;},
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
fn check_scope(project:&StudyProject,snapshot:&ProjectSnapshot,actor:&CoordinatorActor)->Result<()>{
    ensure!(actor.project_id==snapshot.id&&actor.project_generation==snapshot.generation&&actor.agent.role.as_ref().is_some_and(|r|
        r.project_id==snapshot.id&&r.project_generation==snapshot.generation&&project.role_routing().is_ok_and(|routes|routes.find(snapshot,&r.binding_id).is_some_and(|b|b.role==StudyAgentRole::Coordinator&&b.revision==r.binding_revision&&b.profile_id==actor.agent.profile_id))),
        "Coordinator project or role changed");
    project.revalidate()
}
impl StudyStore {
    pub fn coordinator_progress(&self)->Result<Option<CoordinatorProgress>>{self.healthy()?;Ok(self.state.coordinator.main.clone())}
    pub fn prepare_main_coordinator(&self,project:&StudyProject,snapshot:&ProjectSnapshot,binding:&StudyAgentBinding,
        review:AgentLaunchReview,prompt_sha256:String)->Result<MainCoordinatorReview>{
        self.healthy()?;ensure!(self.root==project.root().join("schedule")&&project.is_agent_binding_current(&snapshot.id,snapshot.generation,binding)
            &&review.cwd().is_none()&&binding.role==StudyAgentRole::Coordinator&&binding.role.allows_profile(review.profile())&&binding.profile_id==review.profile().id,
            "Invalid exact project Coordinator profile");
        let old=self.state.coordinator.main.as_ref();ensure!(old.is_none_or(|m|!m.phase.is_open()),"Main Coordinator already reserved or open");
        let conversation_id=old.map(|m|m.conversation_id.clone()).unwrap_or_else(new_id);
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
            ensure!(main.phase==CoordinatorPhase::RecordedActive&&main.actor.as_ref()==Some(&source.actor)&&main.revision==request.expected_main_revision&&main.result_proposals.len()<MAX_PROPOSALS&&source.native.is_some(),"proposal actor or revision unavailable");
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
        check_scope(project,snapshot,&source.actor)?;
        ensure!(binding.role.is_delegatable()
            &&!binding.retired&&project.role_routing()?.find(snapshot,&binding.id)==Some(binding)&&binding.profile_id==profile.id&&profile.enabled&&binding.role.allows_profile(profile),"Invalid child role/profile");
        profile.validate()?;
        let id=new_id();let agent=TaskAgentChoice{profile_id:profile.id.clone(),profile_revision:profile.revision,binding:Some((binding.id.clone(),binding.revision))};
        let target_role=AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:binding.id.clone(),binding_revision:binding.revision,role:binding.role,name:binding.name.clone()};
        self.write_main(project,snapshot,CoordinatorEvent::Delegate{expected,source,id:id.clone(),spec,agent,target_role},guard)?;Ok(id)
    }
    /// First persistent assignment recorded only after explicit task launch
    /// approval. Does not authorize a provider or create a task.
    pub(crate) fn record_resident_verifier(&mut self,project:&StudyProject,snapshot:&ProjectSnapshot,task:&StudyTask,role:&AttemptRoleReceipt,association:Option<&crate::resident_associations::ResidentAssociationLease>,guard:&dyn Fn()->bool)->Result<()> {
        ensure!(guard()&&association.is_none_or(|a|a.belongs_to(project,snapshot)&&a.current()),"Exact reviewed resident association changed");
        // write_main holds the exact project snapshot lock; check sources
        // and revocation without recursively acquiring that same lock.
        let scoped=||guard()&&association.is_none_or(|a|a.sources_current());
        let revision=association.map(|a|a.revision().association_revision.clone());
        let main=self.coordinator_progress()?.context("Coordinator unavailable")?;let actor=main.actor.as_ref().context("Coordinator inactive")?;
        if let Some(old)=&main.resident_verifier{ensure!(old.task_id==task.id&&old.coordinator==*actor&&old.target_role==*role&&revision.as_ref().is_none_or(|r|old.association_revision.as_ref()==Some(r)),"Resident verifier requires explicit same-task renewal");return Ok(())}
        check_scope(project,snapshot,actor)?;
        self.write_main(project,snapshot,CoordinatorEvent::ResidentVerifier{expected:main.revision,previous:None,actor:actor.clone(),task:task.id.clone(),task_revision:task.revision,target_role:role.clone(),association_revision:revision},&scoped)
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
        ensure!(main.phase==CoordinatorPhase::RecordedActive&&coordinator_sessions.project_main_status(&actor.conversation_id,&snapshot.id,snapshot.generation).is_some_and(|s|s.phase==SessionPhase::Ready&&s.session_epoch==actor.session_epoch&&s.remote_id.is_some()&&s.binding.profile_id==actor.agent.profile_id&&s.binding.profile_revision==actor.agent.profile_revision&&s.binding.executable_sha256==actor.agent.executable_sha256),"No exact live Coordinator for renewal");
        let task=self.state.task(&prior.task_id)?.task.clone();
        ensure!(matches!(task.status,TaskStatus::Interrupted|TaskStatus::Cancelled|TaskStatus::Failed|TaskStatus::Pending)&&task.active_run.is_none(),"Old resident attempt must be reaped first");
        let choice=task.assigned_agent.as_ref().context("Missing assigned verifier profile")?;let (id,rev)=choice.binding.as_ref().context("Missing assigned verifier role")?;
        let routes=project.role_routing()?;let binding=routes.find(snapshot,id).context("Assigned verifier role unavailable")?;
        ensure!(binding.role==StudyAgentRole::Verifier&&binding.revision==*rev&&binding.profile_id==choice.profile_id,"Verifier assignment changed; review task selection explicitly");
        let role=AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,binding_id:binding.id.clone(),binding_revision:binding.revision,role:StudyAgentRole::Verifier,name:binding.name.clone()};
        // Local pending rows must survive waiting for the next reviewed ACP
        // launch; this enqueue has no authority to disclose them.
        association.enqueue_pending()?;
        let mut actions=vec![Action::Coordinator{operation:CoordinatorEvent::ResidentVerifier{expected:main.revision,previous:Some(prior.sequence),actor:actor.clone(),task:task.id.clone(),task_revision:task.revision,target_role:role,association_revision:Some(association.revision().association_revision.clone())}}];
        if task.status!=TaskStatus::Pending{actions.push(Action::Retry{id:task.id.clone(),expected:task.revision,reason:"Owner-reviewed resident association renewal".into()});}
        project.try_with_reviewed_snapshot(snapshot,||self.append_guarded(actions,&||guard()&&association.sources_current()))?;Ok(task.id)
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
        let op=CoordinatorEvent::Delegate{target_role:AttemptRoleReceipt{project_id:actor.project_id.clone(),project_generation:1,binding_id:target_binding.clone(),binding_revision:1,role:StudyAgentRole::Executor,name:"Executor".into()},expected:m.revision,source:source(),id:child.clone(),spec:TaskSpec{prompt_config:None, title:"Validate".into(),prompt:"Check".into(),dependencies:vec![],parent_id:None},agent:TaskAgentChoice{profile_id:"executor".into(),profile_revision:1,binding:Some((target_binding,1))}};
        assert!(s.append_guarded(vec![Action::Coordinator{operation:op.clone()}],&||false).is_err());
        s.append(vec![Action::Coordinator{operation:op}])?;
        assert_eq!(s.snapshot()?.tasks.len(),1);assert!(s.dashboard()?.todos.is_empty());drop(s);
        let s=StudyStore::open(d.path())?;let m=s.coordinator_progress()?.unwrap();
        assert_eq!(m.phase,CoordinatorPhase::Interrupted);assert_eq!(m.title.unwrap().value.chars().count(),16);
        assert_eq!(m.summary.unwrap().value.chars().count(),128);assert_eq!(m.checklist[&todo].status,crate::study_scheduler::TodoStatus::Invalidated);
        assert!(m.checklist[&todo].invalidated_ms.is_some());assert_eq!(m.delegations[&child].origin.actor,actor);Ok(())
    }
}
