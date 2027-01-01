//! Owner-only temporary Quick Assistant lifecycle. The conversation lives in
//! the ordinary ChatCatalog; the temporary lease owns no research workspace,
//! literature data, execution grant, or authority to contact a provider.
use anyhow::{ensure,Context,Result};
use litshop_plugins::acp_sessions::{SessionManager,SessionStatus};
use serde::{Serialize,Deserialize};
use std::{path::{Path,PathBuf},time::Duration};
use uuid::Uuid;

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
pub fn execution_available()->bool{false}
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
    fn prepare_at(chat_id:Uuid,base:&Path,library:&Path,research_base:&Path)->Result<Self>{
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
/// Host/archive bridge: implement only with a concrete finalized ordinary
/// QuickChatArchiveWitness and its exact ChatCatalog verification. No
/// model/RPC bytes, arbitrary callback, success boolean or disk path can
/// serve as a proof. This is crate-private; the actual writer owns the port.
pub(crate) trait VerifiedQuickArchive{
    fn verify_finalized(&self,chat:Uuid,epoch:Option<&str>)->Result<u64>;
}
/// Sole owner of one actual SessionManager and the private temporary root.
/// Ordinary panel hide/show does not drop this owner. After Stop, keep it in
/// a background owner/reaper until phase is ArchivePending/CleanupPending.
/// No public generic send or tool approval entry point.
pub struct QuickAssistantHost{
    state:QuickAssistantState,sessions:SessionManager,journal_fault:bool,turn_admitted:Option<u64>,
    #[cfg(target_os="linux")] root:Option<crate::quick_assistant_private_root::PrivateRoot>,
}
impl QuickAssistantHost{
    #[cfg(target_os="linux")]
    fn new(state:QuickAssistantState,root:Option<crate::quick_assistant_private_root::PrivateRoot>)->Self{
        Self{state,sessions:SessionManager::new(),journal_fault:false,turn_admitted:None,root}
    }
    /// Explicit text-only mode when no confirmed temporary root is needed.
    /// Does not confer a CWD, filesystem, execution or network grant.
    pub fn text_only(chat_id:Uuid,approved:bool)->Result<Self>{
        ensure!(approved&&chat_id.get_version_num()==4,"Quick Assistant conversation not approved");
        let state=QuickAssistantState::new(chat_id);
        Ok(Self{state,sessions:SessionManager::new(),journal_fault:false,turn_admitted:None,#[cfg(target_os="linux")]root:None})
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
        ensure!(approved&&review.cwd()==self.temporary_workspace()&&review.profile().allows_role(litshop_plugins::agent_profiles::AgentRoleKind::Assistant),"Exact Quick Assistant launch review required");
        #[cfg(target_os="linux")]if let Some(root)=&self.root{root.verify_current()?;}
        let choices=review.profile().config_choices.iter().map(|c|c.acp()).collect();
        let setup=litshop_plugins::acp::AcpSessionSetup::new(None,Some("You are a temporary assistant. Answer the owner's request using the supplied text. No tools, file operations, code execution or task delegation are authorized. Distinguish actual evidence from uncertainty. Do not invent results. Respond in the owner's language.".into()))?;
        let id=self.state.chat_id.to_string();
        let opened=self.begin_session()?.open_new_with_setup(id,review,choices,setup,true,auth);
        if let Err(e)=opened{let _=self.request_stop();return Err(e)}
        Ok(())
    }
    /// Record opening before a reviewed actual provider contact. Private to
    /// this module; the caller cannot inject a different session setup.
    fn begin_session(&mut self)->Result<&mut SessionManager>{
        ensure!(self.state.phase==QuickAssistantPhase::Created&&self.sessions.owned_worker_count()==0,"Quick Assistant already opened");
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
    /// Exact explicit single turn. The existing ACP owner admission receipt
    /// is a mailbox receipt, not final provider completion. The archive
    /// adapter must durably retain the corresponding user text and stop on
    /// any save uncertainty; no automatic retry or next turn is granted.
    pub(crate) fn send_reviewed_text(&mut self,epoch:&str,text:String,approved:bool)->Result<u64>{
        ensure!(self.state.epoch.as_deref()==Some(epoch)&&approved&&self.turn_admitted.is_none(),"Quick Assistant requires one exact reviewed turn");
        let id=self.state.chat_id.to_string();
        let sent=self.active_session()?.send(&id,text,true);
        match sent{Ok(turn)=>{self.turn_admitted=Some(turn);Ok(turn)},Err(e)=>{let _=self.request_stop();Err(e)}}
    }
    /// Call after the archive adapter has captured the actual terminal
    /// event/history. A completed physical turn never admits another send.
    pub(crate) fn close_after_observed_turn(&mut self)->Result<bool>{
        let Some(turn)=self.turn_admitted else{return Ok(false)};
        let Some(status)=self.actor_status()else{return Ok(false)};
        if status.completed_turn==Some(turn)||matches!(status.phase,litshop_plugins::acp_sessions::SessionPhase::Failed|litshop_plugins::acp_sessions::SessionPhase::Closed){self.request_stop()?;return Ok(true)}
        Ok(false)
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
        if self.state.phase==QuickAssistantPhase::ArchivePending{return Ok(true)}
        ensure!(self.state.phase==QuickAssistantPhase::Stopping,"Quick Assistant not stopping");
        self.sessions.request_owned_workers_close();
        self.sessions.reap_returned_owned_workers();
        if self.sessions.owned_worker_count()!=0{return Ok(false)}
        self.transition(QuickAssistantPhase::ArchivePending,self.state.epoch.clone(),None)?;
        Ok(true)
    }
    /// Requires the archive adapter's actual durable typed receipt after
    /// the sole actor was joined. The current source intentionally has no
    /// general artifact persistence/temporary file deletion authority.
    pub(crate) fn finalize_archive(&mut self,proof:&impl VerifiedQuickArchive)->Result<()>{
        ensure!(self.state.phase==QuickAssistantPhase::ArchivePending&&self.sessions.owned_worker_count()==0,"Quick Assistant actor not reaped");
        let revision=proof.verify_finalized(self.state.chat_id,self.state.epoch.as_deref())?;
        ensure!(revision>0,"Quick Assistant archive receipt missing");
        self.transition(QuickAssistantPhase::CleanupPending,self.state.epoch.clone(),Some(revision))
    }
    /// Exact revalidation of the same actual archive precedes cleanup.
    /// Only fixed owner-created, empty directory members are retired;
    /// every unknown file or directory blocks. A future committed artifact
    /// bridge must explicitly verify those bytes before admitting deletion.
    pub(crate) fn cleanup(&mut self,proof:&impl VerifiedQuickArchive)->Result<bool>{
        ensure!(self.state.phase==QuickAssistantPhase::CleanupPending&&self.sessions.owned_worker_count()==0&&!self.journal_fault,"Quick Assistant cleanup not admitted");
        let revision=proof.verify_finalized(self.state.chat_id,self.state.epoch.as_deref())?;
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
/// Read-only crash/restart inspection. No PID guess, archive replay, root
/// recreation or automatic deletion. Unknown/truncated journal is an error,
/// not evidence of success. UI should surface unresolved cleanup.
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
}
