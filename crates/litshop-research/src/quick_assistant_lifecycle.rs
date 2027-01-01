//! Owner-only temporary Quick Assistant lifecycle. The conversation lives in
//! the ordinary ChatCatalog; the temporary lease owns no research workspace,
//! literature data, execution grant, or authority to contact a provider.
use anyhow::{ensure,Context,Result};
use litshop_plugins::acp_sessions::{SessionManager,SessionStatus};
use serde::{Serialize,Deserialize};
use std::{path::{Path,PathBuf},time::Duration};
use uuid::Uuid;
#[path="quick_assistant_sandbox_port.rs"]
mod sandbox_port;
use sandbox_port::TransientExecutionPort;

#[derive(Clone,Copy,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum QuickAssistantPhase{Created,Opening,Active,Stopping,ArchivePending,CleanupPending,Cleaned}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickAssistantState{
    pub lease_id:Uuid,pub chat_id:Uuid,pub epoch:Option<String>,
    pub phase:QuickAssistantPhase,pub archive_revision:Option<u64>,
}
impl QuickAssistantState{
    pub(crate) fn new(chat_id:Uuid)->Self{Self{lease_id:Uuid::new_v4(),chat_id,epoch:None,phase:QuickAssistantPhase::Created,archive_revision:None}}
    pub(crate) fn valid(&self)->bool{
        self.lease_id.get_version_num()==4&&self.chat_id.get_version_num()==4
            && self.epoch.as_ref().is_none_or(|v|Uuid::parse_str(v).is_ok_and(|id|id.to_string()==*v))
            && self.archive_revision.is_none_or(|r|r>0)
            && match self.phase{
                QuickAssistantPhase::Created|QuickAssistantPhase::Opening=>self.epoch.is_none()&&self.archive_revision.is_none(),
                QuickAssistantPhase::Active=>self.epoch.is_some()&&self.archive_revision.is_none(),
                QuickAssistantPhase::Stopping|QuickAssistantPhase::ArchivePending=>self.archive_revision.is_none(),
                QuickAssistantPhase::CleanupPending|QuickAssistantPhase::Cleaned=>self.archive_revision.is_some(),
            }
    }
    pub(crate) fn follows(&self,prior:&Self)->bool{
        self.valid()&&self.lease_id==prior.lease_id&&self.chat_id==prior.chat_id
            && (self.epoch==prior.epoch||(prior.phase==QuickAssistantPhase::Opening
                &&self.phase==QuickAssistantPhase::Active&&prior.epoch.is_none()&&self.epoch.is_some()))
            && (self.archive_revision==prior.archive_revision||(prior.phase==QuickAssistantPhase::ArchivePending
                &&self.phase==QuickAssistantPhase::CleanupPending&&prior.archive_revision.is_none()))
            && matches!((prior.phase,self.phase),
                (QuickAssistantPhase::Created,QuickAssistantPhase::Opening|QuickAssistantPhase::Stopping)
                |(QuickAssistantPhase::Opening,QuickAssistantPhase::Active|QuickAssistantPhase::Stopping)
                |(QuickAssistantPhase::Active,QuickAssistantPhase::Stopping)
                |(QuickAssistantPhase::Stopping,QuickAssistantPhase::ArchivePending)
                |(QuickAssistantPhase::ArchivePending,QuickAssistantPhase::CleanupPending)
                |(QuickAssistantPhase::CleanupPending,QuickAssistantPhase::Cleaned))
    }
}
fn device_base()->Result<PathBuf>{
    Ok(litshop_plugins::agent_profiles::default_registry_path()?.with_file_name("quick-assistant-transient"))
}
/// Strict private directory lifecycle is only available on the reviewed
/// Linux openat2 implementation. Other platforms may use a separately
/// reviewed text-only actor without a temporary directory. Never treat a
/// generic ACP provider as an isolated OS execution runtime.
/// Compile-time backend availability; prepare still probes actual openat2.
pub fn temporary_root_supported()->bool{cfg!(target_os="linux")}
pub fn execution_available()->bool{sandbox_port::execution_available()}
pub fn network_tool_available()->bool{false}

