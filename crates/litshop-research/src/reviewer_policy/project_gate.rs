//! Host-only. Never serialize task scopes, ancestry, reviewer identities or
//! review evidence into requester prompts, provider tool schemas or tool errors.
use super::*;
use crate::study_project::StudyProject;
use std::collections::BTreeSet;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

/// An operation class under ONE exact host-reviewed scope. Not a path, glob,
/// display name, tool definition, executable permit or reusable model token.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ScopeKey {
    tool: String,
    scope: String,
}
impl ScopeKey {
    pub fn new(tool: &str, scope: &str) -> Option<Self> {
        (token(tool) && sha(scope)).then(|| Self { tool: tool.into(), scope: scope.into() })
    }
}

/// Owner creates only after the normal project/role/tool grant ceremony.
/// Children cannot create, serialize, refresh, or widen one through any tool.
pub struct TaskScope {
    task: String,
    project: String,
    generation: u64,
    attempt: String,
    session: String,
    requester: AttemptAgentReceipt,
    ceiling: BTreeSet<ScopeKey>,
    already_allowed: BTreeSet<ScopeKey>,
    lineage: Vec<Arc<AtomicBool>>,
}
impl TaskScope {
    pub fn bootstrap(task: &str, subject: &ReviewSubject, ceiling: BTreeSet<ScopeKey>, allowed: BTreeSet<ScopeKey>) -> Option<Self> {
        if !token(task) || !valid(subject) || subject.requester.role.as_ref().is_none_or(|r|r.project_id!=subject.project_id||r.project_generation!=subject.project_generation) || ceiling.len() > 256 || !allowed.is_subset(&ceiling) { return None; }
        Some(Self {
            task:task.into(), project: subject.project_id.clone(), generation: subject.project_generation,
            attempt: subject.attempt_id.clone(), session: subject.session_id.clone(),
            requester: subject.requester.clone(), ceiling, already_allowed: allowed,
            lineage: vec![Arc::new(AtomicBool::new(true))],
        })
    }
    /// Only an actual host spawn may call this. Inherited standing routes are
    /// distinct from one-shot AP-2 decisions, which never enter this set.
    pub fn spawn_child(&self, task:&crate::study_scheduler::StudyTask, subject:&ReviewSubject, child_ceiling:&BTreeSet<ScopeKey>)->Option<Self>{
        if task.parent_id.as_deref()!=Some(self.task.as_str()) || task.active_run.as_deref()!=Some(subject.attempt_id.as_str())
            || !task.assigned_agent.as_ref().is_some_and(|a|a.matches(&subject.requester)) {return None}
        self.child(&task.id,subject,child_ceiling)
    }
    fn child(&self, id:&str, subject: &ReviewSubject, child_ceiling: &BTreeSet<ScopeKey>) -> Option<Self> {
        if !self.live() || id==self.task || self.project!=subject.project_id || self.generation!=subject.project_generation
            || self.attempt==subject.attempt_id || self.session==subject.session_id || self.lineage.len()>=32 {return None}
        let ceiling=self.ceiling.intersection(child_ceiling).cloned().collect();
        let allowed=self.already_allowed.intersection(&ceiling).cloned().collect();
        let mut child=Self::bootstrap(id,subject,ceiling,allowed)?;
        child.lineage.splice(0..0,self.lineage.iter().cloned());
        Some(child)
    }
    pub fn revoke(&self) { if let Some(me)=self.lineage.last(){me.store(false,Ordering::Release)} }
    fn live(&self)->bool { self.lineage.iter().all(|l|l.load(Ordering::Acquire)) }
    fn eligible(&self,key:&ScopeKey,s:&ReviewSubject)->bool{
        self.live() && valid(s) && self.project==s.project_id && self.generation==s.project_generation
            && self.attempt==s.attempt_id && self.session==s.session_id && self.requester==s.requester
            && self.ceiling.contains(key) && key.scope==s.scope_fingerprint
            // Narrow rollout: only recoverable local note/workspace edits.
            // External effects, irreversible mutations, delete and program
            // execution require distinct host evidence not supplied here.
            && matches!((key.tool.as_str(),s.facts.kind,s.facts.resource),
                ("write_workspace_file",ReviewKind::Edit,ResourceKind::Workspace)
                |("add_note"|"add_evidence_note"|"update_note_text",ReviewKind::Edit,ResourceKind::Note))
            && s.facts.recoverable && !s.facts.changes_external_state && s.facts.affected_count==1
    }
}

impl Drop for TaskScope {
    fn drop(&mut self) { self.revoke(); }
}

