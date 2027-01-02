//! Owner-native port for ordinary ACP conversations. Not an RPC/HTTP route:
//! trusted native hosts must present the exact launch review to the owner and
//! explicitly approve each action. A browser capability flag or token cannot
//! construct authority. This is trusted-process ACP, NOT OS containment.

use crate::roots::RootBinding;
use anyhow::{ensure, Context, Result};
use litshop_plugins::{
    acp::{AcpAuthMethod, AcpEvent, AcpSessionSetup},
    acp_sessions::{SessionManager, SessionPhase},
    agent_profiles::{default_registry_path, AgentLaunchReview, AgentRegistry, ProfileChoice, ProfileUseLease},
    approval_policy::WorkspaceAccessPolicy,
    execution_result_guard::ResultGuard,
};
use litshop_research::agent_chat_catalog::{
    ChatCatalog, ChatHeader, ChatPresence, MAX_CHAT_MESSAGE_BYTES, MAX_CHAT_RECORD_BYTES,
    MAX_CHAT_RECORD_MESSAGES, MAX_CHAT_TITLE_BYTES,
};
use std::{
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};
use uuid::Uuid;

const DB: &str = "research-chats.sqlite3";
const MAX_PROMPT: usize = 512 * 1024; // same existing SessionManager prompt ceiling
const MAX_PREVIEW: usize = 64 * 1024;

#[derive(Clone)]
struct OwnerRoots {
    config: RootBinding,
    library: RootBinding,
    registry: PathBuf,
}
impl OwnerRoots {
    fn verify(&self) -> Result<()> {
        self.config.verify()?;
        self.library.verify_projection()?;
        ensure!(default_registry_path()? == self.registry, "Agent configuration root changed");
        for name in [DB, "research-chats.sqlite3-wal", "research-chats.sqlite3-shm",
            "research-chats.sqlite3-journal", "agent-profiles.json", "agent-profiles.json.lock",
            "network-routes.json"] {
            self.config.verify_optional_plain_file(name)?;
        }
        Ok(())
    }
    fn catalog(&self, writable: bool) -> Result<ChatCatalog> {
        self.verify()?;
        let path = self.config.path().join(DB);
        ensure!(path.is_file(), "Existing ordinary conversation catalog required");
        if writable { ChatCatalog::open(&path) } else { ChatCatalog::open_readonly(&path) }
    }
    fn workspace_is_current(&self, chat: &str, workspace: &RootBinding) -> bool {
        (|| -> Result<()> {
            workspace.verify()?;
            let db = self.catalog(false)?;
            ensure!(db.independent_workspace(chat)? == workspace.path(), "Ordinary workspace changed");
            Ok(())
        })().is_ok()
    }
}