/// Read-only approval of the fixed device-private root; contains no
/// provider, process, sandbox or filesystem tool grant.
pub struct QuickAssistantReview{
    state:QuickAssistantState,
    #[cfg(target_os="linux")] root:crate::quick_assistant_private_root::RootReview,
}
impl QuickAssistantReview{
    pub fn prepare(chat_id:Uuid,library:&Path,research_base:&Path)->Result<Self>{
        Self::prepare_at(chat_id,&device_base()?,library,research_base)
    }
    pub(crate) fn prepare_at(chat_id:Uuid,base:&Path,library:&Path,research_base:&Path)->Result<Self>{
        ensure!(chat_id.get_version_num()==4,"Invalid quick assistant conversation");
        #[cfg(target_os="linux")]{
            let state=QuickAssistantState::new(chat_id);
            let root=crate::quick_assistant_private_root::RootReview::prepare(base,library,research_base)?;
            Ok(Self{state,root})
        }
        #[cfg(not(target_os="linux"))]{
            let _=(base,library,research_base);
            anyhow::bail!("Verified private temporary-root cleanup unavailable on this platform")
        }
    }
    pub fn approve(self,approved:bool)->Result<QuickAssistantHost>{
        ensure!(approved,"Quick Assistant temporary root not approved");
        #[cfg(target_os="linux")]{
            let root=self.root.create(&self.state)?;
            Ok(QuickAssistantHost::new(self.state,Some(root)))
        }
        #[cfg(not(target_os="linux"))]{
            anyhow::bail!("Verified private temporary-root cleanup unavailable on this platform")
        }
    }
}
use crate::agent_chat_catalog::{ChatCatalog,QuickCatalogBinding,QuickChatWriter,QuickChatArchiveWitness,QuickChatOutcome,QuickArtifactReview,QuickArtifactSeal};
use litshop_plugins::execution_result_guard::ResultGuard;
fn verified_archive(proof:&QuickChatArchiveWitness,state:&QuickAssistantState)->Result<u64>{
    ensure!(proof.chat_id()==state.chat_id.to_string()&&proof.session_epoch()==state.epoch.as_deref(),"Quick Assistant archive actor differs");
    proof.verify_persisted()?;Ok(proof.revision())
}
/// Exact local physical file witness; opaque outside the host/archive ports.
pub(crate) struct QuickArtifactCandidate{pub(crate) bytes:Vec<u8>,pub(crate) identity:String}
/// Sole owner of one actual SessionManager and the private temporary root.
/// Ordinary panel hide/show does not drop this owner. After Stop, keep it in
/// a background owner/reaper until phase is ArchivePending/CleanupPending.
/// No public generic send or tool approval entry point.
pub struct QuickAssistantHost{
    state:QuickAssistantState,sessions:SessionManager,journal_fault:bool,turn_admitted:Option<u64>,archive_catalog:Option<QuickCatalogBinding>,
    execution:TransientExecutionPort,
    #[cfg(target_os="linux")] root:Option<crate::quick_assistant_private_root::PrivateRoot>,
}
impl QuickAssistantHost{
    #[cfg(target_os="linux")]
    fn new(state:QuickAssistantState,root:Option<crate::quick_assistant_private_root::PrivateRoot>)->Self{
        let execution=TransientExecutionPort::new(&state,root.is_some());
        Self{state,sessions:SessionManager::new(),journal_fault:false,turn_admitted:None,archive_catalog:None,execution,root}
    }
    /// Explicit text-only mode when no confirmed temporary root is needed.
    /// Does not confer a CWD, filesystem, execution or network grant.
    pub fn text_only(chat_id:Uuid,approved:bool)->Result<Self>{
        ensure!(approved&&chat_id.get_version_num()==4,"Quick Assistant conversation not approved");
        let state=QuickAssistantState::new(chat_id);
        let execution=TransientExecutionPort::new(&state,false);
        Ok(Self{state,sessions:SessionManager::new(),journal_fault:false,turn_admitted:None,archive_catalog:None,execution,#[cfg(target_os="linux")]root:None})
    }
    pub fn state(&self)->&QuickAssistantState{&self.state}
    pub fn owned_worker_count(&self)->usize{self.sessions.owned_worker_count()}
    pub fn cleanup_uncertain(&self)->bool{self.journal_fault}
    pub fn has_temporary_root(&self)->bool{
        #[cfg(target_os="linux")]{self.root.is_some()}
        #[cfg(not(target_os="linux"))]{false}
    }
    /// Trusted host only; no model or frontend receives this path.
    pub(crate) fn temporary_workspace(&self)->Option<&Path>{
        #[cfg(target_os="linux")]{self.root.as_ref().map(|r|r.workspace())}
        #[cfg(not(target_os="linux"))]{None}
    }
    /// One actual independent archive catalog, outside the entire transient
    /// base. Never create a writable conversation inside a cleanup root.
    pub(crate) fn bind_archive_catalog(&mut self,db:&ChatCatalog)->Result<()>{
        ensure!(self.state.phase==QuickAssistantPhase::Created&&self.archive_catalog.is_none()&&self.sessions.owned_worker_count()==0,"Quick Assistant archive binding changed");
        let path=db.physical_catalog_path();
        if let Some(workspace)=self.temporary_workspace(){
            let base=workspace.parent().and_then(Path::parent).context("Invalid Quick Assistant transient base")?;
            ensure!(!path.starts_with(base),"Quick Assistant archive inside temporary storage");
        }
        self.archive_catalog=Some(db.quick_catalog_binding()?);Ok(())
    }
    pub(crate) fn archive_catalog_matches(&self,proof:&QuickChatArchiveWitness)->bool{
        self.archive_catalog.as_ref().is_some_and(|catalog|catalog.same(proof.catalog_binding())
            &&catalog.path()==proof.catalog_path()&&catalog.verify().is_ok()&&proof.catalog_binding().verify().is_ok())
    }
    fn verified_archive(&self,proof:&QuickChatArchiveWitness)->Result<u64>{
        ensure!(self.archive_catalog_matches(proof),"Quick Assistant archive belongs to another owner catalog");
        verified_archive(proof,&self.state)
    }
    fn transition(&mut self,phase:QuickAssistantPhase,epoch:Option<String>,archive_revision:Option<u64>)->Result<()>{
        ensure!(!self.journal_fault,"Quick Assistant journal outcome unknown");
        let mut next=self.state.clone();next.phase=phase;next.epoch=epoch;next.archive_revision=archive_revision;
        ensure!(next.follows(&self.state),"Invalid Quick Assistant lifecycle transition");
        #[cfg(target_os="linux")]if let Some(root)=self.root.as_mut(){
            if let Err(e)=root.append(&next){self.journal_fault=true;return Err(e)}
        }
        self.state=next;Ok(())
    }
    /// Actual reviewed owner launch with only a tool-free text setup. No
    /// arbitrary setup, workspace provider, tasks, automatic network tool,
    /// or unreviewed CWD. ACP trust remains explicit; this is not MXC.
    pub fn open_reviewed(&mut self,review:litshop_plugins::agent_profiles::AgentLaunchReview,
        approved:bool,auth:impl FnOnce(&[litshop_plugins::acp::AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        ensure!(approved&&review.profile().allows_role(litshop_plugins::agent_profiles::AgentRoleKind::Assistant),"Exact Quick Assistant launch review required");
        // Never hand a root-bearing launch to the unconfined ACP spawn.
        // This veto precedes even Opening and any provider contact.
        self.execution.review_text_only(&self.state,self.has_temporary_root(),review.cwd())?;
        let choices=review.profile().config_choices.iter().map(|c|c.acp()).collect();
        let id=self.state.chat_id.to_string();
        let setup=litshop_plugins::acp::AcpSessionSetup::new(None,Some("You are a temporary assistant. Answer the owner's request using the supplied text. No tools, file operations, code execution or task delegation are authorized. Distinguish actual evidence from uncertainty. Do not invent results. Respond in the owner's language.".into()))?.for_quick_assistant(&id)?;
        let opened=self.begin_session(&review)?.open_new_with_setup(id,review,choices,setup,true,auth);
        if let Err(e)=opened{let _=self.request_stop();return Err(e)}
        Ok(())
    }
    /// Record opening before a reviewed actual provider contact. Private to
    /// this module; the caller cannot inject a different session setup.
    fn begin_session(&mut self,review:&litshop_plugins::agent_profiles::AgentLaunchReview)->Result<&mut SessionManager>{
        ensure!(self.state.phase==QuickAssistantPhase::Created&&self.sessions.owned_worker_count()==0&&self.archive_catalog.is_some(),"Quick Assistant already opened or archive not bound");
        self.archive_catalog.as_ref().context("Quick Assistant archive not bound")?.verify()?;
        let root_present=self.has_temporary_root();
        self.execution.claim_text_only(&self.state,root_present,review.cwd())?;
        self.transition(QuickAssistantPhase::Opening,None,None)?;
        Ok(&mut self.sessions)
    }
    /// Capture a real SessionManager entry after owner-approved opening.
    /// An epoch/status supplied by a frontend is not accepted.
    pub fn bind_actual_actor(&mut self)->Result<String>{
        ensure!(self.state.phase==QuickAssistantPhase::Opening&&self.sessions.owned_worker_count()==1,"Quick Assistant must own one actual actor");
        let id=self.state.chat_id.to_string();
        let status=self.sessions.try_observed_status(&id).context("Quick Assistant actor observation unavailable")?;
        ensure!(status.local_id==id&&Uuid::parse_str(&status.session_epoch).is_ok_and(|u|u.to_string()==status.session_epoch),"Quick Assistant actual actor binding mismatch");
        let epoch=status.session_epoch;
        self.transition(QuickAssistantPhase::Active,Some(epoch.clone()),None)?;
        Ok(epoch)
    }
    fn active_session(&mut self)->Result<&mut SessionManager>{
        ensure!(self.state.phase==QuickAssistantPhase::Active&&!self.journal_fault&&self.sessions.owned_worker_count()==1,"Quick Assistant not active");
        let status=self.actor_status().context("Quick Assistant exact actor unavailable")?;
        ensure!(self.state.epoch.as_ref()==Some(&status.session_epoch),"Quick Assistant actor changed");
        Ok(&mut self.sessions)
    }
    /// Exact explicit next turn, only while no earlier turn is outstanding. The existing ACP owner admission receipt
    /// is a mailbox receipt, not final provider completion. The archive
    /// adapter must durably retain the corresponding user text and stop on
    /// any save uncertainty; no automatic retry or next turn is granted.
    pub(crate) fn send_reviewed_text(&mut self,epoch:&str,text:String,approved:bool)->Result<u64>{
        ensure!(self.state.epoch.as_deref()==Some(epoch)&&approved&&self.turn_admitted.is_none(),"Quick Assistant requires one exact reviewed outstanding turn");
        let id=self.state.chat_id.to_string();
        let sent=self.active_session()?.send_exact_quick_owner_text(&id,epoch,text,true);
        match sent{Ok(turn)=>{self.turn_admitted=Some(turn);Ok(turn)},Err(e)=>{let _=self.request_stop();Err(e)}}
    }
    fn send_reviewed_material(&mut self,epoch:&str,wire:String,visible:String,release:litshop_plugins::acp_sessions::ReviewedQuickMaterialGuard)->Result<u64>{
        ensure!(self.state.epoch.as_deref()==Some(epoch)&&self.turn_admitted.is_none(),"Quick Assistant material actor changed");
        let id=self.state.chat_id.to_string();
        let sent=self.active_session()?.send_exact_quick_material_guarded(&id,wire,visible,true,release);
        match sent{Ok(turn)=>{self.turn_admitted=Some(turn);Ok(turn)},Err(e)=>{let _=self.request_stop();Err(e)}}
    }
    pub(crate) fn drain_actual_updates(&self)->Result<Vec<litshop_plugins::acp_sessions::SessionUpdate>>{
        ensure!(self.sessions.owned_worker_count()==1,"Quick Assistant actor unavailable");
        self.sessions.drain_updates(&self.state.chat_id.to_string())
    }
    pub(crate) fn actual_history(&self)->Result<litshop_plugins::acp_sessions::SavedConversation>{
        ensure!(self.sessions.owned_worker_count()==1,"Quick Assistant actor unavailable");
        self.sessions.history(&self.state.chat_id.to_string())
    }
    pub fn actor_status(&self)->Option<SessionStatus>{
        let status=self.sessions.try_observed_status(&self.state.chat_id.to_string())?;
        (self.state.epoch.as_ref()==Some(&status.session_epoch)&&status.local_id==self.state.chat_id.to_string()).then_some(status)
    }
    /// Actual owned close/cancel, including Opening. Never claims reap from
    /// a terminal provider frame or from disappearing UI projection.
    pub fn request_stop(&mut self)->Result<()>{
        if matches!(self.state.phase,QuickAssistantPhase::ArchivePending|QuickAssistantPhase::CleanupPending|QuickAssistantPhase::Cleaned){return Ok(())}
        self.sessions.request_owned_workers_close();
        if self.state.phase==QuickAssistantPhase::Stopping{return Ok(())}
        let result=self.transition(QuickAssistantPhase::Stopping,self.state.epoch.clone(),None);
        if result.is_err(){self.state.phase=QuickAssistantPhase::Stopping;}
        result
    }
    /// Nonblocking poll; joins actual returned worker handles before the
    /// archive/temporary lease can be released. Writer failure never makes
    /// a running actor appear reaped or authorizes cleanup.
    pub fn poll_reap(&mut self)->Result<bool>{
        // Direct host users cannot discard a pending admitted turn. The
        // conversation adapter must first observe final actual output.
        ensure!(self.turn_admitted.is_none(),"Observe the actual admitted turn before reaping");
        let returned=self.sessions.owned_worker_returned(&self.state.chat_id.to_string());
        self.reap_after_observation(returned)
    }
    fn reap_after_observation(&mut self,returned_before_observation:bool)->Result<bool>{
        if self.state.phase==QuickAssistantPhase::ArchivePending{return Ok(true)}
        ensure!(self.state.phase==QuickAssistantPhase::Stopping,"Quick Assistant not stopping");
        self.sessions.request_owned_workers_close();
        // If an actual worker returns AFTER the caller's status/drain
        // sample, leave its entry intact for a stable final observation on
        // the next tick. Reap would remove its last answer and update queue.
        if self.sessions.owned_worker_count()!=0&&!returned_before_observation{return Ok(false)}
        self.sessions.reap_returned_owned_workers();
        if self.sessions.owned_worker_count()!=0{return Ok(false)}
        self.transition(QuickAssistantPhase::ArchivePending,self.state.epoch.clone(),None)?;
        Ok(true)
    }
    /// Actual reaped private source observation. The archive worker's
    /// selected path is a typed workspace-relative path, never a model
    /// supplied absolute locator. No file mutation.
    pub(crate) fn read_artifact_candidate(&self,path:&crate::study_workspace::RelativePath,max_bytes:usize)->Result<QuickArtifactCandidate>{
        ensure!(matches!(self.state.phase,QuickAssistantPhase::ArchivePending|QuickAssistantPhase::CleanupPending)
            &&self.sessions.owned_worker_count()==0&&!self.journal_fault,"Quick Assistant artifact actor not reaped");
        self.execution.dispose_basis(&self.state,self.has_temporary_root())?;
        #[cfg(target_os="linux")]{self.root.as_ref().context("No reviewed temporary root")?.read_candidate(path.as_str(),max_bytes)}
        #[cfg(not(target_os="linux"))]{let _=(path,max_bytes);anyhow::bail!("Verified Quick Assistant artifact source unavailable")}
    }
    /// Explicit owner retirement of only a selected artifact whose exact
    /// source and durable archive BLOB have both been verified. A failed
    /// move/last check leaves the private quarantine for owner inspection.
    pub fn retire_sealed_artifact(&mut self,db:&ChatCatalog,archive:&QuickChatArchiveWitness,seal:&QuickArtifactSeal,approved:bool)->Result<()>{
        ensure!(approved&&self.state.phase==QuickAssistantPhase::CleanupPending&&self.sessions.owned_worker_count()==0&&!self.journal_fault,
            "Quick Assistant artifact retirement not admitted");
        self.execution.dispose_basis(&self.state,self.has_temporary_root())?;
        ensure!(self.state.archive_revision==Some(self.verified_archive(archive)?),"Quick Assistant artifact archive changed");
        seal.verify_source(self,archive,db)?;
        #[cfg(target_os="linux")]{
            let header=seal.header();
            self.root.as_mut().context("No reviewed temporary root")?.retire_artifact(header.relative_path(),seal.source_identity(),header.byte_count(),header.sha256(),||seal.verify(db,archive))
        }
        #[cfg(not(target_os="linux"))]{anyhow::bail!("Verified Quick Assistant artifact retirement unavailable")}
    }
    /// Requires the archive adapter's actual durable typed receipt after
    /// the sole actor was joined. The current source intentionally has no
    /// general artifact persistence/temporary file deletion authority.
    pub(crate) fn finalize_archive(&mut self,proof:&QuickChatArchiveWitness)->Result<()>{
        ensure!(self.state.phase==QuickAssistantPhase::ArchivePending&&self.sessions.owned_worker_count()==0,"Quick Assistant actor not reaped");
        self.execution.dispose_basis(&self.state,self.has_temporary_root())?;
        let revision=self.verified_archive(proof)?;
        ensure!(revision>0,"Quick Assistant archive receipt missing");
        self.transition(QuickAssistantPhase::CleanupPending,self.state.epoch.clone(),Some(revision))
    }
    /// Exact revalidation of the same actual archive precedes cleanup.
    /// Only fixed owner-created, empty directory members are retired;
    /// every unknown file or directory blocks. A future committed artifact
    /// bridge must explicitly verify those bytes before admitting deletion.
    pub(crate) fn cleanup(&mut self,proof:&QuickChatArchiveWitness)->Result<bool>{
        ensure!(self.state.phase==QuickAssistantPhase::CleanupPending&&self.sessions.owned_worker_count()==0&&!self.journal_fault,"Quick Assistant cleanup not admitted");
        self.execution.dispose_basis(&self.state,self.has_temporary_root())?;
        let revision=self.verified_archive(proof)?;
        ensure!(self.state.archive_revision==Some(revision),"Quick Assistant archived revision changed");
        #[cfg(target_os="linux")]if let Some(root)=self.root.as_mut(){if !root.remove_empty_tree()?{return Ok(false)}}
        self.transition(QuickAssistantPhase::Cleaned,self.state.epoch.clone(),Some(revision))?;
        Ok(true)
    }
}
impl Drop for QuickAssistantHost{
    fn drop(&mut self){
        // Last-resort disposal cannot claim cleanup or archive completion.
        // Normal owner routes explicitly keep this host alive and poll actual
        // reap. On accidental Drop retain the worker and root in a reaper.
        if self.sessions.owned_worker_count()==0{return}
        let _=self.request_stop();
        let mut sessions=std::mem::replace(&mut self.sessions,SessionManager::new());
        #[cfg(target_os="linux")]let mut root=self.root.take();
        let prior=self.state.clone();let faulted=self.journal_fault;
        let _=std::thread::Builder::new().name("litshop-quick-assistant-reap".into()).spawn(move||{
            while sessions.owned_worker_count()!=0{
                sessions.request_owned_workers_close();sessions.reap_returned_owned_workers();
                if sessions.owned_worker_count()!=0{std::thread::sleep(Duration::from_millis(50));}
            }
            // Recovery remains archive-pending, never deletes anything.
            #[cfg(target_os="linux")]if !faulted&&prior.phase==QuickAssistantPhase::Stopping{
                if let Some(root)=root.as_mut(){let mut next=prior;next.phase=QuickAssistantPhase::ArchivePending;let _=root.append(&next);}
            }
            #[cfg(not(target_os="linux"))]let _=(prior,faulted);
        });
    }
}
/// Complete actual interactive owner lane. Keep this entity on a host worker
/// across view collapse/close. ChatCatalog is ordinary durable history, not
/// the ephemeral artifact root. Neither a modal nor a model owns this lease.
pub struct QuickAssistantConversation{
    host:QuickAssistantHost,catalog:ChatCatalog,writer:Option<QuickChatWriter>,archive:Option<QuickChatArchiveWitness>,
    guard:ResultGuard,outcome:QuickChatOutcome,archive_uncertain:bool,cleanup_attempted:bool,
    observed_turn:Option<u64>,observed_text:String,observed_gap:bool,pause_requested:Option<u64>,
}
/// Verified current durable owner transcript plus separately observed,
/// contiguous live provider text. No provider ID, tool or execution grant.
pub struct QuickAssistantTranscript{
    pub revision:u64,pub messages:Vec<(bool,String)>,pub active_response:String,pub live_incomplete:bool,
}
pub struct QuickAssistantPoll{
    pub state:QuickAssistantState,pub actual_status:Option<SessionStatus>,
    pub actual_updates:Vec<litshop_plugins::acp_sessions::SessionUpdate>,
    pub archive_uncertain:bool,pub cleanup_pending:bool,
}
impl QuickAssistantConversation{
    pub fn create(host:QuickAssistantHost,title:&str,guard:ResultGuard)->Result<Self>{
        Self::create_at(host,ChatCatalog::device()?,title,guard)
    }
    fn create_at(mut host:QuickAssistantHost,mut catalog:ChatCatalog,title:&str,guard:ResultGuard)->Result<Self>{
        ensure!(host.state.phase==QuickAssistantPhase::Created&&host.owned_worker_count()==0,"Quick Assistant already open");
        host.bind_archive_catalog(&catalog)?;
        host.sessions.set_result_guard(guard.clone())?;
        let writer=QuickChatWriter::create(&mut catalog,&host.state.chat_id.to_string(),title,&guard)?;
        Ok(Self{host,catalog,writer:Some(writer),archive:None,guard,outcome:QuickChatOutcome::Closed,archive_uncertain:false,cleanup_attempted:false,observed_turn:None,observed_text:String::new(),observed_gap:false,pause_requested:None})
    }
    pub fn state(&self)->&QuickAssistantState{self.host.state()}
    pub fn actor_status(&self)->Option<SessionStatus>{self.host.actor_status()}
    pub fn archive(&self)->Option<&QuickChatArchiveWitness>{self.archive.as_ref()}
    pub fn owned_worker_count(&self)->usize{self.host.owned_worker_count()}
    /// A local revision hint for the worker's bounded display cache. Not a
    /// disclosure or write receipt; actual bytes are checked by projection.
    pub fn transcript_revision(&self)->Result<u64>{
        ensure!(!self.archive_uncertain,"Quick Assistant archive outcome unknown");
        self.writer.as_ref().map(|w|w.header().revision).or_else(||self.archive.as_ref().map(|a|a.revision()))
            .context("Missing exact Quick Assistant archive")
    }
    pub fn observed_live_text(&self)->Result<(String,bool)>{
        ensure!(!self.archive_uncertain,"Quick Assistant archive outcome unknown");
        let live=self.observed_turn.is_some()&&self.writer.as_ref().is_some_and(|w|w.active_turn()==self.observed_turn)
            &&matches!(self.state().phase,QuickAssistantPhase::Active|QuickAssistantPhase::Stopping);
        let text=if live&&!self.observed_gap{self.guard.check_bytes(self.observed_text.as_bytes())?;self.observed_text.clone()}else{String::new()};
        Ok((text,live&&self.observed_gap))
    }
    /// Only the exact actor owner can read this held writer or its finalized
    /// witness. The UI cannot manufacture a saved user/result bubble from
    /// queue admission or raw event fragments. Recheck current disclosure.
    pub fn transcript_projection(&self)->Result<QuickAssistantTranscript>{
        ensure!(!self.archive_uncertain,"Quick Assistant archive outcome unknown");
        let row=if let Some(writer)=self.writer.as_ref(){writer.projection_record(&self.catalog)?}
            else{self.archive.as_ref().context("Missing exact Quick Assistant archive")?.projection_record(&self.catalog)?};
        ensure!(row.id==self.state().chat_id.to_string()&&row.readonly&&row.project.is_none(),"Quick Assistant transcript scope changed");
        for (_,text) in &row.body.messages{self.guard.check_bytes(text.as_bytes())?;}
        let (active_response,live_incomplete)=self.observed_live_text()?;
        Ok(QuickAssistantTranscript{revision:row.revision,messages:row.body.messages,active_response,live_incomplete})
    }
    pub fn can_send(&self)->bool{
        self.host.state.phase==QuickAssistantPhase::Active&&!self.archive_uncertain&&self.host.turn_admitted.is_none()&&self.pause_requested.is_none()
            &&self.writer.as_ref().is_some_and(|w|w.has_message_slots()&&w.active_turn().is_none())
            &&self.actor_status().is_some_and(|s|s.phase==litshop_plugins::acp_sessions::SessionPhase::Ready&&s.active_turn.is_none())
    }
    /// Owner-visible cancel capability is derived from the actual current
    /// actor/turn, not the existence of a provider brand or a button.
    pub fn can_pause(&self)->bool{
        let Some(epoch)=self.state().epoch.as_deref()else{return false};
        let Some(turn)=self.host.turn_admitted else{return false};
        self.state().phase==QuickAssistantPhase::Active&&!self.archive_uncertain&&self.pause_requested.is_none()
            &&self.writer.as_ref().is_some_and(|w|w.session_epoch()==Some(epoch)&&w.active_turn()==Some(turn))
            &&self.host.sessions.can_cancel_owned_turn(&self.state().chat_id.to_string(),epoch,turn)
    }
    /// Pause only this exact owner-reviewed turn. Do not close or create
    /// another actor here. Continuation is admitted later only after an
    /// actual cancelled/normal terminal and durable append on the same
    /// epoch with provider Ready; on failed/disconnected peer, close safely.
    pub fn pause_turn(&mut self,epoch:&str,turn:u64,approved:bool)->Result<()>{
        ensure!(approved&&self.can_pause()&&self.state().epoch.as_deref()==Some(epoch)
            &&self.host.turn_admitted==Some(turn),"Quick Assistant pause is stale or unavailable");
        self.host.sessions.cancel_owned_turn_exact(&self.state().chat_id.to_string(),epoch,turn)?;
        self.pause_requested=Some(turn);Ok(())
    }
    /// Construct an actual trusted text-only launch review. No configured
    /// or transient owner workspace is passed to an unconfined ACP actor.
    pub fn review_launch(&self,profile:&litshop_plugins::agent_profiles::AgentProfile)->Result<litshop_plugins::agent_profiles::AgentLaunchReview>{
        ensure!(self.state().phase==QuickAssistantPhase::Created&&profile.allows_role(litshop_plugins::agent_profiles::AgentRoleKind::Assistant),"Quick Assistant launch selection changed");
        self.host.execution.review_text_only(self.host.state(),self.host.has_temporary_root(),None)?;
        let mut reviewed=profile.clone();reviewed.cwd=None;
        reviewed.review()
    }
    pub fn open_reviewed(&mut self,review:litshop_plugins::agent_profiles::AgentLaunchReview,approved:bool,
        auth:impl FnOnce(&[litshop_plugins::acp::AcpAuthMethod])->Option<String>+Send+'static)->Result<()>{
        let result=self.host.open_reviewed(review,approved,auth);
        if result.is_err()&&self.state().phase!=QuickAssistantPhase::Created{self.outcome=QuickChatOutcome::Failed;}
        result
    }
    pub fn can_review_materials(&self)->bool{
        self.can_send()&&self.actor_status().is_some_and(|status|self.host.sessions.quick_material_review_ready(&self.state().chat_id.to_string(),&status))
    }
    pub fn material_review_current(&self,review:&crate::quick_assistant_materials::QuickMaterialReview)->bool{
        self.can_review_materials()&&self.actor_status().is_some_and(|status|review.current_for(self.state(),&status,&self.guard))
    }
    /// Native owner-only material review. A draft holds the exact selected
    /// source evidence; no model requested file open or attachment upload.
    pub fn prepare_material_review(&self,draft:crate::quick_assistant_materials::QuickMaterialDraft,question:&str)->Result<crate::quick_assistant_materials::QuickMaterialReview>{
        ensure!(self.can_send(),"Quick Assistant exact idle actor unavailable");
        let status=self.actor_status().context("Quick Assistant actor unavailable")?;
        ensure!(self.host.sessions.quick_material_review_ready(&self.state().chat_id.to_string(),&status),
            "Quick material review unavailable for this exact actor; initial fixed prompt fallback may need an ordinary owner turn");
        draft.prepare(self.state(),&status,question,&self.guard)
    }
    /// Consume once after native explicit review. UI must supply its actual
    /// owner/view freshness token, revoked on close or library switch. The
    /// same live ResultGuard and complete selected source proof are checked
    /// before local admission, before worker journaling, and immediately
    /// before actual ACP writer admission. No automatic replay.
    pub fn send_material_review(&mut self,review:crate::quick_assistant_materials::QuickMaterialReview,
        approved_digest:&str,approved:bool,owner_current:litshop_plugins::acp::OwnedTurnGuard)->Result<u64>{
        ensure!(approved&&owner_current()&&self.can_send(),"Explicit current Quick material owner review required");
        let status=self.actor_status().context("Quick Assistant actor unavailable")?;
        ensure!(self.host.sessions.quick_material_review_ready(&self.state().chat_id.to_string(),&status),"Quick material actor changed");
        let epoch=status.session_epoch.clone();
        let admission=std::sync::Arc::new(review.consume(self.state(),&status,approved_digest,approved,&self.guard)?);
        let wire=admission.wire().to_owned();let visible=admission.visible().to_owned();
        self.writer.as_ref().context("Missing Quick archive writer")?.preflight_user(&self.catalog,&epoch,&visible,&self.guard)?;
        let guard=self.guard.clone();
        let current:litshop_plugins::acp::OwnedTurnGuard=std::sync::Arc::new(move||
            owner_current()&&admission.check_sources_before_wire(&guard).is_ok()&&owner_current());
        let release=litshop_plugins::acp_sessions::ReviewedQuickMaterialGuard::new(&status,current)?;
        let turn=self.host.send_reviewed_material(&epoch,wire,visible.clone(),release)?;
        // The local durable owner-visible text is exactly the approved
        // selected material display, not reconstructed from a provider echo.
        if let Err(e)=self.writer.as_mut().unwrap().append_admitted_user(&mut self.catalog,&epoch,turn,&visible,&self.guard){
            self.archive_uncertain=true;self.outcome=QuickChatOutcome::Interrupted;let _=self.host.request_stop();return Err(e)
        }
        self.observed_turn=Some(turn);self.observed_text.clear();self.observed_gap=false;self.pause_requested=None;
        self.outcome=QuickChatOutcome::Interrupted;Ok(turn)
    }
    pub fn send_text(&mut self,epoch:&str,text:String,approved:bool)->Result<u64>{
        ensure!(self.can_send()&&self.writer.as_ref().is_some_and(|w|w.session_epoch()==Some(epoch)&&w.active_turn().is_none()),"Quick Assistant turn unavailable");
        ensure!(approved,"Explicit Quick Assistant send approval required");
        // Keep the editable original in the owner UI only. The exact
        // guarded API-bound user projection is the only persisted text.
        // The strict SessionManager admission reprojects under its lock and
        // refuses a changed projection; never archive different raw bytes.
        let text=self.guard.project_prompt(&text)?;
        // Check the exact current archive cursor and predictable byte/row
        // budget before contacting a provider. No admission on overflow.
        self.writer.as_ref().unwrap().preflight_user(&self.catalog,epoch,&text,&self.guard)?;
        let turn=self.host.send_reviewed_text(epoch,text.clone(),approved)?;
        if let Err(e)=self.writer.as_mut().unwrap().append_admitted_user(&mut self.catalog,epoch,turn,&text,&self.guard){
            self.archive_uncertain=true;self.outcome=QuickChatOutcome::Interrupted;let _=self.host.request_stop();return Err(e)
        }
        self.observed_turn=Some(turn);self.observed_text.clear();self.observed_gap=false;self.pause_requested=None;
        self.outcome=QuickChatOutcome::Interrupted;Ok(turn)
    }
    pub fn request_stop(&mut self)->Result<()>{
        if self.outcome!=QuickChatOutcome::Completed&&self.outcome!=QuickChatOutcome::Failed{
            self.outcome=if self.host.turn_admitted.is_some(){QuickChatOutcome::Cancelled}else{QuickChatOutcome::Closed};
        }
        self.host.request_stop()
    }
    fn fail_archive(&mut self){self.archive_uncertain=true;self.outcome=QuickChatOutcome::Interrupted;let _=self.host.request_stop();}
    /// Observe actual transport output and complete the archive before
    /// an idle successful turn. No completion-card record, automatic next
    /// prompt, task launch or silent replay is created.
    pub fn poll(&mut self)->Result<QuickAssistantPoll>{self.poll_with_final_boundary(|_|{})}
    /// The boundary callback is private; tests use it to let a real
    /// controlled worker return between observation and reaping.
    fn poll_with_final_boundary(&mut self,after_observation:impl FnOnce(&Self))->Result<QuickAssistantPoll>{
        if self.state().phase==QuickAssistantPhase::Opening&&self.host.sessions.try_observed_status(&self.state().chat_id.to_string()).is_some(){
            match self.host.bind_actual_actor(){
                Ok(epoch)=>{
                    if self.writer.as_mut().context("Quick Assistant archive writer missing")?.bind_actor(&mut self.catalog,&epoch).is_err(){self.fail_archive();}
                },
                Err(_)=>{self.fail_archive();}
            }
        }
        let local=self.state().chat_id.to_string();
        // Physically returned BEFORE observing means its Shared/last_turn
        // and queue are stable. Preserve them until the archive has consumed
        // this exact evidence. A later return in this tick is not equivalent.
        let returned_before=self.host.sessions.owned_worker_returned(&local);
        let (status,updates,returned_turn)=if returned_before{
            match self.host.sessions.observe_returned_owned_worker(&local){
                Ok(observed) if observed.status.local_id==local&&self.state().epoch.as_ref()==Some(&observed.status.session_epoch)=>
                    (Some(observed.status),observed.updates,observed.last_turn),
                // Opening was explicitly stopped before binding. There can
                // be no admitted user turn in that unbound actor.
                Ok(_) if self.state().epoch.is_none()&&self.state().phase==QuickAssistantPhase::Stopping&&self.host.turn_admitted.is_none()=>
                    (None,vec![],None),
                _=>{self.fail_archive();(None,vec![],None)}
            }
        }else{
            let status=self.actor_status();
            let updates=if self.host.owned_worker_count()==1{match self.host.drain_actual_updates(){Ok(v)=>v,Err(_)=>{self.observed_gap=true;vec![]}}}else{vec![]};
            (status,updates,None)
        };
        // The live partial prefix is made only from stamped actual ACP
        // chunks. No guessed response if a close interrupted the turn.
        if status.as_ref().is_some_and(|s|s.updates_truncated){self.observed_gap=true;}
        if let Some(turn)=self.observed_turn{
            let local=self.state().chat_id.to_string();
            for update in updates.iter().filter(|u|u.local_id==local&&u.turn==Some(turn)){
                if let litshop_plugins::acp::AcpEvent::AgentText{text}=&update.event{
                    if self.observed_text.len().checked_add(text.len()).is_some_and(|n|n<=512*1024)&&!self.observed_gap{
                        self.observed_text.push_str(text);
                    }else{self.observed_gap=true;}
                }
            }
        }
        if !self.archive_uncertain&&matches!(self.state().phase,QuickAssistantPhase::Active|QuickAssistantPhase::Stopping){
            if let Some(status)=&status{
                let terminal=self.writer.as_ref().and_then(|w|w.active_turn()).filter(|t|status.completed_turn==Some(*t)&&status.active_turn.is_none());
                if let Some(turn)=terminal{
                    let record=if returned_before{returned_turn.as_ref().filter(|t|t.turn==turn).cloned()}
                        else{self.host.actual_history().ok().and_then(|h|h.turns.into_iter().find(|t|t.turn==turn))};
                    if let Some(saved)=record{
                        let requested_pause=self.pause_requested==Some(turn);
                        let actual_cancel=matches!(saved.result.stop_reason.as_str(),"cancelled"|"cancelled_before_dispatch");
                        let outcome=if saved.result.stop_reason=="end_turn"{QuickChatOutcome::Completed}
                            else if actual_cancel&&(requested_pause||self.state().phase==QuickAssistantPhase::Stopping){QuickChatOutcome::Cancelled}
                            else{QuickChatOutcome::Interrupted};
                        let epoch=status.session_epoch.as_str();
                        match self.writer.as_mut().unwrap().complete_turn(&mut self.catalog,epoch,turn,outcome,&saved.result.text,&self.guard){
                            Ok(())=>{
                                self.outcome=outcome;self.observed_turn=None;self.observed_text.clear();self.observed_gap=false;self.pause_requested=None;
                                self.host.turn_admitted=None;
                                let reusable=!returned_before&&self.state().phase==QuickAssistantPhase::Active
                                    &&status.phase==litshop_plugins::acp_sessions::SessionPhase::Ready
                                    &&(outcome==QuickChatOutcome::Completed||requested_pause&&actual_cancel&&outcome==QuickChatOutcome::Cancelled);
                                // Exact real terminal and durable append;
                                // only the same physical Ready actor may
                                // accept the next explicit user message.
                                if !reusable{let _=self.host.request_stop();}
                            },
                            Err(_)=>self.fail_archive(),
                        }
                    }else{self.fail_archive();}
                }
                if (returned_before||matches!(status.phase,litshop_plugins::acp_sessions::SessionPhase::Failed|litshop_plugins::acp_sessions::SessionPhase::Closed))&&self.state().phase==QuickAssistantPhase::Active{
                    if self.outcome!=QuickChatOutcome::Completed{self.outcome=QuickChatOutcome::Failed;}
                    let _=self.host.request_stop();
                }
            }
        }
        after_observation(self);
        if self.state().phase==QuickAssistantPhase::Stopping{
            // Close may race a final answer. Keep a newly returned entry
            // for the next stable sample; then join even after archive fault.
            if let Err(_)=self.host.reap_after_observation(returned_before){self.archive_uncertain=true;}
        }
        if self.state().phase==QuickAssistantPhase::ArchivePending&&!self.archive_uncertain{
            // A physically joined interrupted worker may have emitted a
            // visible partial response without a terminal SavedTurn.
            // Retain only the contiguous bounded observed text, with an
            // actual interrupted/cancelled outcome, not a claimed success.
            let incomplete_prefix=self.observed_gap&&self.writer.as_ref().is_some_and(|w|w.active_turn().is_some());
            if !self.observed_text.is_empty(){
                if let Some(writer)=self.writer.as_mut(){
                    if let Some(turn)=writer.active_turn().filter(|t|Some(*t)==self.observed_turn){
                        if let Some(epoch)=self.host.state.epoch.as_deref(){
                            let outcome=if self.outcome==QuickChatOutcome::Cancelled{self.outcome}else{QuickChatOutcome::Interrupted};
                            if writer.complete_turn(&mut self.catalog,epoch,turn,outcome,&self.observed_text,&self.guard).is_err(){self.archive_uncertain=true;}else{self.outcome=outcome;}
                        }
                    }
                }
            }
            // A gap with no exact terminal cannot establish full history.
            // Keep any already observed contiguous text, but never issue a
            // finalized cleanup witness or destroy unarchived output.
            self.archive_uncertain|=incomplete_prefix;
            if self.archive_uncertain{return Ok(QuickAssistantPoll{state:self.state().clone(),actual_status:None,actual_updates:updates,archive_uncertain:true,cleanup_pending:false})}
            if let Some(writer)=self.writer.take(){
                match writer.finish(&mut self.catalog,self.outcome){
                    Ok(witness)=>{
                        self.archive=Some(witness);
                        if self.host.finalize_archive(self.archive.as_ref().unwrap()).is_err(){self.archive_uncertain=true;}
                    },
                    Err(_)=>{self.archive_uncertain=true;}
                }
            }
        }
        if self.state().phase==QuickAssistantPhase::CleanupPending&&!self.cleanup_attempted&&!self.archive_uncertain{
            self.cleanup_attempted=true;
            // Unknown files or archive/source errors remain pending: no auto
            // retry, no deletion of unclassified outputs.
            if let Some(proof)=&self.archive{let _=self.host.cleanup(proof);}
        }
        Ok(QuickAssistantPoll{state:self.state().clone(),actual_status:if self.host.owned_worker_count()==0{None}else{status},actual_updates:updates,archive_uncertain:self.archive_uncertain||self.host.cleanup_uncertain(),
            cleanup_pending:self.state().phase==QuickAssistantPhase::CleanupPending})
    }
    /// Explicit owner action after inspecting a pending cleanup. Rechecks
    /// actual finalized archive and exact held private directory identities.
    pub fn retry_cleanup(&mut self,approved:bool)->Result<bool>{
        ensure!(approved&&!self.archive_uncertain,"Quick Assistant cleanup not approved");
        self.host.cleanup(self.archive.as_ref().context("Missing finalized Quick Assistant archive")?)
    }
    pub fn prepare_artifact(&self,path:&crate::study_workspace::RelativePath)->Result<QuickArtifactReview>{
        self.host.prepare_artifact_seal(self.archive.as_ref().context("Missing finalized Quick Assistant archive")?,path,&self.guard)
    }
    pub fn approve_artifact(&mut self,review:QuickArtifactReview,approved:bool)->Result<QuickArtifactSeal>{
        self.host.approve_artifact_seal(&mut self.catalog,self.archive.as_ref().context("Missing finalized Quick Assistant archive")?,review,approved,&self.guard)
    }
    pub fn retire_artifact(&mut self,seal:&QuickArtifactSeal,approved:bool)->Result<()>{
        self.host.retire_sealed_artifact(&self.catalog,self.archive.as_ref().context("Missing finalized Quick Assistant archive")?,seal,approved)
    }
    pub(crate) fn artifact_host(&self)->&QuickAssistantHost{&self.host}
    pub(crate) fn artifact_catalog(&mut self)->&mut ChatCatalog{&mut self.catalog}
}
/// Read-only crash/restart inspection. No PID guess, archive replay, root
/// recreation or automatic deletion. Unknown/truncated journal is an error,
/// not evidence of success. UI should surface unresolved cleanup.
pub fn inspect_pending_quick_assistants()->Result<Vec<QuickAssistantState>>{
    #[cfg(target_os="linux")]{crate::quick_assistant_private_root::inspect_pending(&device_base()?)}
    #[cfg(not(target_os="linux"))]{Ok(vec![])}
}
pub fn inspect_quick_assistant(lease_id:Uuid)->Result<QuickAssistantState>{
    #[cfg(target_os="linux")]{crate::quick_assistant_private_root::inspect(&device_base()?,lease_id)}
    #[cfg(not(target_os="linux"))]{let _=lease_id;anyhow::bail!("Private Quick Assistant journal unavailable")}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn one_use_phase_rejects_replay_and_unsettled_cleanup(){
        let mut created=QuickAssistantState::new(Uuid::new_v4());
        let mut next=created.clone();next.phase=QuickAssistantPhase::Cleaned;next.archive_revision=Some(1);
        assert!(!next.follows(&created));
        next=created.clone();next.phase=QuickAssistantPhase::Stopping;
        assert!(next.follows(&created));
        created=next.clone();next.phase=QuickAssistantPhase::ArchivePending;assert!(next.follows(&created));
        created=next.clone();next.phase=QuickAssistantPhase::CleanupPending;next.archive_revision=Some(2);assert!(next.follows(&created));
        created=next.clone();next.phase=QuickAssistantPhase::Cleaned;assert!(next.follows(&created));
        assert!(!created.follows(&next));
        assert!(!execution_available()&&!network_tool_available());
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="controlled local Python ACP, isolated XDG_CONFIG_HOME/TMPDIR; no external provider"]
    fn actual_quick_material_review_sends_only_selected_and_denies_after_journal_source_drift()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt,sync::{Arc,atomic::{AtomicBool,Ordering}},time::Instant,thread};
        use litshop_core::{Library,editable_text::EditableTextSource};
        use litshop_plugins::turn_transcript::TurnTranscriptStore;
        use litshop_publication::text_encoding::TextEncoding;
        use crate::quick_assistant_materials::QuickMaterialDraft;
        let tmp=tempfile::tempdir()?;let root=tmp.path().canonicalize()?;
        let library_root=root.join("library");let mut library=Library::open(&library_root)?;
        let unit=library.create("Selected paper")?;
        let doc="UNSELECTED_BEFORE\nSelected result 中文\nUNSELECTED_AFTER";
        let file=root.join("not-sent-managed.txt");fs::write(&file,doc)?;library.add_attachment(&unit,&file)?;
        let manifest=library.load(&unit)?;let attachment=manifest.attachments[0].clone();
        let start=doc.find("Selected result").unwrap();let quote="Selected result 中文";
        let guard=ResultGuard::default();
        let db_path=root.join("quick.sqlite3");let chat=Uuid::new_v4();
        let host=QuickAssistantHost::text_only(chat,true)?;
        let mut quick=QuickAssistantConversation::create_at(host,ChatCatalog::open(&db_path)?,"Materials fixture",guard.clone())?;
        let exe=root.join("quick-material-peer");
        fs::write(&exe,include_str!("../tests/fixtures/quick_assistant_material_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=litshop_plugins::agent_profiles::AgentProfile::new("Controlled material fixture".into(),exe)?;
        profile.timeout_seconds=10;
        let launch=quick.review_launch(&profile)?;quick.open_reviewed(launch,true,|_|None)?;
        let wait_ready=|quick:&mut QuickAssistantConversation,stage:&str|->Result<()>{
            let deadline=Instant::now()+Duration::from_secs(16);
            while !quick.can_send(){
                ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Actual Quick material Ready timeout: {stage}");
                quick.poll()?;thread::sleep(Duration::from_millis(10));
            }Ok(())
        };
        wait_ready(&mut quick,"initial actual peer")?;
        let epoch=quick.state().epoch.clone().unwrap();
        let mut denied=QuickMaterialDraft::new(&library_root)?;denied.add_literature(&unit,manifest.revision,&guard)?;
        let denied=quick.prepare_material_review(denied,"Unapproved review")?;
        assert!(quick.send_material_review(denied,"wrong digest",true,Arc::new(||true)).is_err());
        assert!(quick.can_send()&&!root.join("material-prompted").exists());
        let mut draft=QuickMaterialDraft::new(&library_root)?;
        draft.add_literature(&unit,manifest.revision,&guard)?;
        draft.add_managed_excerpt(&unit,manifest.revision,&attachment.id,attachment.version,&attachment.sha256,start..start+quote.len(),quote,&guard)?;
        let review=quick.prepare_material_review(draft,"Explain selected evidence")?;
        let visible=review.visible().to_owned();let digest=review.review_sha256().to_owned();
        assert!(!review.wire().contains("UNSELECTED_")&&!review.wire().contains(root.to_str().unwrap()));
        assert_eq!(quick.send_material_review(review,&digest,true,Arc::new(||true))?,1);
        wait_ready(&mut quick,"selected exact source terminal")?;
        let row=quick.transcript_projection()?;assert_eq!(row.messages,vec![(true,visible.clone()),(false,"Material answer".into())]);
        assert_eq!(quick.state().epoch.as_deref(),Some(epoch.as_str()));
        let saved=quick.host.actual_history()?;
        assert_eq!(saved.turns.last().map(|t|t.user_text.as_str()),Some(visible.as_str()));
        assert_eq!(fs::read_to_string(root.join("material-prompted"))?,"1\n");
        // Stale source after owner review cannot even claim another turn.
        let mut draft=QuickMaterialDraft::new(&library_root)?;draft.add_literature(&unit,manifest.revision,&guard)?;
        let review=quick.prepare_material_review(draft,"Stale metadata")?;let digest=review.review_sha256().to_owned();
        library.set_title(&unit,"Changed title")?;
        assert!(quick.send_material_review(review,&digest,true,Arc::new(||true)).is_err());
        assert!(quick.can_send());assert_eq!(quick.owned_worker_count(),1);
        // Deterministic late mutation: the synthetic owner callback waits
        // for the REAL immutable turn #2 local journal start, which only
        // exists after the pre-journal guard has passed. This is a fixture
        // source mutation, not a policy inferred from callback call count.
        let file=root.join("not-sent-local.txt");let text="outside prefix\nOwner selected line\noutside suffix";
        fs::write(&file,text)?;let source=Arc::new(EditableTextSource::open(&file,&library_root)?);
        let quote="Owner selected line";let start=text.find(quote).unwrap();
        let mut draft=QuickMaterialDraft::new(&library_root)?;
        draft.add_local_excerpt(source,TextEncoding::Utf8,start..start+quote.len(),quote,&guard)?;
        let review=quick.prepare_material_review(draft,"Late source drift")?;
        let digest=review.review_sha256().to_owned();let expected_display=review.visible().to_owned();
        let proof=Arc::new(AtomicBool::new(false));let flag=proof.clone();let actor=chat.to_string();let actual_epoch=epoch.clone();
        let current:litshop_plugins::acp::OwnedTurnGuard=Arc::new(move||{
            if !flag.load(Ordering::Acquire)&&TurnTranscriptStore::default_device().and_then(|store|store.read(&actual_epoch,2)).is_ok_and(|record|
                record.start.local_id==actor&&record.start.user_text==expected_display&&record.terminal.is_none()){
                if fs::write(&file,"outside changed\nOwner selected line\noutside suffix").is_err(){return false;}
                flag.store(true,Ordering::Release);
            }
            true
        });
        assert_eq!(quick.send_material_review(review,&digest,true,current)?,2);
        let deadline=Instant::now()+Duration::from_secs(16);
        while quick.owned_worker_count()!=0{
            ensure!(Instant::now()<deadline,"Late material guard did not retire actual worker");
            quick.poll()?;thread::sleep(Duration::from_millis(10));
        }
        assert!(proof.load(Ordering::Acquire),"Actual journal boundary did not trigger source drift");
        assert!(!quick.can_send());
        assert_eq!(fs::read_to_string(root.join("material-prompted"))?,"1\n","Stale material reached provider");
        let row=ChatCatalog::open_readonly(&db_path)?.get(&chat.to_string())?.context("Missing Quick history")?;
        assert!(row.body.messages.iter().any(|(human,text)|!*human&&text=="Material answer"));
        assert_eq!(row.body.messages.iter().filter(|(human,_)|!*human).count(),1,"No fabricated result for refused material");
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="controlled local Python ACP, isolated XDG_CONFIG_HOME/TMPDIR; not a provider sandbox attestation"]
    fn actual_quick_pause_reuses_ready_actor_and_close_race_retains_stable_final_answer()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt,sync::Arc,time::Instant,thread};
        use litshop_plugins::{acp::AcpEvent,agent_profiles::AgentProfile};
        let tmp=tempfile::tempdir()?;let id=Uuid::new_v4();
        let db_path=tmp.path().join("chat.sqlite3");
        let db=ChatCatalog::open(&db_path)?;
        let guard=ResultGuard::default();
        // Unknown matcher lookbehind intentionally defers every text chunk
        // until the exact terminal. No early streamed copy to rescue an
        // incorrectly discarded last_turn during the close race.
        guard.replace_matcher_and_projector(Arc::new(|bytes|bytes==b"owner raw fixture"),Arc::new(|text,_|Some(
            if text=="owner raw fixture"{"pause request".into()}else{text.to_owned()})));
        assert_eq!(guard.project_prompt("owner raw fixture")?,"pause request");
        let host=QuickAssistantHost::text_only(id,true)?;
        let mut quick=QuickAssistantConversation::create_at(host,db,"Quick fixture",guard)?;
        let exe=tmp.path().join("quick-pause-peer");
        fs::write(&exe,include_str!("../tests/fixtures/quick_assistant_pause_reap_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=AgentProfile::new("Controlled pause fixture".into(),exe)?;profile.timeout_seconds=10;
        let review=quick.review_launch(&profile)?;assert!(review.cwd().is_none());
        quick.open_reviewed(review,true,|_|None)?;
        let deadline=Instant::now()+Duration::from_secs(16);
        while !quick.can_send(){ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Quick startup failed");quick.poll()?;thread::sleep(Duration::from_millis(5));}
        let epoch=quick.state().epoch.clone().unwrap();
        let wait_gate=|q:&mut QuickAssistantConversation,turn:u64|->Result<()>{
            let deadline=Instant::now()+Duration::from_secs(10);let title=format!("gate {turn}");
            loop{
                ensure!(Instant::now()<deadline&&!q.archive_uncertain,"Controlled quick gate missing");
                let polled=q.poll()?;
                if polled.actual_updates.iter().any(|u|u.turn==Some(turn)&&matches!(&u.event,AcpEvent::Notice{title:t,..} if t==&title)){break;}
                thread::sleep(Duration::from_millis(5));
            }Ok(())
        };
        let first=quick.send_text(&epoch,"owner raw fixture".into(),true)?;assert_eq!(first,1);
        wait_gate(&mut quick,first)?;assert!(quick.can_pause());assert!(quick.observed_text.is_empty());
        assert!(quick.pause_turn(&Uuid::new_v4().to_string(),first,true).is_err());
        assert!(quick.pause_turn(&epoch,first+1,true).is_err());
        quick.pause_turn(&epoch,first,true)?;assert!(!quick.can_pause()&&!quick.can_send());
        let deadline=Instant::now()+Duration::from_secs(10);
        while !quick.can_send(){ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Actual cancelled turn not reusable");quick.poll()?;thread::sleep(Duration::from_millis(5));}
        assert_eq!(quick.state().epoch.as_deref(),Some(epoch.as_str()));assert_eq!(quick.owned_worker_count(),1);
        assert!(quick.pause_turn(&epoch,first,true).is_err());
        let second=quick.send_text(&epoch,"next request".into(),true)?;assert_eq!(second,2);
        let deadline=Instant::now()+Duration::from_secs(10);
        while !quick.can_send(){ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Actual next turn failed");quick.poll()?;thread::sleep(Duration::from_millis(5));}
        assert_eq!(quick.state().epoch.as_deref(),Some(epoch.as_str()));assert_eq!(quick.owned_worker_count(),1);
        let third=quick.send_text(&epoch,"close race request".into(),true)?;assert_eq!(third,3);
        wait_gate(&mut quick,third)?;assert!(quick.observed_text.is_empty());
        quick.request_stop()?;
        // Provider completion is deliberately blocked on the marker until
        // AFTER this poll observes the still-live worker. The exact final
        // answer is released only during the boundary callback.
        let polled=quick.poll_with_final_boundary(|q|{
            fs::write(tmp.path().join("release-final"),b"release").unwrap();
            let deadline=Instant::now()+Duration::from_secs(10);
            while !q.host.sessions.owned_worker_returned(&q.state().chat_id.to_string()){
                assert!(Instant::now()<deadline,"Controlled worker did not return");thread::sleep(Duration::from_millis(5));
            }
        })?;
        assert_eq!(polled.state.phase,QuickAssistantPhase::Stopping);
        assert_eq!(quick.owned_worker_count(),1,"Newly-returned entry must survive first poll");
        let deadline=Instant::now()+Duration::from_secs(10);
        while quick.state().phase!=QuickAssistantPhase::Cleaned{
            ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Stable final archive failed");quick.poll()?;thread::sleep(Duration::from_millis(5));
        }
        let receipt=quick.archive().context("Missing finalized transcript")?;receipt.verify_persisted()?;
        assert_eq!(receipt.message_count(),6);
        let row=ChatCatalog::open_readonly(&db_path)?.get(&id.to_string())?.unwrap();
        assert_eq!(row.body.messages,vec![(true,"pause request".into()),(false,"Deferred pause answer".into()),
            (true,"next request".into()),(false,"Normal answer".into()),
            (true,"close race request".into()),(false,"Deferred final answer".into())]);
        assert_eq!(fs::read_to_string(tmp.path().join("spawned"))?,"1\n");
        assert_eq!(fs::read_to_string(tmp.path().join("prompted"))?,"1\n2\n3\n");
        Ok(())
    }
    #[cfg(target_os="linux")]
    #[test]
    #[ignore="controlled local Python ACP, isolated XDG_CONFIG_HOME/TMPDIR; not a provider sandbox attestation"]
    fn actual_quick_assistant_two_turns_same_actor_explicit_stop_archive_and_cleanup()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt,time::Instant,thread};
        use litshop_plugins::agent_profiles::AgentProfile;
        let tmp=tempfile::tempdir()?;
        let id=Uuid::new_v4();
        let host=QuickAssistantHost::text_only(id,true)?;
        assert!(!host.has_temporary_root());
        let db_path=tmp.path().join("chat.sqlite3");let db=ChatCatalog::open(&db_path)?;
        let mut quick=QuickAssistantConversation::create_at(host,db,"Quick fixture",ResultGuard::default())?;
        let exe=tmp.path().join("quick-peer");
        fs::write(&exe,include_str!("../tests/fixtures/quick_assistant_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=AgentProfile::new("Controlled quick fixture".into(),exe)?;
        profile.timeout_seconds=10;
        let review=quick.review_launch(&profile)?;
        assert_eq!(review.cwd(),None);
        quick.open_reviewed(review,true,|_|None)?;
        let deadline=Instant::now()+Duration::from_secs(16);
        while !quick.can_send(){
            ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Quick Assistant fixture startup failed");
            quick.poll()?;thread::sleep(Duration::from_millis(10));
        }
        let epoch=quick.state().epoch.clone().unwrap();
        // The actual trusted text actor has no owner transient artifact root.
        let path=crate::study_workspace::RelativePath::new("tmp/owner-candidate")?;
        assert!(quick.artifact_host().read_artifact_candidate(&path,1024).is_err());
        for index in 1..=2{
            let text=format!("quick fixture {index}");
            let turn=quick.send_text(&epoch,text.clone(),true)?;
            assert_eq!(turn,index);
            let admitted=quick.transcript_projection()?;
            assert_eq!(admitted.messages.len(),index as usize*2-1);
            assert_eq!(admitted.messages.last(),Some(&(true,text)));
            assert!(quick.send_text(&epoch,"No second outstanding turn".into(),true).is_err());
            let deadline=Instant::now()+Duration::from_secs(16);
            while !quick.can_send(){
                ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Quick Assistant fixture terminal failed");
                quick.poll()?;thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(quick.state().epoch.as_deref(),Some(epoch.as_str()));
            assert_eq!(quick.owned_worker_count(),1);
            let done=quick.transcript_projection()?;
            assert_eq!(done.messages.len(),index as usize*2);
            assert_eq!(done.messages.last(),Some(&(false,format!("answer {index}"))));
            assert!(done.active_response.is_empty()&&!done.live_incomplete);
        }
        quick.request_stop()?;
        let deadline=Instant::now()+Duration::from_secs(16);
        while quick.state().phase!=QuickAssistantPhase::Cleaned{
            ensure!(Instant::now()<deadline&&!quick.archive_uncertain,"Quick Assistant fixture reap/archive failed");
            quick.poll()?;thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(quick.owned_worker_count(),0);
        let witness=quick.archive().unwrap();witness.verify_persisted()?;
        assert_eq!(witness.chat_id(),id.to_string());assert_eq!(witness.message_count(),4);
        let projected=quick.transcript_projection()?;
        assert_eq!(projected.revision,witness.revision());assert_eq!(projected.messages.len(),4);
        assert!(projected.active_response.is_empty());
        assert!(quick.prepare_artifact(&path).is_err());
        let db=ChatCatalog::open_readonly(&db_path)?;
        let row=db.get(&id.to_string())?.unwrap();assert!(row.readonly);assert_eq!(row.body.messages,vec![(true,"quick fixture 1".into()),(false,"answer 1".into()),(true,"quick fixture 2".into()),(false,"answer 2".into())]);
        assert_eq!(fs::read_to_string(tmp.path().join("spawned"))?,"1\n");
        assert_eq!(fs::read_to_string(tmp.path().join("prompted"))?,"1\n2\n");
        Ok(())
    }

    #[cfg(target_os="linux")]
    #[test]
    #[ignore="actual Linux private filesystem and isolated catalog; peer must never spawn"]
    fn actual_quick_assistant_root_refuses_uncontained_launch_and_retires_only_owner_sealed_file()->Result<()>{
        use std::{fs,os::unix::fs::PermissionsExt};
        use litshop_plugins::agent_profiles::AgentProfile;
        let tmp=tempfile::tempdir()?;
        let device=tmp.path().join("device");fs::create_dir(&device)?;
        let library=tmp.path().join("library");let research=tmp.path().join("studies");
        fs::create_dir(&library)?;fs::create_dir(&research)?;
        fs::write(library.join("canary"),b"library")?;fs::write(research.join("canary"),b"research")?;
        let base=device.join("quick-assistant-transient");
        let id=Uuid::new_v4();
        let host=QuickAssistantReview::prepare_at(id,&base,&library,&research)?.approve(true)?;
        let workspace=host.temporary_workspace().unwrap().to_owned();
        let journal_id=host.state().lease_id;
        let db_path=tmp.path().join("chat.sqlite3");let db=ChatCatalog::open(&db_path)?;
        let mut quick=QuickAssistantConversation::create_at(host,db,"Quick root fixture",ResultGuard::default())?;
        let exe=tmp.path().join("quick-peer");
        fs::write(&exe,include_str!("../tests/fixtures/quick_assistant_peer.py"))?;
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700))?;
        let mut profile=AgentProfile::new("Controlled quick fixture".into(),exe)?;
        profile.timeout_seconds=10;
        assert!(quick.review_launch(&profile).is_err());
        // Attempt to bypass the normal preview using a real reviewed
        // external process with the exact owner/private CWD. Host gate
        // must still deny before Opening and any worker creation.
        profile.cwd=Some(workspace.clone());
        let bypass=profile.review()?;
        assert_eq!(bypass.cwd(),Some(workspace.as_path()));
        assert!(quick.open_reviewed(bypass,true,|_|None).is_err());
        assert!(!tmp.path().join("spawned").exists());
        assert_eq!(quick.owned_worker_count(),0);
        assert_eq!(quick.state().phase,QuickAssistantPhase::Created);
        assert_eq!(crate::quick_assistant_private_root::inspect(&base,journal_id)?.phase,QuickAssistantPhase::Created);
        // Owner-created bytes only. No execution or provider-produced file.
        fs::write(workspace.join("tmp/owner-candidate"),b"selected artifact")?;
        let path=crate::study_workspace::RelativePath::new("tmp/owner-candidate")?;
        assert!(quick.artifact_host().read_artifact_candidate(&path,1024).is_err());
        quick.request_stop()?;
        quick.poll()?;
        assert_eq!(quick.state().phase,QuickAssistantPhase::CleanupPending);
        assert_eq!(quick.owned_worker_count(),0);
        let witness=quick.archive().unwrap();witness.verify_persisted()?;
        assert_eq!(witness.chat_id(),id.to_string());assert_eq!(witness.message_count(),0);
        assert_eq!(witness.session_epoch(),None);
        assert!(!quick.retry_cleanup(true)?);
        let review=quick.prepare_artifact(&path)?;
        let seal=quick.approve_artifact(review,true)?;
        let retained=seal.header().clone();
        assert!(quick.retire_artifact(&seal,false).is_err());
        assert!(workspace.join("tmp/owner-candidate").exists());
        quick.retire_artifact(&seal,true)?;
        assert!(quick.retry_cleanup(true)?);
        assert_eq!(quick.state().phase,QuickAssistantPhase::Cleaned);assert!(!workspace.exists());
        assert_eq!(crate::quick_assistant_private_root::inspect(&base,journal_id)?.phase,QuickAssistantPhase::Cleaned);
        let db=ChatCatalog::open_readonly(&db_path)?;
        assert_eq!(db.read_quick_artifact(&retained)?,b"selected artifact");
        assert!(!tmp.path().join("spawned").exists());
        assert_eq!(fs::read(library.join("canary"))?,b"library");assert_eq!(fs::read(research.join("canary"))?,b"research");
        Ok(())
    }

}