/// Derive both hashes from the concrete, already prepared file operation, not
/// model-provided hashes. No path, source bytes, absolute root or profile
/// leaves the requester. The file provider still owns final guarded commit.
impl TaskScope {
    pub fn prepared_workspace_write(
        &self, key: &ScopeKey, call_id: &str,
        review: &crate::study_workspace_tools::WorkspaceMutationReview,
    ) -> Option<ReviewSubject> {
        use crate::study_workspace::MutationKind;
        let r=review.receipt();
        if !self.live() || !token(call_id) || review.tool_name()!="write_workspace_file"
            || key.tool!=review.tool_name() || !self.ceiling.contains(key)
            || review.project_id()!=self.project || r.project_id.to_string()!=self.project
            || review.generation()!=self.generation || review.session_label()!=self.session
            || !matches!(r.kind,MutationKind::Create|MutationKind::Replace) {return None}
        let bytes=review.data()?;
        let after=format!("{:x}",Sha256::digest(bytes));
        if r.after_sha256.as_ref()!=Some(&after) {return None}
        let digest=|v:Vec<u8>|format!("{:x}",Sha256::digest(v));
        let operation_sha256=digest(serde_json::to_vec(&("litshop.workspace.write.v1",review.tool_name(),r,bytes.len())).ok()?);
        let precondition_sha256=digest(serde_json::to_vec(&("litshop.workspace.precondition.v1",
            &r.project_id,self.generation,&key.scope,&r.target,&r.before_sha256)).ok()?);
        Some(ReviewSubject{
            project_id:self.project.clone(),project_generation:self.generation,
            attempt_id:self.attempt.clone(),session_id:self.session.clone(),call_id:call_id.into(),
            operation_sha256,precondition_sha256,scope_fingerprint:key.scope.clone(),
            requester:self.requester.clone(),facts:ReviewFacts{kind:ReviewKind::Edit,
                resource:ResourceKind::Workspace,affected_count:1,changes_external_state:false,recoverable:true}
        })
    }
}

/// Reload just before resolving a peer and again after its answer. Role routes
/// can change without incrementing the project's generation. Never fall back
/// to a different role, arbitrary profile, coordinator or the requesting agent.
pub struct LiveReview {
    project: StudySnapshot,
    registry: AgentRegistry,
    selected: Option<String>,
    route_revision: u64,
    subject: ReviewSubject,
}
impl LiveReview {
    pub fn read(project: &StudyProject, registry_path: &std::path::Path, subject: ReviewSubject) -> anyhow::Result<Self> {
        let mut snapshot=project.snapshot()?;
        let routes=project.role_routing()?;
        let selected=routes.selected(&snapshot,StudyAgentRole::Reviewer)
            .filter(|b|!b.retired).map(|b|b.id.clone());
        snapshot.agent_bindings=routes.bindings(&snapshot);
        Ok(Self {project:snapshot,registry:AgentRegistry::load(registry_path)?,selected,
            route_revision:routes.revision,subject})
    }
    fn matches_peer(&self,r:&AttemptAgentReceipt)->bool{
        r.role.as_ref().is_some_and(|b|Some(&b.binding_id)==self.selected.as_ref())
            && independent(&self.subject,r,&self.project,&self.registry)
    }
}