/// Exact native owner-only review, never serialized. Its program/path, hashes,
/// environment *reference names*, saved config choices and network route are
/// available to the trusted confirmation UI, not a browser or model.
pub struct IndependentLaunchReview {
    owner: Uuid,
    id: Uuid,
    header: ChatHeader,
    workspace: RootBinding,
    launch: AgentLaunchReview,
}
impl IndependentLaunchReview {
    pub fn chat(&self) -> &ChatHeader { &self.header }
    pub fn workspace(&self) -> &Path { self.workspace.path() }
    pub fn launch(&self) -> &AgentLaunchReview { &self.launch }
    /// An ACP peer may use its own abilities under explicit trusted-process
    /// consent; host tools are absent and this port promises no OS sandbox.
    pub const fn os_contained(&self) -> bool { false }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerAgentPhase { Disconnected, Opening, Ready, Running, Closing, Closed, Failed }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnerAgentOutcome { None, Completed, Cancelled, CancelledBeforeDispatch, Interrupted, Failed }

#[derive(Clone, Eq, PartialEq)]
struct Fence {
    chat: String,
    revision: u64,
    epoch: Option<String>,
    phase: OwnerAgentPhase,
    pending: Option<u64>,
    can_start: bool,
    can_send: bool,
    can_cancel: bool,
    can_close: bool,
    archive_failed: bool,
}

/// Owner's one-use action projection. Private field prevents reconstructing a
/// native permit from serialized data; current scope/epoch/revision/actions
/// are checked again on control. Runtime progress text is not an authority.
pub struct OwnerAgentView {
    owner: Uuid,
    nonce: Uuid,
    fence: Fence,
    pub header: ChatHeader,
    pub phase: OwnerAgentPhase,
    pub epoch: Option<String>,
    pub active_turn: Option<u64>,
    pub preview_text: String,
    /// True when the live preview cannot show the entire guarded stream.
    /// This does not truncate the exact terminal transcript.
    pub preview_truncated: bool,
    pub outcome: OwnerAgentOutcome,
    pub archive_failed: bool,
    pub worker_reaped: bool,
}
impl OwnerAgentView {
    pub fn can_start(&self) -> bool { self.fence.can_start }
    pub fn can_send(&self) -> bool { self.fence.can_send }
    pub fn can_cancel(&self) -> bool { self.fence.can_cancel }
    pub fn can_close(&self) -> bool { self.fence.can_close }
}

pub enum OwnerAgentAction { Send(String), Cancel, Close }
/// A transport admission is not provider acknowledgement or archival success.
#[derive(Debug, Eq, PartialEq)]
pub struct OwnerControlReceipt {
    pub admitted_turn: Option<u64>,
    pub history_persisted: bool,
}

struct Actor {
    header: ChatHeader,
    epoch: String,
    presence: ChatPresence,
    _profile_lease: ProfileUseLease,
    workspace: RootBinding,
    active: Arc<AtomicBool>,
    draft: String,
    policy: Option<WorkspaceAccessPolicy>,
    message_bytes: usize,
    pending: Option<u64>,
    cancelling: bool,
    preview: String,
    preview_truncated: bool,
    outcome: OwnerAgentOutcome,
    archive_failed: bool,
}
struct Finished {
    chat: String, epoch: String, phase: OwnerAgentPhase,
    outcome: OwnerAgentOutcome, archive_failed: bool,
}

/// Native owner must own this instance for the entire session, poll status
/// (including final receipts), and call shutdown when its window closes.
pub struct IndependentAgentOwnerRuntime {
    owner: Uuid,
    roots: OwnerRoots,
    sessions: SessionManager,
    actor: Option<Actor>,
    finished: Option<Finished>,
    pending_review: Option<Uuid>,
    latest_view: Option<Uuid>,
}

impl IndependentAgentOwnerRuntime {
    /// Use only previously reviewed native roots. This constructor opens no
    /// process, creates no catalog or workspace, and grants no remote capability.
    pub fn open(config: &Path, library: &Path, guard: ResultGuard) -> Result<Self> {
        let config = RootBinding::open(config)?;
        let library = RootBinding::open(library)?;
        let roots = OwnerRoots { registry: config.path().join("agent-profiles.json"), config, library };
        roots.verify()?;
        let mut sessions = SessionManager::new();
        sessions.set_result_guard(guard)?;
        Ok(Self { owner: Uuid::new_v4(), roots, sessions, actor: None, finished: None,
            pending_review: None, latest_view: None })
    }

