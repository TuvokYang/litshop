//! Owner-reviewed run scope for this live Coordinator only. This is a
//! reusable *admission policy*, not a reusable Task attempt or tool grant.
//! Every actual child is still independently frozen/revalidated/claimed by
//! StudyRunner. No unreviewed role/profile fallback or automatic replay.
use anyhow::{ensure,Context,Result};
use crate::{study_project::{StudyAgentBinding,StudyProject,StudySnapshot},
    study_scheduler::{CoordinatorActor,CoordinatorPhase,CoordinatorProgress,StudySnapshot as Schedule,StudyStore,TaskStatus}};
use litshop_plugins::{agent_profiles::{AgentLaunchReview,AgentRegistry}};
use std::{collections::{BTreeMap,BTreeSet},path::{Path,PathBuf},sync::Arc,time::{Duration,Instant}};
use uuid::Uuid;
pub use crate::delegated_read_scope::{DelegatedRoleReadSelection,ReviewedDelegatedReads,DelegatedReadToolChoices,delegated_read_tool_choices};

#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DelegatedRoleSelection{
    pub binding_id:String,
    /// Only provider authentication reference names and its separately
    /// configured isolated persistent auth home; no task/session secret.
    pub allow_profile_auth:bool,
}
pub struct ReviewedDelegatedRole{
    binding:StudyAgentBinding,launch:AgentLaunchReview,allow_profile_auth:bool,reads:Option<ReviewedDelegatedReads>,
}
impl ReviewedDelegatedRole{
    pub fn binding(&self)->&StudyAgentBinding{&self.binding}
    pub fn launch(&self)->&AgentLaunchReview{&self.launch}
    pub fn allows_profile_auth(&self)->bool{self.allow_profile_auth}
    pub fn read_scope(&self)->Option<&ReviewedDelegatedReads>{self.reads.as_ref()}
}
/// Exact native owner-review object; move only. Role rows expose launch
/// receipts to trusted native UI, never to model/browser.
pub struct DelegatedRunScopeReview{
    pub(crate) owner:Uuid,pub(crate) nonce:Uuid,
    scope:DelegatedScope,expires:Instant,
    roles:Vec<ReviewedDelegatedRole>,
}
impl DelegatedRunScopeReview{
    pub fn roles(&self)->&[ReviewedDelegatedRole]{&self.roles}
    pub fn project_id(&self)->&str{&self.scope.snapshot.id}
    pub fn project_generation(&self)->u64{self.scope.snapshot.generation}
    pub fn coordinator_epoch(&self)->&str{&self.scope.actor.session_epoch}
    pub fn max_parallel(&self)->usize{self.scope.max_parallel}
    /// Empty optional read scopes preserve the existing lifecycle-only
    /// owner review. Workspace/execute/write/network never follow it.
    pub fn lifecycle_only(&self)->bool{self.roles.iter().all(|r|r.reads.is_none())}
}
struct DelegatedScope{
    project:StudyProject,snapshot:StudySnapshot,routing_revision:u64,
    registry:PathBuf,actor:CoordinatorActor,max_parallel:usize,
}
/// Existing owner question interface; no automated yes/no on the user's
/// behalf. An absent native question UI is a refusal, not an approval.
pub type DelegatedQuestionHandler=Arc<dyn Fn(crate::lifecycle_tools::QuestionReview,&dyn Fn()->bool)->Result<Option<litshop_plugins::lifecycle_wire::OwnerAnswer>>+Send+Sync>;
#[derive(Clone)]
pub(crate) struct DelegatedAdmissionFence{
    pub policy:Uuid,pub task_id:String,pub task_revision:u64,pub binding_id:String,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct DelegatedRunScopeStatus{
    /// Opaque native policy identity; never model/browser/UI-visible text.
    pub policy_id:Uuid,
    pub coordinator_epoch:String,pub max_parallel:usize,pub effective_parallel:usize,pub role_count:usize,pub read_role_count:usize,
}
/// A refused launch retains its admission record until this exact live
/// owner-approved policy is revoked. New reviewed graph metadata cannot
/// make that source Task an unattempted delegation again.
fn already_attempted(attempted:&BTreeSet<(String,u64)>,task:&str)->bool{
    attempted.iter().any(|(id,_)|id==task)
}
pub(crate) struct DelegatedRunPolicy{
    id:Uuid,scope:DelegatedScope,roles:BTreeMap<String,ReviewedDelegatedRole>,
    attempted:BTreeSet<(String,u64)>,questions:DelegatedQuestionHandler,
}
pub(crate) struct DelegatedCandidate{
    pub project:StudyProject,pub registry:PathBuf,pub binding:StudyAgentBinding,
    pub launch:AgentLaunchReview,pub allow_profile_auth:bool,
    pub task_id:String,pub task_revision:u64,pub questions:DelegatedQuestionHandler,
    pub reads:Option<ReviewedDelegatedReads>,
    pub fence:DelegatedAdmissionFence,
}
impl DelegatedRunScopeReview{
    pub(crate) fn prepare(owner:Uuid,nonce:Uuid,project:&StudyProject,actor:CoordinatorActor,registry:&Path,
        selected:Vec<DelegatedRoleSelection>,read_selected:Vec<DelegatedRoleReadSelection>,max_parallel:usize,runner_limit:usize)->Result<Self>{
        ensure!(!selected.is_empty()&&selected.len()<=64&&max_parallel>0&&max_parallel<=runner_limit,
            "Invalid reviewed group concurrency or role selection");
        let snapshot=project.try_snapshot()?;
        ensure!(actor.project_id==snapshot.id&&actor.project_generation==snapshot.generation,"Coordinator project changed");
        let routes=project.role_routing()?;
        let profiles=AgentRegistry::load(registry)?;
        let mut reads=BTreeMap::new();
        ensure!(read_selected.len()<=selected.len(),"Read roles exceed selected group roles");
        for r in read_selected{ensure!(reads.insert(r.binding_id.clone(),r).is_none(),"Duplicate role read selection");}
        let mut seen=BTreeSet::new();let mut roles=vec![];
        for selection in selected{
            ensure!(seen.insert(selection.binding_id.clone()),"Duplicate reviewed role");
            let binding=routes.find(&snapshot,&selection.binding_id).filter(|b|!b.retired&&b.role.is_delegatable())
                .context("Delegated research role unavailable")?.clone();
            let profile=profiles.profiles.iter().find(|p|p.id==binding.profile_id&&p.enabled&&binding.role.allows_profile(p)).context("Exact saved delegated profile unavailable")?;
            let launch=profile.review()?;
            // A group owner approves the exact frozen transport alongside
            // the child profile. No per-child lookup may choose a later mode.
            launch.effective_tool_transport()?;
            crate::study_runner::approve_launch_scope(&launch,selection.allow_profile_auth)?;
            let reviewed=reads.remove(&binding.id).map(|r|ReviewedDelegatedReads::prepare(project,&snapshot,&binding,&launch,r)).transpose()?;
            roles.push(ReviewedDelegatedRole{binding,launch,allow_profile_auth:selection.allow_profile_auth,reads:reviewed});
        }
        ensure!(reads.is_empty(),"Read permission requested for a role outside this reviewed group");
        ensure!(project.try_snapshot()?==snapshot&&project.role_routing()?.revision==routes.revision,"Research routing changed during review");
        Ok(Self{owner,nonce,scope:DelegatedScope{project:project.clone(),snapshot,routing_revision:routes.revision,
            registry:registry.into(),actor,max_parallel},expires:Instant::now()+Duration::from_secs(120),roles})
    }
    pub(crate) fn approve(self,current:&CoordinatorActor,owner:Uuid,nonce:Uuid,approved:bool,
        questions:Option<DelegatedQuestionHandler>)->Result<DelegatedRunPolicy>{
        ensure!(approved&&owner==self.owner&&nonce==self.nonce&&Instant::now()<self.expires
            &&current==&self.scope.actor,"Exact native group delegated run review required");
        let policy=DelegatedRunPolicy{id:self.nonce,scope:self.scope,roles:self.roles.into_iter().map(|p|(p.binding.id.clone(),p)).collect(),
            attempted:BTreeSet::new(),questions:questions.unwrap_or_else(||Arc::new(|_,_|Ok(None)))};
        policy.current(current)?;
        for role in policy.roles.values(){if let Some(reads)=&role.reads{reads.verify_current(&policy.scope.project,&policy.scope.snapshot)?;}}
        Ok(policy)
    }
}
impl DelegatedRunPolicy{
    fn current(&self,actor:&CoordinatorActor)->Result<()>{
        ensure!(actor==&self.scope.actor&&self.scope.project.try_snapshot()?==self.scope.snapshot,"Approved group project/Coordinator changed");
        let routes=self.scope.project.role_routing()?;
        ensure!(routes.revision==self.scope.routing_revision,"Approved role routing changed");
        let registry=AgentRegistry::load(&self.scope.registry)?;
        for r in self.roles.values(){
            ensure!(routes.find(&self.scope.snapshot,&r.binding.id)==Some(&r.binding)
                &&registry.profiles.iter().any(|p|p==r.launch.profile()&&p.enabled&&r.binding.role.allows_profile(p)),
                "Approved delegated profile or role changed");
        }
        Ok(())
    }
    pub(crate) fn status(&self,actor:&CoordinatorActor,runner_limit:usize)->Result<DelegatedRunScopeStatus>{
        self.current(actor)?;
        Ok(DelegatedRunScopeStatus{policy_id:self.id,coordinator_epoch:self.scope.actor.session_epoch.clone(),max_parallel:self.scope.max_parallel,
            effective_parallel:self.scope.max_parallel.min(runner_limit),role_count:self.roles.len(),read_role_count:self.roles.values().filter(|r|r.reads.is_some()).count()})
    }
    /// Called immediately before and inside the existing scheduler Claim
    /// transaction. No scheduler read through another connection; the same
    /// sole writer fences Task/dependency revisions. Recheck current owner
    /// role/profile and actual Coordinator authority here.
    pub(crate) fn admission_current(&self,actor:&CoordinatorActor,fence:&DelegatedAdmissionFence)->bool{
        fence.policy==self.id&&self.attempted.contains(&(fence.task_id.clone(),fence.task_revision))&&self.current(actor).is_ok()
            &&self.roles.get(&fence.binding_id).is_some_and(|role|role.reads.as_ref().is_none_or(|reads|
                reads.verify_current(&self.scope.project,&self.scope.snapshot).is_ok()))
    }
    pub(crate) fn next(&mut self,actor:&CoordinatorActor,progress:&CoordinatorProgress,schedule:&Schedule,store:&StudyStore,
        active:usize,runner_limit:usize)->Result<Option<DelegatedCandidate>>{
        if active>=self.scope.max_parallel.min(runner_limit){return Ok(None)}
        ensure!(progress.phase==CoordinatorPhase::RecordedActive&&progress.actor.as_ref()==Some(actor),"Coordinator journal actor changed");
        // Only unaltered, genuinely delegated, dependency-ready pending
        // tasks from this exact live main actor are eligible. Manual tasks,
        // different prior actor epochs, owner-edited task prompts/assignments
        // and reclaimed attempts require their own normal launch review.
        // Exact reviewed graph pins preserve delegation provenance only;
        // the latest pin and current revision are still checked on launch.
        // Both Pending reservations and bound legacy resident tasks keep a
        // separate exact owner launch; group grants never acquire them.
        let mut candidates=progress.delegations.values().filter(|d|&d.origin.actor==actor&&progress.resident_task_id()!=Some(d.task_id.as_str())).collect::<Vec<_>>();
        candidates.sort_by_key(|d|d.sequence);
        let Some((task,role))=candidates.into_iter().find_map(|d|{
            let task=schedule.tasks.iter().find(|t|t.id==d.task_id&&store.delegation_revision_matches(&t.id,t.revision,d.sequence)&&t.status==TaskStatus::Pending
                // A graph-only repin cannot turn a refused/uncertain
                // previous launch into an automatic new attempt under the
                // same once-reviewed group policy. The exact revision is
                // still kept in the admission fence for the one attempt.
                &&t.blocked_by.is_empty()&&!already_attempted(&self.attempted,&t.id))?;
            let assigned=task.assigned_agent.as_ref()?;
            let (binding,revision)=assigned.binding.as_ref()?;
            let role=self.roles.get(binding)?;
            let target=&d.target_role;
            if role.binding.revision!=*revision||role.launch.profile().id!=assigned.profile_id
                ||role.launch.profile().revision!=assigned.profile_revision||target.binding_id!=role.binding.id
                ||target.binding_revision!=role.binding.revision||target.role!=role.binding.role
                ||target.project_id!=self.scope.snapshot.id||target.project_generation!=self.scope.snapshot.generation{return None}
            Some((task,role))
        })else{return Ok(None)};
        self.current(actor)?;
        if let Some(reads)=&role.reads{reads.verify_current(&self.scope.project,&self.scope.snapshot)?;}
        let now=role.launch.profile().review()?;
        ensure!(now.profile()==role.launch.profile()&&now.program()==role.launch.program()&&now.sha256()==role.launch.sha256()
            &&now.cwd()==role.launch.cwd()&&now.cwd_fingerprint()==role.launch.cwd_fingerprint()
            &&now.auxiliary_hashes()==role.launch.auxiliary_hashes()&&now.network_route()==role.launch.network_route(),
            "Approved delegated executable, route or launch inputs changed");
        // Never implicitly retry a refused or uncertain launch. A new owner
        // review/reopen can deliberately start a pending task in normal UI.
        ensure!(self.attempted.len()<4096,"Group dispatch attempt ledger full");
        self.attempted.insert((task.id.clone(),task.revision));
        Ok(Some(DelegatedCandidate{project:self.scope.project.clone(),registry:self.scope.registry.clone(),binding:role.binding.clone(),
            launch:role.launch.clone(),allow_profile_auth:role.allow_profile_auth,task_id:task.id.clone(),task_revision:task.revision,
            questions:self.questions.clone(),reads:role.reads.clone(),fence:DelegatedAdmissionFence{policy:self.id,task_id:task.id.clone(),task_revision:task.revision,binding_id:role.binding.id.clone()}}))
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn refused_delegated_launch_cannot_retry_after_graph_repin(){
        let id=Uuid::new_v4().to_string();let other=Uuid::new_v4().to_string();
        let mut attempted=BTreeSet::new();
        let original_revision=5;
        assert!(!already_attempted(&attempted,&id));
        // next() records this exact candidate before handing it to the
        // fallible dispatch/review/claim path. A definite precommit denial
        // does not remove the attempted record or create a new Task.
        assert!(attempted.insert((id.clone(),original_revision)));
        // A subsequently reviewed graph-only pin advances the task revision
        // while retaining its original delegation sequence. Do not permit
        // a second candidate under the same policy or validate its stale
        // exact launch fence; distinct approved tasks remain eligible.
        let repinned_revision=9;
        assert!(already_attempted(&attempted,&id));
        assert!(!attempted.contains(&(id.clone(),repinned_revision)));
        assert!(!already_attempted(&attempted,&other));
        // Creating a later owner-approved policy is the only fresh ledger.
        assert!(!already_attempted(&BTreeSet::new(),&id));
    }
}