/// Host-owned authenticated control lane, not an ACP argument. Implementors
/// must own a dedicated reviewer identity + channel; never expose arbitrary
/// requester-provided clients or configured host tools here.
pub trait DecisionPeer {
    fn identity(&self) -> &AttemptAgentReceipt;
    fn bound_to(&self,live:&LiveReview)->bool { live.matches_peer(self.identity()) }
    fn review(&mut self, challenge: &ReviewerEnvelope) -> anyhow::Result<Vec<u8>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial { OutsideScope, Unavailable, Stale, Invalid, Rejected, MoreReasonNeeded, ChangeRequired }

/// Production scheduled workspace decision when no independently
/// isolated Reviewer dispatcher is installed. A reviewed workspace lease
/// and saved Reviewer preference are not permission for the effect. No
/// human prompt, automatic retry, or positive grant is emitted here.
pub fn deny_scheduled_workspace_without_reviewer(_review:crate::study_workspace_tools::WorkspaceMutationReview)->anyhow::Result<bool>{
    Ok(false)
}

/// Never a grant. AP-2 must arbitrate/journal the sole exact call under its
/// own admission gate AND recheck the actual resource before applying it.
pub enum Recommendation { Standing, Candidate(Box<ReviewEvidence>) }

/// `fresh` is host code that re-reads the exact subject, role routing and
/// registry, including the canonical operation and resource precondition.
/// `gate` must revalidate owner ceiling, selected scope, effect risk and
/// separately attested reviewer isolation. No timeout/manual/allow fallback.
pub fn assess(
    scope: &TaskScope, key: &ScopeKey, peer: Option<&mut dyn DecisionPeer>,
    fresh: impl Fn()->anyhow::Result<LiveReview>,
    gate: impl Fn(&ReviewSubject)->Gate, lifetime:Duration,
)->Result<Recommendation,Denial>{
    let live=fresh().map_err(|_|Denial::Unavailable)?;
    let allowed=|s:&ReviewSubject| scope.eligible(key,s) && gate(s)==Gate::Eligible;
    if !allowed(&live.subject) || !role_current(&live.subject.requester,&live.project,&live.registry){return Err(Denial::OutsideScope)}
    if scope.already_allowed.contains(key){return Ok(Recommendation::Standing)}
    let peer=peer.ok_or(Denial::Unavailable)?;
    let identity=peer.identity().clone();
    if !live.matches_peer(&identity)||!peer.bound_to(&live){return Err(Denial::Stale)}
    let pending=PendingReview::begin(ReviewSelection::Reviewer(identity.clone()),live.subject.clone(),
        &live.project,&live.registry,|s,_|gate(s),lifetime,false).map_err(|_|Denial::Stale)?;
    let bytes=peer.review(pending.envelope()).map_err(|_|Denial::Unavailable)?;
    if bytes.len()>4096{return Err(Denial::Invalid)}
    let latest=fresh().map_err(|_|Denial::Unavailable)?;
    let config_unchanged=|id:&str| live.registry.profiles.iter().find(|p|p.id==id)
        ==latest.registry.profiles.iter().find(|p|p.id==id);
    if !allowed(&latest.subject)||latest.route_revision!=live.route_revision||!latest.matches_peer(peer.identity())
        ||!peer.bound_to(&latest)||!config_unchanged(&identity.profile_id)||!config_unchanged(&live.subject.requester.profile_id){
        return Err(Denial::Stale)
    }
    let evidence=pending.verify(&bytes,peer.identity(),&latest.subject,&latest.project,&latest.registry,
        |s,_|gate(s),false).map_err(|e|match e {ReviewBlocked::InvalidResponse=>Denial::Invalid,_=>Denial::Stale})?;
    match evidence.response.verdict{
        Verdict::Approve=>Ok(Recommendation::Candidate(Box::new(evidence))),
        Verdict::Reject=>Err(Denial::Rejected),Verdict::MoreReasonNeeded=>Err(Denial::MoreReasonNeeded),
        Verdict::ChangeRequired=>Err(Denial::ChangeRequired),
    }
}

use litshop_plugins::execution_security_signal::{AlertCategory,SecurityAlertScope,SecurityAlertSignal};

impl TaskScope {
    /// Build a no-permission observation scope from a real running scheduler
    /// attempt and its durable launch receipt, never from a model call.
    pub fn bind_security_attempt(
        project:&StudyProject,store:&crate::study_scheduler::StudyStore,
        scope:&SecurityAlertScope,session:&str,
    )->anyhow::Result<Self>{
        anyhow::ensure!(token(session)&&store.root()==project.root().join("schedule"),"Security observation scope unavailable");
        let snapshot=project.snapshot()?;
        anyhow::ensure!(snapshot.id==scope.project_id()&&snapshot.generation==scope.generation(),"Security observation scope unavailable");
        let dash=store.dashboard()?;
        let task=dash.schedule.tasks.iter().find(|t|t.id==scope.task_id())
            .ok_or_else(||anyhow::anyhow!("Security observation scope unavailable"))?;
        let timeline=dash.timelines.get(scope.task_id()).ok_or_else(||anyhow::anyhow!("Security observation scope unavailable"))?;
        let requester=timeline.last_agent.clone().ok_or_else(||anyhow::anyhow!("Security observation scope unavailable"))?;
        anyhow::ensure!(task.status==crate::study_scheduler::TaskStatus::Running
            &&task.active_run.as_deref()==Some(scope.attempt_id())
            &&timeline.last_run.as_deref()==Some(scope.attempt_id())&&timeline.ended_ms.is_none()
            &&task.assigned_agent.as_ref().is_none_or(|a|a.matches(&requester))
            &&requester.role.as_ref().is_some_and(|r|r.project_id==scope.project_id()&&r.project_generation==scope.generation()),
            "Security observation scope unavailable");
        Ok(Self{task:scope.task_id().into(),project:snapshot.id,generation:snapshot.generation,
            attempt:scope.attempt_id().into(),session:session.into(),requester,ceiling:BTreeSet::new(),
            already_allowed:BTreeSet::new(),lineage:vec![Arc::new(AtomicBool::new(true))]})
    }