    /// Resolve the exact saved enabled profile/revision from the local registry.
    /// This read-only phase cannot launch, create workspaces, or enroll secrets.
    pub fn prepare_launch(&mut self, chat: &str, expected_revision: u64, profile_id: &str,
        profile_revision: u64) -> Result<IndependentLaunchReview> {
        self.pending_review = None;
        self.poll()?;
        ensure!(self.actor.is_none(), "Another ordinary actor is still open");
        ensure!(self.finished.as_ref().is_none_or(|f| f.chat != chat || !f.archive_failed),
            "Previous archive failed; inspect before reconnecting");
        let db = self.roots.catalog(false)?;
        let header = db.get_header(chat)?.filter(|h| h.is_independent() && h.revision == expected_revision)
            .context("Ordinary conversation or revision changed")?;
        let workspace = RootBinding::open(&db.independent_workspace(chat)?)?;
        db.review_independent_workspace(chat, self.roots.library.path())?;
        let profiles = AgentRegistry::load(&self.roots.registry)?;
        let profile = profiles.profiles.iter().find(|p| p.id == profile_id &&
            p.revision == profile_revision && p.enabled).context("Saved Agent profile changed")?;
        let launch = profile.review()?;
        // A fixed work directory is admitted only if it is the exact bound
        // ordinary workspace. None preserves the provider's private disposable
        // workspace (required for AGY). No path supplied by a browser is used.
        ensure!(launch.cwd().is_none_or(|p| p == workspace.path()) &&
            (!profile.is_agy() || launch.cwd().is_none()), "Agent working directory differs from reviewed ordinary workspace");
        let id = Uuid::new_v4();
        self.pending_review = Some(id);
        Ok(IndependentLaunchReview { owner: self.owner, id, header, workspace, launch })
    }

    /// Called by the native owner UI only after displaying the exact review.
    /// Auth selection is a separate trusted callback; default deny by passing
    /// |_| None. There is no remote resume and no automatic prompt replay.
    pub fn start(&mut self, review: IndependentLaunchReview, owner_approved: bool,
        auth: impl FnOnce(&[AcpAuthMethod]) -> Option<String> + Send + 'static) -> Result<String> {
        let expected = self.pending_review.take();
        self.latest_view = None;
        ensure!(owner_approved && review.owner == self.owner && expected == Some(review.id),
            "Exact native launch review and owner approval required");
        self.poll()?;
        ensure!(self.actor.is_none(), "Another ordinary actor is still open");
        let db = self.roots.catalog(true)?;
        let chat = review.header.id.clone();
        let presence = db.hold(&chat)?;
        ensure!(db.get_header(&chat)?.as_ref()==Some(&review.header), "Ordinary conversation changed");
        review.workspace.verify()?;
        ensure!(db.independent_workspace(&chat)? == review.workspace.path(), "Ordinary workspace changed");
        db.review_independent_workspace_held(&presence, self.roots.library.path())?;
        let body = db.get(&chat)?.context("Ordinary conversation missing")?.body;
        let guard = self.sessions.result_guard();
        let draft = guard.project_prompt(&body.draft)?;
        let message_bytes = body.messages.iter().try_fold(0usize, |n, (_, text)| n.checked_add(text.len()))
            .context("Ordinary history size overflow")?;
        // Do not inject saved display history, research template, tools, MCP
        // or task setup. Exact selected nonsecret profile preferences remain.
        let profile = review.launch.profile().clone();
        let profile_lease = ProfileUseLease::shared_at(&self.roots.registry,&profile.id)?;
        let now = profile.review()?;
        ensure!(now.program()==review.launch.program() && now.sha256()==review.launch.sha256()
            && now.cwd()==review.launch.cwd() && now.cwd_fingerprint()==review.launch.cwd_fingerprint()
            && now.auxiliary_hashes()==review.launch.auxiliary_hashes()
            && now.network_route()==review.launch.network_route(), "Agent launch review changed");
        let prompt = (!profile.custom_prompt.trim().is_empty()).then(|| profile.custom_prompt.clone());
        if let Some(text) = &prompt { guard.check_bytes(text.as_bytes())?; }
        let active = Arc::new(AtomicBool::new(true));
        let live = active.clone();
        let roots = self.roots.clone();
        let workspace = review.workspace.clone();
        let scope = chat.clone();
        let setup = AcpSessionSetup::new(None, prompt)?.for_independent_chat(&chat)?
            .with_session_authority_guard(move || live.load(Ordering::Acquire) &&
                roots.workspace_is_current(&scope, &workspace));
        let choices = profile.config_choices.iter().map(ProfileChoice::acp).collect();
        // Exact registry revision held through local admission. Actual
        // executable/cwd/route verification repeats in the worker before spawn.
        AgentRegistry::with_reviewed_profiles(&self.roots.registry, &[profile], || {
            self.sessions.open_new_with_setup(chat.clone(), review.launch, choices, setup, true, auth)
        })?;
        let epoch = self.sessions.status(&chat).context("ACP actor unavailable")?.session_epoch;
        self.finished = None;
        self.actor = Some(Actor { header: review.header, epoch: epoch.clone(), presence, _profile_lease:profile_lease,
            workspace: review.workspace, active, draft, policy: body.workspace_policy, message_bytes,
            pending: None, cancelling: false, preview: String::new(), preview_truncated:false,
            outcome: OwnerAgentOutcome::None, archive_failed: false });
        Ok(epoch)
    }