    fn security_subject(&self,signal:&SecurityAlertSignal)->Option<ReviewSubject>{
        let scope=signal.scope();
        if !self.live()||scope.project_id()!=self.project||scope.generation()!=self.generation
            ||scope.task_id()!=self.task||scope.attempt_id()!=self.attempt{return None}
        let digest=|data:Vec<u8>|format!("{:x}",Sha256::digest(data));
        let operation_sha256=digest(serde_json::to_vec(&("litshop.execution.observation.v1",signal)).ok()?);
        let scope_fingerprint=digest(serde_json::to_vec(&("litshop.execution.observation.scope.v1",scope,&self.session)).ok()?);
        let precondition_sha256=digest(serde_json::to_vec(&("litshop.execution.observation.precondition.v1",
            &scope_fingerprint,&self.requester)).ok()?);
        let resource=match signal.category(){
            AlertCategory::SensitiveLocator=>ResourceKind::SensitiveLocator,
            AlertCategory::CredentialResult=>ResourceKind::CredentialResult,
            AlertCategory::NetworkRequested=>ResourceKind::NetworkRequested,
            AlertCategory::ExternalOperation=>ResourceKind::ExternalOperation,
            AlertCategory::DisclosureBoundaryUnavailable=>ResourceKind::DisclosureBoundaryUnavailable,
        };
        let subject=ReviewSubject{project_id:self.project.clone(),project_generation:self.generation,
            attempt_id:self.attempt.clone(),session_id:self.session.clone(),call_id:signal.event_id().into(),
            operation_sha256,precondition_sha256,scope_fingerprint,requester:self.requester.clone(),
            facts:ReviewFacts{kind:ReviewKind::SecurityAlert,resource,affected_count:1,
                changes_external_state:false,recoverable:false}};
        valid(&subject).then_some(subject)
    }

    /// Re-check the durable running task immediately before and after a
    /// reviewer response. A changed/recovered/ended attempt is not eligible.
    pub fn security_attempt_current(&self,project:&StudyProject,store:&crate::study_scheduler::StudyStore,
        scope:&SecurityAlertScope)->bool{
        self.live()&&Self::bind_security_attempt(project,store,scope,&self.session)
            .is_ok_and(|fresh|fresh.project==self.project&&fresh.task==self.task&&fresh.attempt==self.attempt
                &&fresh.generation==self.generation&&fresh.requester==self.requester)
    }
}

/// Independent observation-only review. The caller's fresh+gate must both
/// revalidate actual running attempt and isolated reviewer identity. Unlike
/// assess(), this returns only a verdict, NEVER ReviewEvidence or a grant.
/// The normal permission ceiling is not widened for external operations.
pub fn assess_security_alert(
    scope:&TaskScope,signal:&SecurityAlertSignal,peer:Option<&mut dyn DecisionPeer>,
    fresh:impl Fn(&ReviewSubject)->anyhow::Result<LiveReview>,
    gate:impl Fn(&ReviewSubject)->Gate,lifetime:Duration,
)->Result<Verdict,Denial>{
    let subject=scope.security_subject(signal).ok_or(Denial::OutsideScope)?;
    let live=fresh(&subject).map_err(|_|Denial::Unavailable)?;
    let allowed=|s:&ReviewSubject|scope.security_subject(signal).as_ref()==Some(s)&&gate(s)==Gate::Eligible;
    if live.subject!=subject||!allowed(&live.subject)||!role_current(&live.subject.requester,&live.project,&live.registry){
        return Err(Denial::OutsideScope);
    }
    let peer=peer.ok_or(Denial::Unavailable)?;
    let identity=peer.identity().clone();
    if !live.matches_peer(&identity)||!peer.bound_to(&live){return Err(Denial::Stale);}
    let pending=PendingReview::begin_security_alert(ReviewSelection::Reviewer(identity.clone()),subject.clone(),
        &live.project,&live.registry,|s,_|gate(s),lifetime,false).map_err(|_|Denial::Stale)?;
    let bytes=peer.review(pending.envelope()).map_err(|_|Denial::Unavailable)?;
    if bytes.len()>4096{return Err(Denial::Invalid);}
    let latest=fresh(&subject).map_err(|_|Denial::Unavailable)?;
    let config_unchanged=|id:&str|live.registry.profiles.iter().find(|p|p.id==id)
        ==latest.registry.profiles.iter().find(|p|p.id==id);
    if latest.subject!=subject||!allowed(&latest.subject)||latest.route_revision!=live.route_revision
        ||!latest.matches_peer(peer.identity())||!peer.bound_to(&latest)
        ||!config_unchanged(&identity.profile_id)||!config_unchanged(&subject.requester.profile_id){
        return Err(Denial::Stale);
    }
    let evidence=pending.verify(&bytes,peer.identity(),&latest.subject,&latest.project,&latest.registry,
        |s,_|gate(s),false).map_err(|e|match e{ReviewBlocked::InvalidResponse=>Denial::Invalid,_=>Denial::Stale})?;
    // Free-form reviewer reason might itself contain untrusted material.
    // Never expose it in an alert card, log, model prompt or permission token.
    Ok(evidence.response.verdict)
}

/// The reviewed executable may itself have vendor-native tools. This adapter
/// provides *no Litshop/ACP* tools and does not claim to be an OS sandbox.
/// Production MUST first attest confinement for this exact executable AND
/// launch arguments; a checked role box or an empty tool list is not proof.
/// The caller supplies that device-owned check; there is no model/RPC setter.
pub struct AcpDecisionPeer {
    profile:litshop_plugins::agent_profiles::AgentProfile,
    identity: AttemptAgentReceipt,
    client: litshop_plugins::acp::AcpClient,
    session: String,
    live: Arc<dyn Fn() -> bool + Send + Sync>,
}
const REVIEW_PROMPT: &str="Evaluate the supplied host-generated facts only. Security-alert verdicts are observations and do not grant permission to read files, execute, or connect. If insufficient, return more_reason_needed. Respond with exactly one JSON object: version, nonce, subject_sha256 and expires_at_ms copied exactly, verdict (approve, reject, change_required or more_reason_needed), and a concise reason. Return no Markdown or tool calls.";
impl AcpDecisionPeer {
    pub fn open(
        live: &LiveReview,
        launch: &litshop_plugins::agent_profiles::AgentLaunchReview,
        owner_confirmed: bool,
        isolated_and_current: Arc<dyn Fn()->bool+Send+Sync>,
    )->anyhow::Result<Self>{
        use litshop_plugins::acp::{AcpClient,AcpSessionSetup};
        use crate::study_scheduler::AttemptRoleReceipt;
        let b=live.project.agent_bindings.iter().find(|b|Some(&b.id)==live.selected.as_ref() && b.role==StudyAgentRole::Reviewer && !b.retired)
            .ok_or_else(||anyhow::anyhow!("Reviewer is unavailable"))?;
        let p=launch.profile();
        anyhow::ensure!(owner_confirmed && isolated_and_current() && b.profile_id==p.id
            && live.registry.profiles.iter().any(|a|a==p && a.enabled && b.role.allows_profile(a))
            && launch.cwd().is_none() && !p.persistent_auth_home && p.environment_refs.is_empty(),
            "Reviewer launch unavailable");
        let identity=AttemptAgentReceipt{prompt_graph:None, profile_id:p.id.clone(),profile_revision:p.revision,profile_name:p.name.clone(),
            executable_sha256:launch.sha256().into(),prompt_sha256:format!("{:x}",Sha256::digest(REVIEW_PROMPT.as_bytes())),
            role:Some(AttemptRoleReceipt{project_id:live.project.id.clone(),project_generation:live.project.generation,
                binding_id:b.id.clone(),binding_revision:b.revision,role:b.role,name:b.name.clone()})};
        anyhow::ensure!(live.matches_peer(&identity),"Reviewer must be independent");
        let mut client=AcpClient::spawn_reviewed(launch,owner_confirmed)?;
        client.initialize()?;
        anyhow::ensure!(client.supports_new_session_instructions(),"Independent reviewer instructions unsupported");
        let fence=isolated_and_current.clone();
        client.set_session_setup(AcpSessionSetup::new(None,Some(REVIEW_PROMPT.into()))?
            .with_session_authority_guard(move||fence()))?;
        let session=client.new_session()?;
        Ok(Self{client,session,identity,profile:p.clone(),live:isolated_and_current})
    }
}
impl DecisionPeer for AcpDecisionPeer{
    fn identity(&self)->&AttemptAgentReceipt{&self.identity}
    fn bound_to(&self,live:&LiveReview)->bool {
        (self.live)() && live.matches_peer(&self.identity) && live.registry.profiles.iter().any(|p|p==&self.profile)
    }
    fn review(&mut self,challenge:&ReviewerEnvelope)->anyhow::Result<Vec<u8>>{
        anyhow::ensure!((self.live)(),"Reviewer unavailable");
        let reply=self.client.prompt(&self.session,&serde_json::to_string(challenge)?)?;
        anyhow::ensure!((self.live)() && reply.stop_reason=="end_turn" && reply.text.len()<=4096,
            "Reviewer returned no complete decision");
        Ok(reply.text.into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use super::super::tests::fixture;
    fn state(s:&ReviewSubject,p:&StudySnapshot,r:&AgentRegistry)->LiveReview {
        LiveReview{project:p.clone(),registry:r.clone(),selected:Some(p.agent_bindings[1].id.clone()),route_revision:0,subject:s.clone()}
    }
    fn key(s:&ReviewSubject)->ScopeKey{ScopeKey::new("add_note",&s.scope_fingerprint).unwrap()}
    fn scope(s:&ReviewSubject,allowed:bool)->TaskScope{
        let keys=BTreeSet::from([key(s)]);
        TaskScope::bootstrap("root",s,keys.clone(),if allowed{keys}else{BTreeSet::new()}).unwrap()
    }
    struct Peer(AttemptAgentReceipt,Verdict);
    impl DecisionPeer for Peer{
        fn identity(&self)->&AttemptAgentReceipt{&self.0}
        fn review(&mut self,q:&ReviewerEnvelope)->anyhow::Result<Vec<u8>>{
            Ok(serde_json::to_vec(&ReviewerResponse{version:1,nonce:q.nonce.clone(),subject_sha256:q.subject_sha256.clone(),
                expires_at_ms:q.expires_at_ms,verdict:self.1,reason:"fixture".into()})?)
        }
    }
    #[test]
    fn missing_self_retired_and_wrong_route_reject(){
        let(s,r,p,reg)=fixture();let k=key(&s);let scope=scope(&s,false);
        let f=||Ok(state(&s,&p,&reg));let g=|_:&ReviewSubject|Gate::Eligible;let ttl=Duration::from_secs(4);
        assert_eq!(assess(&scope,&k,None,f,g,ttl).err(),Some(Denial::Unavailable));
        assert_eq!(assess(&scope,&k,Some(&mut Peer(s.requester.clone(),Verdict::Approve)),f,g,ttl).err(),Some(Denial::Stale));
        let mut peer=Peer(r,Verdict::Approve);
        assert_eq!(assess(&scope,&k,Some(&mut peer),||{let mut st=f()?;st.selected=Some("retired".into());Ok(st)},g,ttl).err(),Some(Denial::Stale));
        assert_eq!(assess(&scope,&k,Some(&mut peer),f,|_|Gate::ManualRequired,ttl).err(),Some(Denial::OutsideScope));
    }
    #[test]
    fn route_or_resource_change_during_review_rejects(){
        let(s,r,p,reg)=fixture();let init=scope(&s,false);let k=key(&s);let ttl=Duration::from_secs(5);
        for route_change in [false,true]{
            let once=Cell::new(false);let mut peer=Peer(r.clone(),Verdict::Approve);
            assert_eq!(assess(&init,&k,Some(&mut peer),||{let mut v=state(&s,&p,&reg);
                if once.replace(true){if route_change{v.route_revision+=1}else{v.subject.precondition_sha256="f".repeat(64)}}
                Ok(v)},|_|Gate::Eligible,ttl).err(),Some(Denial::Stale));
        }
    }
    #[test]
    fn children_intersect_scopes_and_cannot_outlive_revocation(){
        let(s,_,p,reg)=fixture();let root=scope(&s,true);let mut child=s.clone();child.attempt_id="child".into();child.session_id="new".into();
        let k=key(&child);let mut outside=child.clone();outside.scope_fingerprint="f".repeat(64);let foreign=key(&outside);
        let c=root.child("nested",&child,&BTreeSet::from([k.clone(),foreign.clone()])).unwrap();
        assert!(matches!(assess(&c,&k,None,||Ok(state(&child,&p,&reg)),|_|Gate::Eligible,Duration::from_secs(2)),Ok(Recommendation::Standing)));
        assert!(!c.eligible(&foreign,&outside));assert!(!c.eligible(&k,&s));
        root.revoke();assert!(!c.eligible(&k,&child));assert!(root.child("nested",&child,&BTreeSet::new()).is_none());
    }
    #[test]
    #[cfg(target_os="linux")]
    fn prepared_file_edit_checks_actual_project_reviewer_and_file_commit()->anyhow::Result<()> {
        use crate::study_workspace_tools::StudyWorkspaceToolReview;
        use crate::study_scheduler::AttemptRoleReceipt;
        use crate::study_tools::StudyToolReview;
        use crate::ResearchSessionLease;
        use std::sync::Mutex;
        let dir=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=dir.path().join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&dir.path().join("projects"),&library,"Reviewer fixture","")?;
        let (mut s,_,_,mut reg)=fixture();
        let snapshot=project.snapshot()?;
        let store=dir.path().join("registry.json");
        reg.save(&store)?;
        let routes=project.save_role_routing(&snapshot,0,&[
            (StudyAgentRole::Executor,Some(reg.profiles[0].clone())),
            (StudyAgentRole::Reviewer,Some(reg.profiles[1].clone()))],&store)?;
        let binding=|role| {
            let b=routes.selected(&snapshot,role).unwrap();
            AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,
                binding_id:b.id.clone(),binding_revision:b.revision,role,name:b.name.clone()}
        };
        s.project_id=snapshot.id.clone();s.project_generation=snapshot.generation;
        s.requester.role=Some(binding(StudyAgentRole::Executor));
        let mut r=s.requester.clone();
        r.role=Some(binding(StudyAgentRole::Reviewer));
        r.profile_id=reg.profiles[1].id.clone();r.profile_name=reg.profiles[1].name.clone();r.profile_revision=reg.profiles[1].revision;
        let k=ScopeKey::new("write_workspace_file",&s.scope_fingerprint).unwrap();
        let a=TaskScope::bootstrap("parent",&s,BTreeSet::from([k.clone()]),BTreeSet::new()).unwrap();
        let project_clone=project.clone();let peer=Mutex::new(Peer(r,Verdict::Approve));
        let audit=Arc::new(Mutex::new(Vec::new()));let seen=audit.clone();
        let review=StudyWorkspaceToolReview::prepare(&project,&s.session_id,&BTreeSet::from(["write_workspace_file".into()]))?;
        let workspace=review.approve(true,move|req|{
            let precise=a.prepared_workspace_write(&k,&req.receipt().id.to_string(),&req).unwrap();
            let state=|| LiveReview::read(&project_clone,&store,precise.clone());
            let mut p=peer.lock().unwrap();
            p.1=if req.receipt().target=="result.txt"{Verdict::Approve}else{Verdict::Reject};
            match assess(&a,&k,Some(&mut *p),state,|_|Gate::Eligible,Duration::from_secs(5)){
                Ok(Recommendation::Candidate(ev)) if ev.subject==precise=>{
                    // Test-only AP-2 single winner. Never authorizes a second
                    // request and does not modify a retained task scope.
                    let mut v=seen.lock().unwrap();
                    if v.contains(&ev.subject.call_id){return Ok(false)}
                    v.push(ev.subject.call_id);Ok(true)
                }
                _=>Ok(false)
            }
        })?;
        let project_read=StudyToolReview::prepare_scope_only(&project,&s.session_id)?.approve(true)?;
        let lease=ResearchSessionLease::with_workspace(None,Some(project_read),Some(workspace))?;
        let args=|path:&str|serde_json::json!({"path":path,"expected_sha256":"missing","encoding":"utf8","data":"fixture"});
        let saved=lease.call_tool("write_workspace_file",&args("result.txt"))?;
        assert_eq!(saved["committed"],true);
        assert_eq!(std::fs::read(project.workspace().join("result.txt"))?,b"fixture");
        assert!(lease.call_tool("write_workspace_file",&args("denied.txt")).is_err());
        assert!(!project.workspace().join("denied.txt").exists());assert_eq!(audit.lock().unwrap().len(),1);
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn actual_scheduled_security_alert_reviews_without_grant_or_raw_reason()->anyhow::Result<()> {
        use crate::execution_security_alerts::{SecurityAlertLedger,AlertDisposition};
        use crate::study_scheduler::{StudyStore,TaskSpec,TaskStatus,AttemptRoleReceipt};
        use std::collections::BTreeMap;
        let dir=tempfile::tempdir_in(std::env::current_dir()?)?;
        let library=dir.path().join("library");std::fs::create_dir(&library)?;
        let project=StudyProject::create(&dir.path().join("projects"),&library,"Security fixture","")?;
        let(mut s,_,_,mut reg)=fixture();
        reg.profiles[1].program=std::path::PathBuf::from("/usr/bin/python3");
        reg.profiles[1].args=vec!["-I".into(),concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/owned_reviewer_peer.py").into(),"approve".into()];
        let snapshot=project.snapshot()?;
        let registry_path=dir.path().join("registry.json");reg.save(&registry_path)?;
        let routes=project.save_role_routing(&snapshot,0,&[
            (StudyAgentRole::Executor,Some(reg.profiles[0].clone())),
            (StudyAgentRole::Reviewer,Some(reg.profiles[1].clone()))],&registry_path)?;
        let b=routes.selected(&snapshot,StudyAgentRole::Executor).unwrap();
        s.requester.role=Some(AttemptRoleReceipt{project_id:snapshot.id.clone(),project_generation:snapshot.generation,
            binding_id:b.id.clone(),binding_revision:b.revision,role:b.role,name:b.name.clone()});
        let schedule=project.root().join("schedule");std::fs::create_dir(&schedule)?;
        let mut store=StudyStore::create(&schedule,"Security fixture","")?;
        let task=store.add_task(TaskSpec{prompt_config:None, title:"Check alert".into(),prompt:"Fixture job".into(),dependencies:vec![],parent_id:None})?;
        let revision=store.snapshot()?.tasks.into_iter().find(|t|t.id==task).unwrap().revision;
        let run=store.claim_ready(1,&BTreeMap::from([(task.clone(),revision)]))?.remove(0).run_id;
        store.mark_running_with_agent(&task,&run,Some(s.requester.clone()))?;
        let scope=SecurityAlertScope::new(&snapshot.id,snapshot.generation,&task,&run)?;
        let host_scope=TaskScope::bind_security_attempt(&project,&store,&scope,&run)?;
        let ledger=SecurityAlertLedger::new(scope.clone());
        let signal=SecurityAlertSignal::new(scope.clone(),uuid::Uuid::new_v4(),AlertCategory::NetworkRequested)?;
        let id=signal.event_id().to_owned();
        ledger.observe(signal.clone(),true)?;
        let subject=host_scope.security_subject(&signal).unwrap();
        let fresh=|subject:&ReviewSubject|LiveReview::read(&project,&registry_path,subject.clone());
        let live=fresh(&subject)?;
        let launch=reg.profiles[1].review()?;
        // This known local, authored synthetic peer has no tools. The real
        // ACP wire is exercised, not claimed production isolation.
        let mut peer=AcpDecisionPeer::open(&live,&launch,true,Arc::new(||true))?;
        let gate=|_:&ReviewSubject|if host_scope.security_attempt_current(&project,&store,&scope){Gate::Eligible}else{Gate::InvalidOrRevoked};
        let disposition=ledger.adjudicate(&id,AlertCategory::NetworkRequested,&host_scope,Some(&mut peer),fresh,gate,Duration::from_secs(5))?;
        assert_eq!(disposition,AlertDisposition::ReviewedNoGrant(Verdict::Approve));
        let record=serde_json::to_string(&ledger.receipt()?)?;
        assert!(!record.contains("Synthetic decision")&&!record.contains(dir.path().to_str().unwrap()));
        assert!(host_scope.ceiling.is_empty()&&host_scope.already_allowed.is_empty());
        let key=ScopeKey::new("network", &subject.scope_fingerprint).unwrap();
        assert!(assess(&host_scope,&key,None,||fresh(&subject),gate,Duration::from_secs(1)).is_err());
        assert!(ledger.adjudicate(&id,AlertCategory::NetworkRequested,&host_scope,None,fresh,gate,Duration::from_secs(1)).is_err());
        let next=SecurityAlertSignal::new(scope.clone(),uuid::Uuid::new_v4(),AlertCategory::SensitiveLocator)?;
        ledger.observe(next.clone(),true)?;
        assert_eq!(ledger.adjudicate(next.event_id(),next.category(),&host_scope,None,fresh,gate,Duration::from_secs(1))?,AlertDisposition::HeldReviewerUnavailable);
        let stale=SecurityAlertSignal::new(scope.clone(),uuid::Uuid::new_v4(),AlertCategory::CredentialResult)?;
        ledger.observe(stale.clone(),true)?;
        store.finish(&task,&run,TaskStatus::Failed,"Stopped before external authorization")?;
        assert!(!host_scope.security_attempt_current(&project,&store,&scope));
        let gate=|_:&ReviewSubject|if host_scope.security_attempt_current(&project,&store,&scope){Gate::Eligible}else{Gate::InvalidOrRevoked};
        assert_eq!(ledger.adjudicate(stale.event_id(),stale.category(),&host_scope,None,fresh,gate,Duration::from_secs(1))?,AlertDisposition::HeldStaleOrRevoked);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn tool_free_fixture_uses_actual_acp_rpc_for_four_outcomes()->anyhow::Result<()>{
        use std::path::PathBuf;
        for verdict in ["approve","reject","change_required","more_reason_needed"] {
            let(s,_,p,mut reg)=fixture();
            reg.profiles[1].program=PathBuf::from("/usr/bin/python3");
            reg.profiles[1].args=vec!["-I".into(),concat!(env!("CARGO_MANIFEST_DIR"),"/tests/fixtures/owned_reviewer_peer.py").into(),verdict.into()];
            let st=state(&s,&p,&reg);
            let launch=reg.profiles[1].review()?;
            // Authored deterministic no-I/O local fixture, never a production
            // endorsement of running arbitrary Python/provider code unsandboxed.
            let mut peer=AcpDecisionPeer::open(&st,&launch,true,Arc::new(||true))?;
            let v=assess(&scope(&s,false),&key(&s),Some(&mut peer),||Ok(state(&s,&p,&reg)),|_|Gate::Eligible,Duration::from_secs(5));
            match verdict {
                "approve"=>assert!(matches!(v,Ok(Recommendation::Candidate(_)))),
                "reject"=>assert_eq!(v.err(),Some(Denial::Rejected)),
                "change_required"=>assert_eq!(v.err(),Some(Denial::ChangeRequired)),
                _=>assert_eq!(v.err(),Some(Denial::MoreReasonNeeded))
            }
        }
        Ok(())
    }
}