    fn phase(phase: SessionPhase) -> OwnerAgentPhase {
        match phase {
            SessionPhase::Opening => OwnerAgentPhase::Opening, SessionPhase::Ready => OwnerAgentPhase::Ready,
            SessionPhase::Running => OwnerAgentPhase::Running, SessionPhase::Closing => OwnerAgentPhase::Closing,
            SessionPhase::Closed => OwnerAgentPhase::Closed, SessionPhase::Failed => OwnerAgentPhase::Failed,
        }
    }

    fn append(roots: &OwnerRoots, guard: &ResultGuard, actor: &mut Actor, human: bool, text: String) -> Result<()> {
        guard.check_bytes(text.as_bytes())?;
        let mut db = roots.catalog(true)?;
        ensure!(db.get_header(&actor.header.id)?.as_ref() == Some(&actor.header) &&
            db.independent_workspace(&actor.header.id)? == actor.workspace.path(), "Ordinary archive binding changed");
        let title = if actor.header.title.is_empty() && human {
            // Avoid truncating a recognized secret alias into unsafe text.
            let short: String = text.chars().filter(|c| !c.is_control()).take(32).collect();
            if guard.check_bytes(short.as_bytes()).is_ok() { short } else { "普通对话".into() }
        } else { guard.project_prompt(&actor.header.title)? };
        let draft = if human && actor.draft == text { String::new() } else { guard.project_prompt(&actor.draft)? };
        let bytes = actor.message_bytes.checked_add(text.len()).context("Ordinary archive size overflow")?;
        ensure!(title.len() <= MAX_CHAT_TITLE_BYTES && bytes.saturating_add(title.len()).saturating_add(draft.len()) <= MAX_CHAT_RECORD_BYTES,
            "Ordinary archive reached existing history limit");
        let receipt = db.append_held(&actor.presence, actor.header.revision, actor.header.message_count,
            &title, &draft, actor.policy, &[(human, text)])?;
        ensure!(receipt.id == actor.header.id && receipt.project.is_none() && receipt.message_count == actor.header.message_count + 1
            && receipt.revision > actor.header.revision, "Invalid ordinary append receipt");
        actor.header.revision=receipt.revision; actor.header.message_count=receipt.message_count;
        actor.header.title=title; actor.draft=draft; actor.message_bytes=bytes;
        Ok(())
    }

    fn observe(&mut self) -> Result<()> {
        let Some(actor) = self.actor.as_mut() else { return Ok(()); };
        let db = self.roots.catalog(false)?;
        ensure!(db.get_header(&actor.header.id)?.as_ref() == Some(&actor.header) &&
            db.independent_workspace(&actor.header.id)? == actor.workspace.path(),
            "Ordinary catalog or workspace changed");
        actor.workspace.verify()?;
        drop(db);
        let chat = actor.header.id.clone();
        let guard = self.sessions.result_guard();
        let updates = self.sessions.drain_updates(&chat)?;
        for item in updates {
            if actor.pending.is_some() && item.turn == actor.pending {
                if let AcpEvent::AgentText { text } = item.event {
                    if !actor.preview_truncated {
                        if actor.preview.len().saturating_add(text.len()) <= MAX_PREVIEW { actor.preview.push_str(&text); }
                        else { actor.preview_truncated=true; }
                    }
                }
            }
        }
        if guard.check_bytes(actor.preview.as_bytes()).is_err() { actor.preview.clear(); actor.preview_truncated=true; }
        let status = self.sessions.status(&chat).context("ACP actor unavailable")?;
        ensure!(status.session_epoch == actor.epoch, "Ordinary ACP epoch changed");
        if status.transcript_persist_failed || status.telemetry_persist_failed { actor.archive_failed=true; }
        if let Some(turn) = actor.pending {
            if status.completed_turn == Some(turn) {
                let saved = self.sessions.last_turn(&chat).filter(|t| t.turn == turn).context("Actual ACP terminal result missing")?;
                actor.pending=None; actor.preview.clear(); actor.preview_truncated=false; actor.cancelling=false;
                actor.outcome = match saved.result.stop_reason.as_str() {
                    "end_turn" => OwnerAgentOutcome::Completed,
                    "cancelled" => OwnerAgentOutcome::Cancelled,
                    "cancelled_before_dispatch" => OwnerAgentOutcome::CancelledBeforeDispatch,
                    _ => OwnerAgentOutcome::Failed,
                };
                if !saved.result.text.is_empty() && !actor.archive_failed &&
                    (saved.result.text.len() > MAX_CHAT_MESSAGE_BYTES ||
                    Self::append(&self.roots, &guard, actor, false, saved.result.text).is_err()) {
                    actor.archive_failed=true;
                }
            } else if matches!(status.phase, SessionPhase::Closed|SessionPhase::Failed) {
                actor.pending=None; actor.preview.clear(); actor.preview_truncated=false; actor.cancelling=false; actor.outcome=OwnerAgentOutcome::Interrupted;
            }
        }
        if actor.archive_failed { actor.active.store(false,Ordering::Release); let _=self.sessions.close(&chat); }
        if actor.pending.is_none() && self.sessions.worker_reaped(&chat, &actor.epoch) {
            self.sessions.forget_closed(&chat)?;
            let actor=self.actor.take().expect("observed actor");
            actor.active.store(false,Ordering::Release);
            let phase=if status.phase==SessionPhase::Failed {OwnerAgentPhase::Failed} else {OwnerAgentPhase::Closed};
            self.finished=Some(Finished {chat,epoch:actor.epoch,phase,outcome:actor.outcome,archive_failed:actor.archive_failed});
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<()> {
        if let Err(error)=self.observe() {
            self.latest_view=None; self.pending_review=None;
            if let Some(actor)=self.actor.as_mut() {
                actor.archive_failed=true; actor.active.store(false,Ordering::Release);
                let chat=actor.header.id.clone();
                let epoch=actor.epoch.clone();
                let _=self.sessions.close(&chat);
                if self.sessions.worker_reaped(&chat,&epoch) && self.sessions.forget_closed(&chat).is_ok() {
                    self.actor.take();
                    self.finished=Some(Finished {chat,epoch,phase:OwnerAgentPhase::Failed,
                        outcome:OwnerAgentOutcome::Interrupted,archive_failed:true});
                }
            }
            return Err(error);
        }
        Ok(())
    }

    fn projection(&self, chat: &str, nonce: Uuid) -> Result<OwnerAgentView> {
        let db=self.roots.catalog(false)?;
        let header=db.get_header(chat)?.filter(ChatHeader::is_independent).context("Ordinary conversation missing")?;
        let ready=db.independent_workspace(chat).is_ok();
        let actor=self.actor.as_ref().filter(|a| a.header.id==chat);
        let finished=self.finished.as_ref().filter(|f| f.chat==chat);
        let (epoch,phase,pending,preview,preview_truncated,outcome,archive_failed,can_send,can_cancel,can_close,reaped) =
            if let Some(a)=actor {
                let s=self.sessions.status(chat).context("ACP actor unavailable")?;
                ensure!(s.session_epoch==a.epoch && header==a.header, "Ordinary view changed");
                let worker_phase=Self::phase(s.phase);
                // A provider may settle just after observe() and before this
                // status read. The owner turn remains running until its exact
                // durable result is reduced; it cannot authorize another send.
                let phase=if worker_phase==OwnerAgentPhase::Ready&&a.pending.is_some(){OwnerAgentPhase::Running}else{worker_phase};
                let can_close=!matches!(worker_phase,OwnerAgentPhase::Closed|OwnerAgentPhase::Failed|OwnerAgentPhase::Closing);
                let safe_preview=self.sessions.result_guard().check_bytes(a.preview.as_bytes()).is_ok();
                let turn=crate::independent_turn_projection::project_turn(a.pending,s.active_turn,&a.preview,a.preview_truncated,safe_preview);
                (Some(a.epoch.clone()),phase,turn.turn,turn.preview.to_owned(),turn.preview_truncated,
                    a.outcome,a.archive_failed,
                    ready&&worker_phase==OwnerAgentPhase::Ready&&a.pending.is_none()&&!a.archive_failed&&header.message_count+2<=MAX_CHAT_RECORD_MESSAGES,
                    worker_phase==OwnerAgentPhase::Running&&turn.turn.is_some()&&!a.cancelling,can_close,false)
            } else if let Some(f)=finished {(Some(f.epoch.clone()),f.phase,None,String::new(),false,f.outcome,f.archive_failed,false,false,false,true)}
            else {(None,OwnerAgentPhase::Disconnected,None,String::new(),false,OwnerAgentOutcome::None,false,false,false,false,true)};
        let fence=Fence {chat:chat.into(),revision:header.revision,epoch:epoch.clone(),phase,pending,
            can_start:ready&&self.actor.is_none()&&!archive_failed,can_send,can_cancel,can_close,archive_failed};
        Ok(OwnerAgentView {owner:self.owner,nonce,fence,header,phase,epoch,active_turn:pending,preview_text:preview,preview_truncated,
            outcome,archive_failed,worker_reaped:reaped})
    }

    pub fn status(&mut self, chat: &str) -> Result<OwnerAgentView> {
        self.latest_view=None;
        self.poll()?;
        let nonce=Uuid::new_v4();
        let view=self.projection(chat,nonce)?;
        self.latest_view=Some(nonce);
        Ok(view)
    }

    /// This Rust method is intended for an explicit owner gesture, never an
    /// incoming browser request. The view is consumed even if stale or refused.
    /// Native reverse review uses this same projection; raw prompt text is
    /// never echoed back as a review payload or persisted.
    pub(crate) fn review_prompt(&self,raw:&str)->Result<String>{
        ensure!(!raw.trim().is_empty()&&raw.len()<=MAX_PROMPT&&!raw.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')),
            "Invalid bounded ordinary prompt");
        let text=self.sessions.result_guard().project_prompt(raw)?;
        ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Ordinary prompt unavailable");
        Ok(text)
    }
    pub fn control(&mut self, view: OwnerAgentView, action: OwnerAgentAction, owner_approved: bool) -> Result<OwnerControlReceipt> {
        self.control_reviewed(view,action,owner_approved,None)
    }
    /// The private native RPC lane rechecks the exact projected text after
    /// the owner-review roundtrip. Policy changes cannot silently substitute
    /// a different prompt between review and dispatch.
    pub(crate) fn control_reviewed(&mut self, view: OwnerAgentView, action: OwnerAgentAction, owner_approved: bool,
        expected_projection:Option<&str>) -> Result<OwnerControlReceipt> {
        let expected=self.latest_view.take();
        ensure!(owner_approved&&view.owner==self.owner&&expected==Some(view.nonce),"Exact native owner action required");
        self.poll()?;
        let current=self.projection(&view.fence.chat,view.nonce)?;
        ensure!(current.fence==view.fence,"Ordinary actor, epoch, turn or catalog revision changed; reload");
        let actor=self.actor.as_mut().context("Ordinary ACP actor unavailable")?;
        let chat=actor.header.id.clone();
        let mut admitted=None;
        let mut persisted=!actor.archive_failed;
        match action {
            OwnerAgentAction::Send(raw) if current.can_send() => {
                ensure!(!raw.trim().is_empty()&&raw.len()<=MAX_PROMPT&&!raw.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\r'|'\t')),
                    "Invalid bounded ordinary prompt");
                let guard=self.sessions.result_guard();
                let text=guard.project_prompt(&raw)?;
                ensure!(!text.trim().is_empty()&&text.len()<=MAX_PROMPT,"Ordinary prompt unavailable");
                ensure!(expected_projection.is_none_or(|approved|approved==text),"Ordinary prompt projection changed; review again");
                // Check the existing catalog's size before admitting a new
                // turn. A larger actual provider answer may still require
                // inspection of the durable physical transcript.
                ensure!(actor.message_bytes.saturating_add(text.len()).saturating_add(actor.header.title.len()).saturating_add(actor.draft.len())<=MAX_CHAT_RECORD_BYTES,
                    "Ordinary archive reached existing history limit");
                let turn=self.sessions.send(&chat,text.clone(),true)?;
                actor.pending=Some(turn); actor.preview.clear(); actor.preview_truncated=false; actor.outcome=OwnerAgentOutcome::None;
                admitted=Some(turn);
                if Self::append(&self.roots,&guard,actor,true,text).is_err() {
                    // Transport may already be admitted. Do not report a
                    // retryable refusal or silently re-dispatch this content.
                    actor.archive_failed=true; actor.active.store(false,Ordering::Release);
                    persisted=false; let _=self.sessions.close(&chat);
                }
            },
            OwnerAgentAction::Cancel if current.can_cancel() => {
                self.sessions.cancel(&chat,current.active_turn.context("Active turn unavailable")?)?;
                actor.cancelling=true;
            },
            OwnerAgentAction::Close if current.can_close() => { self.sessions.close(&chat)?; },
            _ => anyhow::bail!("Ordinary action unavailable for current actor"),
        }
        Ok(OwnerControlReceipt {admitted_turn:admitted,history_persisted:persisted})
    }

    /// Revoke even when storage becomes unavailable. Never join a live
    /// worker, or discard a valid terminal result before observing it.
    pub fn shutdown(&mut self) -> Result<()> {
        self.latest_view=None; self.pending_review=None;
        let Some(actor)=self.actor.as_ref() else { return Ok(()); };
        let chat=actor.header.id.clone(); let epoch=actor.epoch.clone();
        self.sessions.close(&chat)?;
        let deadline=Instant::now()+Duration::from_secs(8);
        let mut failed=actor.archive_failed;
        while self.actor.is_some() {
            let observed=self.poll().is_ok();
            if !observed { failed=true; }
            if self.actor.is_none() {
                failed|=self.finished.as_ref().is_some_and(|f|f.chat==chat&&f.archive_failed);
                break;
            }
            if !observed&&self.sessions.worker_reaped(&chat,&epoch) {
                self.sessions.forget_closed(&chat)?;
                let actor=self.actor.take().expect("ordinary actor");
                actor.active.store(false,Ordering::Release);
                self.finished=Some(Finished{chat:chat.clone(),epoch:epoch.clone(),phase:OwnerAgentPhase::Failed,
                    outcome:OwnerAgentOutcome::Interrupted,archive_failed:true});
                break;
            }
            ensure!(Instant::now()<deadline,"Ordinary ACP worker not yet reaped");
            std::thread::sleep(Duration::from_millis(20));
        }
        ensure!(!failed,"Ordinary close could not be durably observed; inspect local history");
        Ok(())
    }
}
impl Drop for IndependentAgentOwnerRuntime {
    fn drop(&mut self) {
        if self.shutdown().is_err() {
            if let Some(actor)=self.actor.as_ref() { actor.active.store(false,Ordering::Release); }
        }
    }
}
