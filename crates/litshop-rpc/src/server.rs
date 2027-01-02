use crate::{
    application_request::Method, application_response::Result as Reply, frame::Direction,
    host_request::Method as HostMethod, host_response::Result as HostReply, roots::RootBinding, *,
};
use anyhow::{ensure, Context, Result};
use litshop_core::{LibraryReader, ListCursor};
use litshop_research::study_project::{list_project_paths, validate_disjoint, StudyProject};
use prost::Message;
use std::{
    io::{Read, Write},
    path::Path,
};
type WireResult<T> = std::result::Result<T, RpcError>;
fn invalid() -> RpcError {
    RpcError::new(-32602, "Invalid parameters")
}
fn storage() -> RpcError {
    RpcError::new(
        -32010,
        "Reviewed library or projection unavailable; check storage and rebuild index with litshop",
    )
}
fn research() -> RpcError {
    RpcError::new(-32011, "Reviewed study storage unavailable")
}
fn size_error() -> RpcError {
    RpcError::new(-32012, "Stored metadata exceeds RPC representation limits")
}
fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || matches!(b, b'a'..=b'f')
            }
        })
}
fn text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.chars().any(char::is_control)
}
fn cursor(after: Option<ItemCursor>, limit: u32) -> WireResult<Option<ListCursor>> {
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(invalid());
    }
    after
        .map(|a| {
            if !uuid(&a.id) || !text(&a.title, 8192) {
                return Err(invalid());
            }
            Ok(ListCursor {
                title: a.title,
                id: a.id,
            })
        })
        .transpose()
}
fn bounded_summary(s: litshop_core::ItemSummary) -> WireResult<ItemSummary> {
    if !uuid(&s.id) || !text(&s.title, 8192) {
        return Err(size_error());
    }
    Ok(ItemSummary {
        id: s.id,
        title: s.title,
        revision: s.revision,
    })
}
fn page(p: litshop_core::ItemPage) -> WireResult<ItemPage> {
    let items = p
        .items
        .into_iter()
        .map(bounded_summary)
        .collect::<WireResult<Vec<_>>>()?;
    let next = p.next.map(|c| ItemCursor {
        title: c.title,
        id: c.id,
    });
    Ok(ItemPage { items, next })
}
fn opt(s: Option<String>) -> Option<OptionalString> {
    s.map(|value| OptionalString { value })
}
fn count(v: usize) -> WireResult<u32> {
    u32::try_from(v).map_err(|_| size_error())
}

/// Internal-only, explicit read operation allowlist for the application-owned
/// WebView host. No transport, reverse request, generic Method, writer, path,
/// provider, or authority activation is admitted here.
pub(crate) enum NativeWebviewRead {
    Capabilities,
    ListLibrary(ListItems),
    ListSealedResearchResults(ListSealedResearchResults),
    GetItem(GetItem),
    ListResearch(ListResearch),
    OpenResearchProgress(OpenResearchProgress),
    ReadResearchProgressPage(ReadResearchProgressPage),
    ReleaseResearchProgress(ReleaseResearchProgress),
    ReadCoordinatorProgress(ReadCoordinatorProgress),
    ReadTaskHistory(ReadTaskHistory),
    ReadCoordinatorHistory(ReadCoordinatorHistory),
    ReadResearchProgressEvents(ReadResearchProgressEvents),
    ReadBoardSignals(ReadBoardSignals),
    ReadHandoffHistory(ReadHandoffHistory),
    ReadResearchEvidence(ReadResearchEvidence),
    ListIndependentChats(ListIndependentChats),
    ReadIndependentChat(ReadIndependentChat),
}

/// Physical root identities only, not a live ReadScope or any of its
/// session, owner, cursor or selection state. Kept privately by the native
/// host witness, never serialized or constructed from a WebView request.
#[derive(PartialEq,Eq)]
pub(crate) struct NativeWebviewPhysicalRoots{
    library:RootBinding,
    studies:Option<RootBinding>,
    archive:Option<RootBinding>,
    chat:Option<RootBinding>,
}
impl NativeWebviewPhysicalRoots{
    pub(crate) fn verify(&self)->Result<()>{
        self.library.verify_projection()?;
        for root in [&self.studies,&self.archive,&self.chat].into_iter().flatten(){root.verify()?;}
        Ok(())
    }
    /// Compare the actual trusted native Workbench library root to this
    /// previously retained physical read scope, not to a request string.
    pub(crate) fn verify_library_path(&self,root:&Path)->Result<()>{
        self.library.verify_projection()?;
        ensure!(RootBinding::open(root)?==self.library,"Native selected library identity changed");
        self.library.verify_projection()
    }
    /// Exact already reviewed native conversation config directory. No
    /// caller may add a missing scope by choosing a new path. Validate only
    /// fixed catalog controls, not DB contents or a workspace grant.
    pub(crate) fn verify_native_chat_root(&self,actual:&Path)->Result<()>{
        let chat=self.chat.as_ref().context("Native conversation catalog root was not reviewed")?;
        self.verify()?;
        ensure!(RootBinding::open(actual)?==*chat,"Native conversation catalog identity changed");
        crate::independent_chat_owner::verify_catalog_root(chat)?;
        self.verify()
    }
    pub(crate) fn hold_directories(&self)->Result<Vec<std::fs::File>>{
        self.verify()?;
        let pins=std::iter::once(&self.library).chain([&self.studies,&self.archive,&self.chat].into_iter().flatten())
            .map(RootBinding::hold_directory_identity).collect::<Result<Vec<_>>>()?;
        self.verify()?;
        Ok(pins)
    }
    pub(crate) fn reopen(&self)->Result<ReadScope>{
        self.verify()?;
        let mut fresh=ReadScope::open(self.library.path(),self.studies.as_ref().map(RootBinding::path))?;
        if let Some(archive)=&self.archive{fresh=fresh.with_reviewed_progress_archive_base(archive.path())?;}
        if let Some(chat)=&self.chat{fresh=fresh.with_reviewed_native_webview_chat_root(chat.path())?;}
        // Reopening a string alone is NOT a review. Compare every binding
        // from the actual newly opened reader (including absent options)
        // with the original owner-reviewed physical identities.
        ensure!(fresh.native_webview_physical_roots()?==*self,"Reviewed native WebView roots changed");
        self.verify()?;
        Ok(fresh)
    }
}

/// Exactly one startup-reviewed library and optional explicitly selected
/// study base; no default Documents/home probing or path parameter on RPC.
pub struct ReadScope {
    native_webview_epoch:uuid::Uuid,
    native_webview_chat:bool,
    library: RootBinding,
    reader: LibraryReader,
    studies: Option<RootBinding>,
    result_cursor:Option<(SealedResultCursor,litshop_core::ResearchResultCandidateCursor)>,
    writer: Option<crate::mutation::Engine>,
    progress: Option<crate::progress::ProgressViews>,
    agent_settings:Option<crate::agent_settings_owner::AgentSettingsOwner>,
    research_archive:Option<crate::research_archive_owner::Owner>,
    independent_chat:Option<crate::independent_chat_owner::Owner>,
    quick_assistant_history:Option<crate::quick_assistant_history::Owner>,
    pub(crate) independent_agent:Option<crate::independent_agent_runtime::Runtime>,
    native_independent_agent:Option<crate::native_independent_agent::NativeIndependentAgent>,
    native_research_owner:Option<crate::native_research_owner::NativeResearchOwner>,
    inbound_mcp:Option<crate::inbound_mcp_owner::InboundMcpOwner>,
    pub(crate) synthetic_agent:Option<crate::synthetic_agent_runtime::SyntheticAgentRuntime>,
}
impl ReadScope {
    pub fn open(library: &Path, research_base: Option<&Path>) -> Result<Self> {
        Self::open_mode(library, research_base, false)
    }
    /// Explicit startup opt-in. No mutation capability on ordinary read-only
    /// launches. Opening a writer fails if another Core writer owns the root.
    pub fn open_metadata_writer(library: &Path, research_base: Option<&Path>) -> Result<Self> {
        Self::open_mode(library, research_base, true)
    }
    fn open_mode(library: &Path, research_base: Option<&Path>, writer: bool) -> Result<Self> {
        let library = RootBinding::open(library)?;
        library.verify_projection()?;
        let reader = LibraryReader::open(library.path())?;
        let studies = research_base.map(RootBinding::open).transpose()?;
        if let Some(s) = &studies {
            validate_disjoint(s.path(), library.path())?;
        }
        let writer = writer
            .then(|| crate::mutation::Engine::open(&library))
            .transpose()?;
        let progress=studies.as_ref().map(|_|crate::progress::ProgressViews::new());
        Ok(Self {
            native_webview_epoch:uuid::Uuid::new_v4(),
            native_webview_chat:false,
            library,
            reader,
            studies,
            result_cursor:None,
            writer,
            progress,
            agent_settings:None,
            inbound_mcp:None,
            research_archive:None,
            independent_chat:None,
            quick_assistant_history:None,
            independent_agent:None,
            native_independent_agent:None,
            native_research_owner:None,
            synthetic_agent:None,
        })
    }
    /// Optional explicitly reviewed configuration/archive base supplied by
    /// the local application startup. Never accepted through RPC.
    pub fn with_reviewed_progress_archive_base(mut self,base:&Path)->Result<Self>{
        let studies=self.studies.as_ref().context("Reviewed research base required for progress archive")?;
        self.progress.as_mut().context("Research progress unavailable")?.bind_archive(base,&self.library,studies)?;
        Ok(self)
    }
    /// Owner-reviewed configuration root only from private local startup.
    /// Independent of progress and metadata writer; ordinary launches never
    /// probe the device's default config or advertise this authority.
    pub fn with_reviewed_agent_settings_root(mut self,root:&Path,allow_role_writes:bool)->Result<Self>{
        ensure!(self.inbound_mcp.is_none()&&self.research_archive.is_none(),"Owner settings require a separate daemon from inbound MCP");
        let binding=RootBinding::open(root)?;
        validate_disjoint(binding.path(),self.library.path())?;
        if let Some(studies)=&self.studies{validate_disjoint(binding.path(),studies.path())?;}
        let settings=crate::agent_settings_owner::AgentSettingsOwner::open(binding.path(),allow_role_writes)?;
        binding.verify()?;
        self.agent_settings=Some(settings);
        Ok(self)
    }
    /// Explicit private local owner mode; never starts from an RPC path.
    pub fn with_reviewed_research_archive_base(mut self,base:&Path,history_root:&Path)->Result<Self>{
        ensure!(self.writer.is_none()&&self.agent_settings.is_none()&&self.inbound_mcp.is_none()&&self.research_archive.is_none(),"Archive operation requires a separate owner daemon");
        let studies=self.studies.as_ref().context("Reviewed research base required")?;
        self.research_archive=Some(crate::research_archive_owner::Owner::new(base,history_root,&self.library,studies)?);
        Ok(self)
    }
    /// Separate native owner-only mode. Neither network clients nor an
    /// ordinary daemon can bind the authorization store/port through RPC.
    pub fn with_reviewed_inbound_mcp(mut self,store:&Path,port:u16)->Result<Self>{
        ensure!(self.studies.is_none()&&self.writer.is_none()&&self.agent_settings.is_none()&&self.inbound_mcp.is_none(),
            "Inbound MCP owner requires a separate restricted daemon");
        self.library.verify_projection()?;
        let owner=crate::inbound_mcp_owner::InboundMcpOwner::open(self.library.path(),store,port)?;
        self.library.verify_projection()?;
        self.inbound_mcp=Some(owner);
        Ok(self)
    }
    /// Explicit owner-approved catalog and optional creation workspace root.
    /// No default home/Documents discovery by the application RPC daemon.
    pub fn with_reviewed_independent_chat_root(mut self,root:&Path,workspace_base:Option<&Path>)->Result<Self>{
        ensure!(self.writer.is_none()&&self.agent_settings.is_none()&&self.inbound_mcp.is_none()&&self.research_archive.is_none()&&self.synthetic_agent.is_none()&&self.independent_chat.is_none(),"Standalone owner mode requires a separate daemon");
        self.independent_chat=Some(crate::independent_chat_owner::Owner::new(root,workspace_base,&self.library,self.studies.as_ref())?);
        Ok(self)
    }
    /// Explicit trusted native startup only. Bind one existing reviewed
    /// catalog directory to the same ordinary read scope, with no creation
    /// workspace and no runtime activation. Missing optional DB remains an
    /// honestly empty read view; this method never initializes storage.
    pub fn with_reviewed_native_webview_chat_root(mut self,root:&Path)->Result<Self>{
        ensure!(!self.native_webview_chat&&self.native_webview_scope_current(),
            "Ordinary reviewed native WebView scope required");
        self.library.verify_projection()?;
        let mut reader=crate::independent_chat_owner::Owner::new(root,None,&self.library,self.studies.as_ref())?;
        reader.activate_native_webview_read()?;
        ensure!(reader.native_webview_read_current(),"Reviewed conversation catalog changed");
        self.library.verify_projection()?;
        self.independent_chat=Some(reader);self.native_webview_chat=true;
        Ok(self)
    }
    /// A separate private native owner session, bound only by local startup.
    /// This is not the browser fixture and never enables an HTTP listener.
    pub fn with_reviewed_native_independent_agent_root(mut self,root:&Path,workspace_base:Option<&Path>)->Result<Self>{
        ensure!(self.studies.is_none()&&self.writer.is_none()&&self.agent_settings.is_none()
            &&self.inbound_mcp.is_none()&&self.research_archive.is_none()&&self.synthetic_agent.is_none()
            &&self.independent_agent.is_none()&&self.native_independent_agent.is_none()&&self.independent_chat.is_none(),
            "Native independent Agent owner requires a separate private daemon");
        self=self.with_reviewed_independent_chat_root(root,workspace_base)?;
        self.native_independent_agent=Some(crate::native_independent_agent::NativeIndependentAgent::open(root,self.library.path())?);
        Ok(self)
    }
    pub fn with_reviewed_native_research_root(mut self,project:&Path,config:&Path,project_id:&str,generation:u64)->Result<Self>{
        ensure!(self.studies.is_none()&&self.writer.is_none()&&self.agent_settings.is_none()&&self.inbound_mcp.is_none()&&self.research_archive.is_none()&&self.synthetic_agent.is_none()&&self.independent_agent.is_none()&&self.native_independent_agent.is_none()&&self.independent_chat.is_none()&&self.native_research_owner.is_none(),"Native Research owner requires separate private daemon");
        self.native_research_owner=Some(crate::native_research_owner::NativeResearchOwner::open(project,config,self.library.path(),project_id,generation)?);Ok(self)
    }
    /// Dedicated read-only owner daemon. Reviewed path is provided only at
    /// trusted local startup, never by a browser or by an RPC request.
    pub fn with_reviewed_quick_assistant_history_root(mut self,root:&Path)->Result<Self>{
        ensure!(self.studies.is_none()&&self.writer.is_none()&&self.progress.is_none()&&self.agent_settings.is_none()&&self.inbound_mcp.is_none()
            &&self.research_archive.is_none()&&self.independent_chat.is_none()&&self.independent_agent.is_none()&&self.native_independent_agent.is_none()
            &&self.native_research_owner.is_none()&&self.synthetic_agent.is_none()&&self.quick_assistant_history.is_none(),"Quick Assistant history requires a separate private readonly daemon");
        self.quick_assistant_history=Some(crate::quick_assistant_history::Owner::new(root,&self.library)?);Ok(self)
    }
    /// Process-local identity: even reopening the same reviewed directory
    /// produces a new epoch. Never serialize this into a WebView request.
    pub(crate) fn native_webview_epoch(&self)->uuid::Uuid{self.native_webview_epoch}

    pub(crate) fn native_webview_physical_roots(&self)->Result<NativeWebviewPhysicalRoots>{
        ensure!(self.native_webview_scope_current(),"Ordinary reviewed native WebView scope required");
        let roots=NativeWebviewPhysicalRoots{
            library:self.library.clone(),studies:self.studies.clone(),
            archive:self.progress.as_ref().and_then(|p|p.archive_binding()).cloned(),
            chat:self.independent_chat.as_ref().map(|c|c.native_webview_root_binding().clone()),
        };
        roots.verify()?;
        Ok(roots)
    }

    pub(crate) fn native_webview_selected_project_root(&self,session:&str,wire:&ResearchProgressScope,current:&dyn Fn()->bool)->Result<RootBinding>{
        ensure!(self.native_webview_scope_current(),"Ordinary reviewed native WebView scope required");
        self.progress.as_ref().context("Research progress unavailable")?.native_selected_root(&self.library,
            self.studies.as_ref().context("Research scope unavailable")?,session,wire,current)
    }
    pub(crate) fn native_webview_selected_chat_root(&self)->Result<RootBinding>{
        ensure!(self.native_webview_chat&&self.native_webview_scope_current(),"Native chat read scope unavailable");
        Ok(self.independent_chat.as_ref().context("Native chat read scope unavailable")?.native_webview_root_binding().clone())
    }
    fn native_webview_scope_current(&self)->bool{
        self.writer.is_none()&&self.agent_settings.is_none()&&self.research_archive.is_none()
            &&self.quick_assistant_history.is_none()&&self.independent_agent.is_none()
            &&self.native_independent_agent.is_none()&&self.native_research_owner.is_none()
            &&self.inbound_mcp.is_none()&&self.synthetic_agent.is_none()
            &&match (&self.independent_chat,self.native_webview_chat){
                (None,false)=>true,
                (Some(c),true)=>c.native_webview_read_current(),
                _=>false,
            }
    }
    /// Reuse the original domain dispatch and all root/revision/cursor checks
    /// without a daemon, socket, CLI child, protocol initialization or host
    /// callback. The owner constructs an ordinary read-only ReadScope once.
    /// Even if a caller passes a separately created writer/live owner scope,
    /// no data or advertised authority may escape through this adapter.
    pub(crate) fn dispatch_native_webview_read(&mut self,operation:NativeWebviewRead)->WireResult<Reply>{
        if !self.native_webview_scope_current(){
            return Err(RpcError::new(-32003,"Ordinary read-only WebView scope required"))
        }
        self.library.verify_projection().map_err(|_|storage())?;
        let method=match operation{
            NativeWebviewRead::Capabilities=>Method::Capabilities(Empty{}),
            NativeWebviewRead::ListLibrary(v)=>Method::ListLibrary(v),
            NativeWebviewRead::ListSealedResearchResults(v)=>Method::ListSealedResearchResults(v),
            NativeWebviewRead::GetItem(v)=>Method::GetItem(v),
            NativeWebviewRead::ListResearch(v)=>Method::ListResearch(v),
            NativeWebviewRead::OpenResearchProgress(v)=>Method::OpenResearchProgress(v),
            NativeWebviewRead::ReadResearchProgressPage(v)=>Method::ReadResearchProgressPage(v),
            NativeWebviewRead::ReleaseResearchProgress(v)=>Method::ReleaseResearchProgress(v),
            NativeWebviewRead::ReadCoordinatorProgress(v)=>Method::ReadCoordinatorProgress(v),
            NativeWebviewRead::ReadTaskHistory(v)=>Method::ReadTaskHistory(v),
            NativeWebviewRead::ReadCoordinatorHistory(v)=>Method::ReadCoordinatorHistory(v),
            NativeWebviewRead::ReadResearchProgressEvents(v)=>Method::ReadResearchProgressEvents(v),
            NativeWebviewRead::ReadBoardSignals(v)=>Method::ReadBoardSignals(v),
            NativeWebviewRead::ReadHandoffHistory(v)=>Method::ReadHandoffHistory(v),
            NativeWebviewRead::ReadResearchEvidence(v)=>Method::ReadResearchEvidence(v),
            NativeWebviewRead::ListIndependentChats(v)=>Method::ListIndependentChats(v),
            NativeWebviewRead::ReadIndependentChat(v)=>Method::ReadIndependentChat(v),
        };
        let reply=self.dispatch(method,PreviewAvailability::Unsupported)?;
        self.library.verify_projection().map_err(|_|storage())?;
        if !self.native_webview_scope_current(){return Err(RpcError::new(-32003,"Reviewed native WebView scope changed"))}
        Ok(reply)
    }
    /// In-process, fixed native collection-tree owner reads. Deliberately
    /// absent from public Method/protobuf/HTTP dispatch. The caller supplies
    /// only closed native tree operations, never a request-derived path.
    pub(crate) fn native_library_tree_read<T>(&self,action:impl FnOnce(&LibraryReader)->Result<T>)->Result<T>{
        anyhow::ensure!(self.native_webview_scope_current(),"Ordinary read-only WebView scope required");
        self.library.verify_projection()?;
        let result=action(&self.reader)?;
        self.library.verify_projection()?;
        anyhow::ensure!(self.native_webview_scope_current(),"Reviewed native WebView scope changed");
        Ok(result)
    }
    fn capabilities(&self, preview: PreviewAvailability) -> Capabilities {
        Capabilities {
            protocol_version: PROTOCOL_VERSION,
            library_read: true,
            sealed_research_result_list:true,
            research_read: self.studies.is_some(),
            mutation: self.writer.is_some(),
            event_subscription: false,
            workspace_bridge: false,
            agent_runtime_bridge: false,
            agent_settings_owner:self.agent_settings.as_ref().is_some_and(|s|s.active()),
            agent_settings_session:self.agent_settings.as_ref().map(|s|s.session().to_owned()).unwrap_or_default(),
            agent_role_review:self.agent_settings.as_ref().is_some_and(|s|s.can_review()),
            inbound_mcp_owner:self.inbound_mcp.as_ref().is_some_and(|s|s.active()),
            inbound_mcp_session:self.inbound_mcp.as_ref().map(|s|s.session().to_owned()).unwrap_or_default(),
            synthetic_agent_runtime:self.synthetic_agent.as_ref().is_some_and(|s|s.active()),
            synthetic_agent_session:self.synthetic_agent.as_ref().map(|s|s.session().to_owned()).unwrap_or_default(),
            research_archive_owner:self.research_archive.is_some(),
            research_archive_session:self.research_archive.as_ref().map(|w|w.session().to_owned()).unwrap_or_default(),
            independent_chat_read:self.independent_chat.as_ref().is_some_and(|c|c.active()),
            independent_chat_create:self.independent_chat.as_ref().is_some_and(|c|c.writable()),
            independent_chat_session:self.independent_chat.as_ref().map(|c|c.session().to_owned()).unwrap_or_default(),
            quick_assistant_history_read:self.quick_assistant_history.as_ref().is_some_and(|owner|owner.active()),
            quick_assistant_history_session:self.quick_assistant_history.as_ref().map(|owner|owner.session().to_owned()).unwrap_or_default(),
            independent_agent_runtime:self.independent_agent.as_ref().is_some_and(|r|r.active()),
            independent_agent_session:self.independent_agent.as_ref().map(|r|r.session().to_owned()).unwrap_or_default(),
            native_independent_agent_owner:self.native_independent_agent.as_ref().is_some_and(|r|r.active()),
            native_independent_agent_session:self.native_independent_agent.as_ref().map(|r|r.session().to_owned()).unwrap_or_default(),
            native_independent_agent_auth:self.native_independent_agent.as_ref().is_some_and(|r|r.auth_enabled()),
            native_research_owner:self.native_research_owner.as_ref().is_some_and(|r|r.active()),
            native_research_session:self.native_research_owner.as_ref().map(|r|r.session().to_owned()).unwrap_or_default(),
            native_graph_control:self.native_research_owner.as_ref().is_some_and(|r|r.graph_enabled()),
            native_resident_verification:self.native_research_owner.as_ref().is_some_and(|r|r.resident_enabled()),
            native_resident_original_selection:self.native_research_owner.as_ref().is_some_and(|r|r.resident_original_enabled()),
            native_task_replacement:self.native_research_owner.as_ref().is_some_and(|r|r.replacement_enabled()),
            native_owner_rules_read:self.agent_settings.as_ref().is_some_and(|r|r.rules_read_enabled())||self.native_research_owner.as_ref().is_some_and(|r|r.rules_read_enabled()),
            desktop_cell_max_batch:MAX_DESKTOP_CELL_BATCH,
            max_frame_bytes: MAX_FRAME_BYTES as u32,
            max_page: MAX_PAGE,
            host_pdf_preview: preview as i32,
            owner_session: self
                .writer
                .as_ref()
                .map(|w| w.owner().to_owned())
                .unwrap_or_default(),
            committed_event_poll: self.writer.is_some(),
            metadata_recovery: self.writer.is_some(),
            research_progress: self.progress.is_some(),
            research_progress_events:self.progress.is_some(),
            research_coordinator_progress:self.progress.is_some(),
            research_progress_coordinator_events:self.progress.is_some(),
            research_coordinator_history:self.progress.as_ref().is_some_and(|p|p.has_reviewed_archive()),
            research_task_history:self.progress.as_ref().is_some_and(|p|p.has_reviewed_archive()),
            research_handoff_history:self.progress.is_some(),
            research_board_signals:self.progress.is_some(),
            research_evidence:self.progress.is_some(),
            research_progress_session: self.progress.as_ref().map(|p|p.session().to_owned()).unwrap_or_default(),
            research_progress_max_views: self.progress.as_ref().map(|_|crate::progress::MAX_VIEWS).unwrap_or(0),
            research_progress_max_page: self.progress.as_ref().map(|_|crate::progress::MAX_PROGRESS_PAGE).unwrap_or(0),
            research_progress_idle_ms: self.progress.as_ref().map(|_|crate::progress::IDLE_MS).unwrap_or(0),
        }
    }
    fn guarded<F: FnOnce() -> WireResult<Reply>>(&self, action: F) -> WireResult<Reply> {
        self.library.verify_projection().map_err(|_| storage())?;
        let result = action()?;
        self.library.verify_projection().map_err(|_| storage())?;
        Ok(result)
    }
    fn dispatch(&mut self, method: Method, preview: PreviewAvailability) -> WireResult<Reply> {
        if let Some(progress)=self.progress.as_mut(){progress.prune();}
        match method {
            Method::Initialize(_) => Err(RpcError::new(-32002, "Session already initialized")),
            Method::Capabilities(_) => Ok(Reply::Capabilities(self.capabilities(preview))),
            Method::ListAgentSettingsProfiles(request)=>self.agent_settings.as_mut().ok_or_else(||RpcError::new(-32070,"Owner agent settings were not enabled at startup"))?.list(request).map(Reply::AgentSettingsProfiles),
            Method::ChangeAgentSettingsRole(_)=>Err(RpcError::new(-32070,"Exact native owner role review unavailable")),
            Method::InboundMcpStatus(request)=>self.inbound_mcp.as_mut().ok_or_else(||RpcError::new(-32090,"Owner inbound MCP not enabled"))?.status(request).map(Reply::InboundMcpStatus),
            Method::InboundMcpControl(_)=>Err(RpcError::new(-32090,"Exact native inbound MCP owner review unavailable")),
            Method::SyntheticAgentStatus(request)=>self.synthetic_agent.as_mut().ok_or_else(||RpcError::new(-32100,"Synthetic ACP acceptance mode unavailable"))?.status(request).map(Reply::SyntheticAgentStatus),
            Method::SyntheticAgentControl(request)=>self.synthetic_agent.as_mut().ok_or_else(||RpcError::new(-32100,"Synthetic ACP acceptance mode unavailable"))?.control(request).map(Reply::SyntheticAgentControlResult),
            Method::StartResearchArchive(req)=>self.research_archive.as_mut().ok_or_else(||RpcError::new(-32110,"Research archive owner mode unavailable"))?
                .start(&self.library,self.studies.as_ref().ok_or_else(research)?,req).map(Reply::ResearchArchiveStatus),
            Method::ReadResearchArchive(req)=>self.research_archive.as_ref().ok_or_else(||RpcError::new(-32110,"Research archive owner mode unavailable"))?.poll(req,false).map(Reply::ResearchArchiveStatus),
            Method::CancelResearchArchive(req)=>self.research_archive.as_ref().ok_or_else(||RpcError::new(-32110,"Research archive owner mode unavailable"))?.poll(req,true).map(Reply::ResearchArchiveStatus),
            Method::ListIndependentChats(req)=>self.independent_chat.as_ref().ok_or_else(||RpcError::new(-32120,"Standalone conversation owner scope unavailable"))?.list(req).map(Reply::IndependentChatPage),
            Method::ReadIndependentChat(req)=>self.independent_chat.as_ref().ok_or_else(||RpcError::new(-32120,"Standalone conversation owner scope unavailable"))?.read(req).map(Reply::IndependentChatHistory),
            Method::ListQuickAssistantArchives(req)=>self.quick_assistant_history.as_ref().ok_or_else(crate::quick_assistant_history::denied)?.list(req).map(Reply::QuickAssistantArchivePage),
            Method::ReadQuickAssistantArchive(req)=>self.quick_assistant_history.as_ref().ok_or_else(crate::quick_assistant_history::denied)?.read(req).map(Reply::QuickAssistantArchiveHistory),
            Method::ListQuickAssistantArtifacts(req)=>self.quick_assistant_history.as_ref().ok_or_else(crate::quick_assistant_history::denied)?.artifacts(req).map(Reply::QuickAssistantArtifactIndex),
            Method::CreateIndependentChat(req)=>self.independent_chat.as_ref().ok_or_else(||RpcError::new(-32120,"Standalone conversation owner scope unavailable"))?.create(&self.library,req).map(Reply::IndependentChatCreated),
            Method::IndependentAgentStatus(req)=>self.independent_agent.as_mut().ok_or_else(||RpcError::new(-32130,"Standalone ACP runtime unavailable"))?.status(req).map(Reply::IndependentAgentStatus),
            Method::IndependentAgentControl(req)=>self.independent_agent.as_mut().ok_or_else(||RpcError::new(-32130,"Standalone ACP runtime unavailable"))?.control(req).map(Reply::IndependentAgentControlResult),
            Method::NativeIndependentProfiles(req)=>self.native_independent_agent.as_mut().ok_or_else(||RpcError::new(-32140,"Native independent Agent owner lane unavailable"))?.profiles(req).map(Reply::NativeIndependentProfiles),
            Method::NativeIndependentStatus(_)|Method::NativeIndependentControl(_)=>Err(RpcError::new(-32140,"Exact native owner review unavailable")),
            Method::NativeResearchProfiles(req)=>self.native_research_owner.as_mut().filter(|o|o.active()).ok_or_else(||RpcError::new(-32150,"Native Research owner unavailable"))?.profiles(req).map(Reply::NativeResearchProfiles),
            Method::NativeResearchStatus(req)=>self.native_research_owner.as_mut().filter(|o|o.active()).ok_or_else(||RpcError::new(-32150,"Native Research owner unavailable"))?.status(req).map(Reply::NativeResearchStatus),
            Method::NativeResearchHistory(req)=>self.native_research_owner.as_ref().filter(|o|o.active()).ok_or_else(||RpcError::new(-32150,"Native Research owner unavailable"))?.history(req).map(Reply::NativeResearchHistory),
            Method::NativeResearchControl(_)=>Err(RpcError::new(-32150,"Exact native Research owner review unavailable")),
            Method::NativeGraphView(req)=>self.native_research_owner.as_mut().filter(|o|o.graph_enabled()).ok_or_else(||RpcError::new(-32160,"Native GraphControl unavailable"))?.graph_view(req).map(Reply::NativeGraphView),
            Method::NativeGraphControl(_)=>Err(RpcError::new(-32160,"Exact native GraphControl owner review unavailable")),
            Method::NativeResidentOriginalList(req)=>self.native_research_owner.as_mut().filter(|o|o.resident_original_enabled()).ok_or_else(||RpcError::new(-32164,"Native original source unavailable"))?.resident_original_list(req).map(Reply::NativeResidentOriginalList),
            Method::NativeResidentOriginalOpen(req)=>self.native_research_owner.as_mut().filter(|o|o.resident_original_enabled()).ok_or_else(||RpcError::new(-32164,"Native original source unavailable"))?.resident_original_open(req).map(Reply::NativeResidentOriginalDisplay),
            Method::NativeResidentView(req)=>self.native_research_owner.as_mut().filter(|o|o.resident_enabled()).ok_or_else(||RpcError::new(-32164,"Native resident verification unavailable"))?.resident_view(req).map(Reply::NativeResidentView),
            Method::NativeTaskReplacement(_)=>Err(crate::native_task_replacement::unavailable()),
            Method::NativeOwnerRulesRead(req)=>{
                // Only the explicitly active, private owner lane corresponding
                // to the typed scope may inspect saved Rules.
                let scope=req.scope.as_ref().ok_or_else(crate::owner_rules_read::invalid)?;
                match crate::owner_rules_read::scope_level(scope)?{
                    NativeOwnerRuleLevel::Global=>self.agent_settings.as_ref().filter(|o|o.rules_read_enabled()).ok_or_else(crate::owner_rules_read::unavailable)?.owner_rules_read(req).map(Reply::NativeOwnerRulesView),
                    NativeOwnerRuleLevel::Research|NativeOwnerRuleLevel::Task=>self.native_research_owner.as_ref().filter(|o|o.rules_read_enabled()).ok_or_else(crate::owner_rules_read::unavailable)?.owner_rules_read(req).map(Reply::NativeOwnerRulesView),
                    _=>Err(crate::owner_rules_read::invalid()),
                }
            },
            Method::NativeResidentControl(_)=>Err(RpcError::new(-32164,"Exact native resident owner review unavailable")),
            Method::ListLibrary(p) => {
                let after = cursor(p.after, p.limit)?;
                self.guarded(|| {
                    Ok(Reply::ItemPage(page(
                        self.reader
                            .list_page_indexed_only(after.as_ref(), p.limit as usize)
                            .map_err(|_| storage())?,
                    )?))
                })
            }
            Method::ListSealedResearchResults(p)=>{
                if !(1..=litshop_core::MAX_RESEARCH_RESULT_CANDIDATES as u32).contains(&p.candidate_limit)
                    ||p.after.as_ref().is_some_and(|c|!uuid(&c.generation)||!uuid(&c.token)){return Err(invalid())}
                let held=self.result_cursor.take();
                let after=match &p.after{
                    None=>None,
                    Some(expected)=>{let (token,position)=held.filter(|(token,_)|token==expected).ok_or_else(||RpcError::new(-32010,"Reviewed result cursor stale; reload library"))?;let _=token;Some(position)}
                };
                let mut next_held=None;
                let response=self.guarded(||{
                    let found=self.reader.read_research_result_candidates(after.as_ref(),p.candidate_limit as usize).map_err(|_|storage())?;
                    let examined=found.manifests.len() as u32;let mut items=Vec::new();let mut unverified=0;
                    for m in found.manifests{
                        // Core's indexed type is a candidate filter ONLY.
                        // The same full domain seal used by GetItem is required.
                        match crate::result_wire::project(&m){
                            Ok(Some(_))=>items.push(bounded_summary(litshop_core::ItemSummary{id:m.id,title:m.title,revision:m.revision})?),
                            Ok(None)=>{},
                            Err(_)=>{unverified+=1;},
                        }
                    }
                    let next=found.next.map(|position|{let token=SealedResultCursor{generation:position.generation.clone(),token:uuid::Uuid::new_v4().to_string()};next_held=Some((token.clone(),position));token});
                    let page=SealedResearchResultsPage{generation:found.generation,next,examined,unverified,items};
                    if !crate::result_wire::valid_list(&p,&page){return Err(size_error())}
                    if self.reader.research_result_candidate_generation().map_err(|_|storage())?!=page.generation{return Err(RpcError::new(-32010,"Reviewed result cursor changed; reload library"))}
                    Ok(Reply::SealedResearchResultsPage(page))
                });
                if response.is_ok(){self.result_cursor=next_held;}response
            }
            Method::SearchLibrary(p) => {
                let after = cursor(p.after, p.limit)?;
                if p.query.trim().is_empty() || !text(&p.query, 4096) {
                    return Err(invalid());
                }
                self.guarded(|| {
                    Ok(Reply::ItemPage(page(
                        self.reader
                            .search_page_visible_metadata(
                                &p.query,
                                after.as_ref(),
                                p.limit as usize,
                                None,
                            )
                            .map_err(|_| storage())?,
                    )?))
                })
            }
            Method::ReadDesktopCells(p)=>{
                if p.items.len()>MAX_DESKTOP_CELL_BATCH as usize{return Err(invalid());}
                let mut seen=std::collections::BTreeSet::new();
                if p.items.iter().any(|i|!uuid(&i.id)||i.revision==0||!seen.insert(i.id.clone())){return Err(invalid());}
                let expected=p.items.into_iter().map(|i|(i.id,i.revision)).collect::<Vec<_>>();
                self.guarded(||{
                    let manifests=self.reader.load_many_exact(&expected,None,None).map_err(|_|storage())?;
                    let rows=manifests.iter().map(crate::native_read::project_cell).collect::<Result<Vec<_>>>().map_err(|_|size_error())?;
                    let page=DesktopCells{rows};
                    if !crate::native_read::valid_cell_batch(&expected,&page.rows)
                        ||page.encoded_len()>MAX_FRAME_BYTES.saturating_sub(128){return Err(size_error());}
                    Ok(Reply::DesktopCells(page))
                })
            }
            Method::GetItem(p) => {
                if !uuid(&p.id) {
                    return Err(invalid());
                }
                self.guarded(|| {
                    let m = self.reader.load(&p.id).map_err(|_| {
                        RpcError::new(-32004, "Item not available in reviewed library")
                    })?;
                    if m.deleted {
                        return Err(RpcError::new(
                            -32004,
                            "Item not available in reviewed library",
                        ));
                    }
                    // A verified immutable research result remains readable in
                    // an owner-writer session, but is not an editable record.
                    // The actual seal, not an item-type label, is authoritative.
                    let (editable, manifest_sha256) = if self.writer.is_some() && !litshop_core::is_sealed_research_result(&m) {
                        (
                            Some(crate::mutation::editable(&m)),
                            crate::mutation::manifest_digest(&m)?,
                        )
                    } else {
                        (None, String::new())
                    };
                    let research_result=crate::result_wire::project(&m).map_err(|_|RpcError::new(-32004,"Sealed research result could not be verified"))?;
                    let verification=if research_result.is_some(){None}else{litshop_research::research_evidence_view::library_verification(&self.reader,&m).ok().flatten().map(|v|crate::evidence_wire::verification(v,m.revision))};
                    let summary = bounded_summary(litshop_core::ItemSummary {
                        id: m.id,
                        title: m.title,
                        revision: m.revision,
                    })?;
                    let metadata = m.metadata;
                    if metadata.creators.len() > 128
                        || metadata.creators.iter().any(|v| !text(v, 4096))
                        || [
                            &metadata.doi,
                            &metadata.date,
                            &metadata.publication,
                            &metadata.item_type,
                        ]
                        .iter()
                        .any(|value| value.as_ref().is_some_and(|v| !text(v, 8192)))
                    {
                        return Err(size_error());
                    }
                    let detail=ItemDetail {
                        summary: Some(summary),
                        creators: metadata.creators,
                        doi: opt(metadata.doi),
                        date: opt(metadata.date),
                        publication: opt(metadata.publication),
                        item_type: opt(metadata.item_type),
                        attachments: count(m.attachments.len())?,
                        notes: count(m.notes.len())?,
                        annotations: count(m.annotations.len())?,
                        editable,
                        manifest_sha256,
                        verification,
                        research_result,
                    };
                    if !crate::result_wire::valid_detail(&detail){return Err(size_error())}
                    Ok(Reply::ItemDetail(detail))
                })
            }
            Method::ListResearch(p) => {
                let after = p.after.map(|s| s.value);
                if !(1..=MAX_PAGE).contains(&p.limit) || after.as_ref().is_some_and(|s| !uuid(s)) {
                    return Err(invalid());
                }
                let base = self.studies.as_ref().ok_or_else(|| {
                    RpcError::new(-32003, "Research root was not authorized at startup")
                })?;
                self.guarded(|| {
                    base.verify().map_err(|_| research())?;
                    validate_disjoint(base.path(), self.library.path()).map_err(|_| research())?;
                    let paths = list_project_paths(base.path(), self.library.path())
                        .map_err(|_| research())?;
                    let mut paths = paths.into_iter().filter(|path| {
                        after.as_ref().is_none_or(|a| {
                            path.file_name()
                                .and_then(|n| n.to_str())
                                .is_some_and(|n| n > a.as_str())
                        })
                    });
                    let mut projects = Vec::new();
                    for root in paths.by_ref().take(p.limit as usize) {
                        let snapshot =
                            StudyProject::recover_snapshot(&root).map_err(|_| research())?;
                        projects.push(ResearchSummary {
                            id: snapshot.id,
                            name: snapshot.name,
                            generation: snapshot.generation,
                            references: count(snapshot.references.len())?,
                        });
                    }
                    let next = if paths.next().is_some() {
                        opt(projects.last().map(|p| p.id.clone()))
                    } else {
                        None
                    };
                    base.verify().map_err(|_| research())?;
                    Ok(Reply::ResearchPage(ResearchPage { projects, next }))
                })
            }
            Method::OpenResearchProgress(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .open(&self.library,self.studies.as_ref(),req).map(Reply::ResearchProgressOpened),
            Method::ReadCoordinatorProgress(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_coordinator(&self.library,self.studies.as_ref(),req).map(Reply::CoordinatorProgressPage),
            Method::ReadTaskHistory(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_task_history(&self.library,self.studies.as_ref(),req).map(Reply::TaskHistoryPage),
            Method::ReadResearchEvidence(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_research_evidence(&self.library,self.studies.as_ref(),req).map(Reply::ResearchEvidencePage),
            Method::ReadBoardSignals(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_board_signals(&self.library,self.studies.as_ref(),req).map(Reply::BoardSignalsPage),
            Method::ReadHandoffHistory(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_handoff_history(&self.library,self.studies.as_ref(),req).map(Reply::HandoffHistoryPage),
            Method::ReadCoordinatorHistory(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_coordinator_history(&self.library,self.studies.as_ref(),req).map(Reply::CoordinatorHistoryPage),
            Method::ReadResearchProgressEvents(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_events(&self.library,self.studies.as_ref(),req).map(Reply::ResearchProgressEventsPage),
            Method::ReadResearchProgressPage(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .read_page(&self.library,self.studies.as_ref(),req).map(Reply::ResearchProgressPage),
            Method::ReleaseResearchProgress(req)=>self.progress.as_mut().ok_or_else(||RpcError::new(-32003,"Research root was not authorized at startup"))?
                .release(req).map(Reply::Completed),
            Method::ReviewMetadata(req) => {
                let writer = self.writer.as_mut().ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?;
                writer.review(&self.library, req).map(Reply::MutationReview)
            }
            Method::CommitMetadata(req) => {
                let writer = self.writer.as_mut().ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?;
                writer
                    .commit(&self.library, req)
                    .map(Reply::MutationReceipt)
            }
            Method::CancelReview(req) => {
                let writer = self.writer.as_mut().ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?;
                writer.cancel(req).map(Reply::Completed)
            }
            Method::RevokeWriter(req) => {
                self.writer
                    .as_ref()
                    .ok_or_else(|| {
                        RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                    })?
                    .authorize(&req.owner_session)?;
                // Destroy the exact owner lease, all reviews, and release the
                // Core lifetime writer lock before acknowledgement.
                self.writer.take();
                Ok(Reply::Completed(Empty {}))
            }
            Method::InspectMetadataRecovery(req) => self
                .writer
                .as_ref()
                .ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?
                .inspect_recovery(&self.library, req)
                .map(Reply::RecoveryStatus),
            Method::ReviewMetadataRecovery(req) => self
                .writer
                .as_mut()
                .ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?
                .review_recovery(&self.library, req)
                .map(Reply::RecoveryReview),
            Method::CommitMetadataRecovery(req) => self
                .writer
                .as_mut()
                .ok_or_else(|| {
                    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                })?
                .commit_recovery(&self.library, req)
                .map(Reply::RecoveryOutcome),
            Method::PollCommittedEvents(req) => {
                self.library.verify().map_err(|_| storage())?;
                self.writer
                    .as_ref()
                    .ok_or_else(|| {
                        RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
                    })?
                    .poll(req)
                    .map(Reply::CommittedEvents)
            }
        }
    }
}
fn reply(id: u64, result: WireResult<Reply>) -> Frame {
    let result = result.unwrap_or_else(Reply::Error);
    let mut frame = Frame {
        direction: Some(Direction::ApplicationResponse(ApplicationResponse {
            request_id: id,
            result: Some(result),
        })),
    };
    if frame.encoded_len() > MAX_FRAME_BYTES {
        frame = Frame {
            direction: Some(Direction::ApplicationResponse(ApplicationResponse {
                request_id: id,
                result: Some(Reply::Error(RpcError::new(
                    -32012,
                    "Result exceeds RPC frame; request fewer records",
                ))),
            })),
        };
    }
    frame
}
/// Serial owner dispatcher input/output boundary. The direct implementation
/// below is the only production transport. A future separately admitted
/// single-reader transport must register the exact expected reverse response
/// *before* writing its HostRequest and admit the next application request
/// only after the current operation has settled. This boundary does not
/// grant authority or promise cancellation, delivery, or a commit outcome.
trait ServerTransport {
    fn next_application(&mut self) -> Result<Option<ApplicationRequest>>;
    fn reverse(&mut self, id: u64, method: HostMethod, disconnected: &'static str,
        mismatched: &'static str) -> Result<HostResponse>;
    fn application_reply(&mut self, id: u64, result: WireResult<Reply>) -> Result<()>;
}
// Match the original direct serve lifetime: drop output before input.
struct DirectTransport<R,W>{output:W,input:R}
impl<R:Read,W:Write> ServerTransport for DirectTransport<R,W>{
    fn next_application(&mut self)->Result<Option<ApplicationRequest>>{
        let Some(frame)=read_frame(&mut self.input)? else{return Ok(None)};
        let Some(Direction::ApplicationRequest(req))=frame.direction else{
            anyhow::bail!("Unexpected RPC direction")
        };
        Ok(Some(req))
    }
    fn reverse(&mut self,id:u64,method:HostMethod,disconnected:&'static str,mismatched:&'static str)->Result<HostResponse>{
        write_frame(&mut self.output,&Frame{direction:Some(Direction::HostRequest(HostRequest{
            request_id:id,method:Some(method)}))})?;
        let frame=read_frame(&mut self.input)?.context(disconnected)?;
        let Some(Direction::HostResponse(answer))=frame.direction else{
            anyhow::bail!("Unexpected Host RPC direction")
        };
        ensure!(answer.request_id==id,"{mismatched}");
        Ok(answer)
    }
    fn application_reply(&mut self,id:u64,result:WireResult<Reply>)->Result<()>{
        write_frame(&mut self.output,&reply(id,result))
    }
}

/// Private inherited full-duplex stream. The caller retains the existing
/// synchronous borrowed-stream semantics; no Send/'static bound, background
/// reader, extra capability, or different shutdown semantics are introduced.
pub fn serve(scope:ReadScope,input:impl Read,output:impl Write)->Result<()>{
    // The dedicated in-process catalog read scope can never be transferred
    // into the generic stdio transport or negotiate a reverse owner grant.
    ensure!(!scope.native_webview_chat,"Dedicated native WebView read scope cannot serve stdio RPC");
    // Even a trusted local caller composing ReadScope builders in an unusual
    // order cannot combine this dedicated archive owner with a write or live
    // Agent scope. CLI admission alone is not the host boundary.
    ensure!(scope.quick_assistant_history.is_none()||(scope.studies.is_none()&&scope.writer.is_none()&&scope.progress.is_none()&&scope.agent_settings.is_none()&&scope.inbound_mcp.is_none()&&scope.research_archive.is_none()&&scope.independent_chat.is_none()&&scope.independent_agent.is_none()&&scope.native_independent_agent.is_none()&&scope.native_research_owner.is_none()&&scope.synthetic_agent.is_none()),"Quick Assistant history requires a separate private readonly daemon");
    dispatch_transport(scope,DirectTransport{input,output})
}
fn dispatch_transport(mut scope:ReadScope,mut transport:impl ServerTransport)->Result<()>{
    let mut initialized = false;
    let mut last = 0;
    let mut preview = PreviewAvailability::Unspecified;
    let mut host_id=0u64;
    while let Some(req) = transport.next_application()? {
        let method = match req.method {
            Some(method) => method,
            None => {
                let error = if req.request_id <= last {
                    RpcError::new(-32600, "Request ID must increase")
                } else {
                    last = req.request_id;
                    RpcError::new(-32601, "Application method unsupported in protocol v1")
                };
                transport.application_reply(req.request_id,Err(error))?;
                continue;
            }
        };
        let result = if req.request_id <= last {
            Err(RpcError::new(-32600, "Request ID must increase"))
        } else {
            last = req.request_id;
            if !initialized {
                match method {
                    Method::Initialize(p) if p.protocol_version != PROTOCOL_VERSION => Err(
                        RpcError::new(-32001, "Unsupported application protocol version"),
                    ),
                    Method::Initialize(p)
                        if p.client_name.trim().is_empty() || !text(&p.client_name, 64) =>
                    {
                        Err(invalid())
                    }
                    Method::Initialize(p) => {
                        if let Some(settings)=scope.agent_settings.as_mut(){settings.activate(p.host.as_ref());}
                        if let Some(mcp)=scope.inbound_mcp.as_mut(){mcp.activate(p.host.as_ref());}
                        if let Some(agent)=scope.synthetic_agent.as_mut(){agent.activate(p.host.as_ref());}
                        if let Some(chat)=scope.independent_chat.as_mut(){chat.activate(p.host.as_ref());}
                        if let Some(owner)=scope.quick_assistant_history.as_mut(){owner.activate(p.host.as_ref());}
                        if let Some(agent)=scope.independent_agent.as_mut(){agent.activate(p.host.as_ref());}
                        if let Some(agent)=scope.native_independent_agent.as_mut(){agent.activate(p.host.as_ref());}
                        if let Some(owner)=scope.native_research_owner.as_mut(){owner.activate(p.host.as_ref())?;}
                        if p.host.as_ref().is_some_and(|h| h.preview_capability) {
                            host_id+=1;
                            // This is a daemon-originated Host request, not a
                            // request echo. IDs are separate by direction.
                            let answer=transport.reverse(host_id,HostMethod::PreviewCapability(PreviewCapability{
                                kind:DocumentKind::Pdf as i32,
                            }),"Host disconnected during reverse request","Mismatched reverse Host RPC ID")?;
                            preview = match answer.result {
                                Some(HostReply::Preview(r)) => {
                                    match PreviewAvailability::try_from(r.availability) {
                                        Ok(PreviewAvailability::Supported) => {
                                            PreviewAvailability::Supported
                                        }
                                        Ok(PreviewAvailability::Unsupported) => {
                                            PreviewAvailability::Unsupported
                                        }
                                        _ => anyhow::bail!("Invalid Host preview result"),
                                    }
                                }
                                Some(HostReply::Error(_)) => PreviewAvailability::Unsupported,
                                _ => anyhow::bail!("Invalid Host capability response"),
                            };
                        }
                        initialized = true;
                        Ok(Reply::Capabilities(scope.capabilities(preview)))
                    }
                    _ => Err(RpcError::new(
                        -32002,
                        "Initialize application protocol first",
                    )),
                }
            } else if let Method::NativeTaskReplacement(request)=method {
                match scope.native_research_owner.as_mut().filter(|o|o.replacement_enabled()){
                    None=>Err(crate::native_task_replacement::unavailable()),
                    Some(owner)=>match owner.replacement_prepare(request){
                        Err(e)=>Err(e),Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewNativeTaskReplacement(prepared.challenge.clone()),
                                "Host disconnected during native task replacement review","Mismatched reverse Host task replacement review ID")?;
                            match answer.result{Some(HostReply::NativeTaskReplacementDecision(decision))=>owner.replacement_finish(prepared,decision).map(Reply::NativeTaskReplacementResult),_=>Err(crate::native_task_replacement::denied())}
                        }
                    }
                }
            } else if let Method::NativeResidentControl(request)=method {
                match scope.native_research_owner.as_mut().filter(|o|o.resident_enabled()){
                    None=>Err(RpcError::new(-32164,"Native resident verification unavailable")),
                    Some(owner)=>match owner.resident_prepare(request){
                        Err(e)=>Err(e),Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewNativeResidentAction(prepared.challenge.clone()),
                                "Host disconnected during native resident review","Mismatched reverse Host resident review ID")?;
                            match answer.result{Some(HostReply::NativeResidentActionDecision(decision))=>owner.resident_finish(prepared,decision).map(Reply::NativeResidentControlResult),_=>Err(RpcError::new(-32166,"Exact native resident owner review denied or unavailable"))}
                        }
                    }
                }
            } else if let Method::NativeGraphControl(request)=method {
                match scope.native_research_owner.as_mut().filter(|o|o.graph_enabled()){
                    None=>Err(RpcError::new(-32160,"Native GraphControl unavailable")),
                    Some(owner)=>match owner.graph_prepare(request){
                        Err(e)=>Err(e),Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewNativeGraphAction(prepared.challenge.clone()),
                                "Host disconnected during native graph review","Mismatched reverse Host graph review ID")?;
                            match answer.result{Some(HostReply::NativeGraphActionDecision(decision))=>owner.graph_finish(prepared,decision).map(Reply::NativeGraphControlResult),_=>Err(RpcError::new(-32162,"Exact native graph owner review denied or unavailable"))}
                        }
                    }
                }
            } else if let Method::NativeResearchControl(request)=method {
                match scope.native_research_owner.as_mut().filter(|o|o.active()){
                    None=>Err(RpcError::new(-32150,"Native Research owner unavailable")),
                    Some(owner)=>match owner.prepare(request){
                        Err(e)=>Err(e),Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewNativeResearchAction(prepared.challenge.clone()),
                                "Host disconnected during native research review","Mismatched reverse Host review ID")?;
                            match answer.result{Some(HostReply::NativeResearchActionDecision(decision))=>owner.finish(prepared,decision).map(Reply::NativeResearchControlResult),_=>Err(RpcError::new(-32152,"Exact native research owner review denied or unavailable"))}
                        }
                    }
                }
            } else if let Method::NativeIndependentControl(request)=method {
                match scope.native_independent_agent.as_mut(){
                    None=>Err(RpcError::new(-32140,"Native independent Agent owner lane unavailable")),
                    Some(agent)=>match agent.prepare(request){
                        Err(error)=>Err(error),
                        Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;
                            ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewNativeIndependentAction(prepared.challenge.clone()),
                                "Host disconnected during native Agent review","Mismatched reverse Host review ID")?;
                            match answer.result{
                                Some(HostReply::NativeIndependentActionDecision(decision))=>agent.finish(prepared,decision).map(Reply::NativeIndependentControlResult),
                                _=>Err(RpcError::new(-32142,"Exact native owner review denied or unavailable")),
                            }
                        }
                    }
                }
            } else if let Method::NativeIndependentStatus(request)=method {
                match scope.native_independent_agent.as_mut(){
                    None=>Err(RpcError::new(-32140,"Native independent Agent owner lane unavailable")),
                    Some(agent)=>match agent.status(&request){
                        Err(error)=>Err(error),
                        Ok(status)=>match agent.prepare_auth(&request){
                            Err(error)=>Err(error),
                            Ok(None)=>Ok(Reply::NativeIndependentStatus(status)),
                            Ok(Some(prepared))=>{
                                host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;
                                ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                                let answer=transport.reverse(host_id,HostMethod::ReviewNativeIndependentAuth(prepared.challenge.clone()),
                                    "Host disconnected during native Agent auth review","Mismatched reverse Host review ID")?;
                                let decision=match answer.result{Some(HostReply::NativeIndependentAuthDecision(v))=>Some(v),_=>None};
                                agent.finish_auth(prepared,decision).and_then(|()|agent.status(&request)).map(Reply::NativeIndependentStatus)
                            }
                        }
                    }
                }
            } else if let Method::InboundMcpControl(request)=method {
                match scope.inbound_mcp.as_mut(){
                    None=>Err(RpcError::new(-32090,"Owner inbound MCP not enabled")),
                    Some(mcp)=>match mcp.prepare(request){
                        Err(error)=>Err(error),
                        Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;
                            ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewInboundMcpControl(prepared.challenge.clone()),
                                "Host disconnected during native MCP review","Mismatched reverse Host review ID")?;
                            match answer.result{
                                Some(HostReply::InboundMcpControlDecision(decision))=>mcp.finish(prepared,decision).map(Reply::InboundMcpControlResult),
                                _=>Err(RpcError::new(-32092,"Native owner review unavailable or cancelled")),
                            }
                        }
                    }
                }
            } else if let Method::ChangeAgentSettingsRole(request)=method {
                match scope.agent_settings.as_mut(){
                    None=>Err(RpcError::new(-32070,"Owner agent settings were not enabled at startup")),
                    Some(settings)=>match settings.prepare(request){
                        Err(error)=>Err(error),
                        Ok(prepared)=>{
                            host_id=host_id.checked_add(1).context("Reverse Host request ID exhausted")?;
                            ensure!(host_id<=MAX_SAFE_ID,"Reverse Host request ID exhausted");
                            let answer=transport.reverse(host_id,HostMethod::ReviewAgentSettingsRole(prepared.challenge.clone()),
                                "Host disconnected during role review","Mismatched reverse Host review ID")?;
                            match answer.result{
                                Some(HostReply::AgentSettingsRoleDecision(decision))=>settings.finish(prepared,decision).map(Reply::AgentSettingsRoleResult),
                                Some(HostReply::Error(_))=>Err(RpcError::new(-32072,"Native owner review unavailable or cancelled")),
                                _=>Err(RpcError::new(-32072,"Native owner review unavailable or cancelled")),
                            }
                        }
                    }
                }
            } else {
                scope.dispatch(method, preview)
            }
        };
        transport.application_reply(req.request_id,result)?;
    }
    // On normal inherited-stdio EOF, report the actual cleanup result.
    // Drop still attempts cancellation/reap on an unexpected transport
    // error, but a failed synthetic close must not report clean exit.
    if let Some(agent)=scope.synthetic_agent.as_mut(){agent.shutdown()?;}
    if let Some(agent)=scope.independent_agent.as_mut(){agent.shutdown()?;}
    if let Some(agent)=scope.native_independent_agent.as_mut(){agent.shutdown()?;}
    if let Some(owner)=scope.native_research_owner.as_mut(){owner.shutdown()?;}
    Ok(())
}

#[cfg(test)]
mod direct_transport_tests{
    use super::*;
    use std::{cell::Cell,io::{self,Cursor},rc::Rc};

    fn app(id:u64,method:Method)->Frame{
        Frame{direction:Some(Direction::ApplicationRequest(ApplicationRequest{request_id:id,method:Some(method)}))}
    }
    fn host(id:u64,result:HostReply)->Frame{
        Frame{direction:Some(Direction::HostResponse(HostResponse{request_id:id,result:Some(result)}))}
    }
    fn preview_method()->HostMethod{
        HostMethod::PreviewCapability(PreviewCapability{kind:DocumentKind::Pdf as i32})
    }
    fn preview_reply()->HostReply{
        HostReply::Preview(PreviewResult{availability:PreviewAvailability::Supported as i32})
    }
    // Borrowed, deliberately !Send streams. Every frame read proves that
    // the preceding reply/challenge has already flushed, not merely that
    // the final byte sequence happens to come out in the right order.
    struct PhasedInput{
        wire:Cursor<Vec<u8>>,ends:Vec<u64>,flushed:Rc<Cell<usize>>,
    }
    impl Read for PhasedInput{
        fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
            let at=self.wire.position();
            let phase=self.ends.iter().position(|end|at<*end).unwrap_or(self.ends.len());
            assert_eq!(self.flushed.get(),phase,"direct reader crossed an unflushed reply");
            let max=self.ends.get(phase).map(|end|(*end-at) as usize).unwrap_or(0).min(buf.len());
            if max==0{return Ok(0)}
            self.wire.read(&mut buf[..max])
        }
    }
    struct CapturedOutput{wire:Vec<u8>,flushed:Rc<Cell<usize>>}
    impl Write for CapturedOutput{
        fn write(&mut self,buf:&[u8])->io::Result<usize>{self.wire.extend_from_slice(buf);Ok(buf.len())}
        fn flush(&mut self)->io::Result<()>{self.flushed.set(self.flushed.get()+1);Ok(())}
    }
    #[test]
    fn direct_serve_borrowed_streams_preserve_reverse_flush_and_serial_reply_order()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?.join("library");
        drop(litshop_core::Library::open(&root)?);
        let scope=ReadScope::open(&root,None)?;
        let init=app(7,Method::Initialize(Initialize{protocol_version:1,client_name:"direct fixture".into(),
            host:Some(HostCapabilities{preview_capability:true,native_owner_rules_read:true,native_research_review:true,..Default::default()})}));
        let mut wire=vec![];let mut ends=vec![];
        for frame in [init,host(1,preview_reply()),app(7,Method::Capabilities(Empty{})),app(8,Method::Capabilities(Empty{}))]{
            write_frame(&mut wire,&frame)?;ends.push(wire.len() as u64);
        }
        let flushed=Rc::new(Cell::new(0));
        let mut input=PhasedInput{wire:Cursor::new(wire),ends,flushed:flushed.clone()};
        let mut output=CapturedOutput{wire:vec![],flushed:flushed.clone()};
        serve(scope,&mut input,&mut output)?;
        assert_eq!(flushed.get(),4);
        let mut replies=output.wire.as_slice();
        assert_eq!(read_frame(&mut replies)?,Some(Frame{direction:Some(Direction::HostRequest(HostRequest{
            request_id:1,method:Some(preview_method())}))}));
        let first=read_frame(&mut replies)?.context("Missing initialize reply")?;
        let Some(Direction::ApplicationResponse(first))=first.direction else{panic!("Unexpected reply direction")};
        assert_eq!(first.request_id,7);
        let Some(Reply::Capabilities(caps))=first.result else{panic!("Missing capabilities")};
        assert_eq!(caps.host_pdf_preview,PreviewAvailability::Supported as i32);
        assert!(caps.library_read&&!caps.native_owner_rules_read&&!caps.native_research_owner&&!caps.mutation);
        let duplicate=read_frame(&mut replies)?.context("Missing duplicate response")?;
        assert_eq!(duplicate,reply(7,Err(RpcError::new(-32600,"Request ID must increase"))));
        let last=read_frame(&mut replies)?.context("Missing subsequent capabilities")?;
        assert_eq!(last,reply(8,Ok(Reply::Capabilities(caps))));
        assert!(read_frame(&mut replies)?.is_none());
        Ok(())
    }

    // An Initialize requesting a reverse preview is the only legal input.
    // If the server attempts a second read after a failed challenge write or
    // flush, the test must fail rather than quietly observing an EOF.
    struct InitialOnlyInput{wire:Cursor<Vec<u8>>}
    impl Read for InitialOnlyInput{
        fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
            assert!(self.wire.position()<(self.wire.get_ref().len() as u64),"read attempted after failed reverse output");
            self.wire.read(buf)
        }
    }
    struct FailedChallengeOutput{fail_flush:bool,wire:Vec<u8>,flush_attempted:bool}
    impl Write for FailedChallengeOutput{
        fn write(&mut self,buf:&[u8])->io::Result<usize>{
            if !self.fail_flush{return Err(io::Error::new(io::ErrorKind::BrokenPipe,"controlled reverse write failure"))}
            self.wire.extend_from_slice(buf);Ok(buf.len())
        }
        fn flush(&mut self)->io::Result<()>{
            self.flush_attempted=true;
            Err(io::Error::new(io::ErrorKind::BrokenPipe,"controlled reverse flush failure"))
        }
    }
    #[test]
    fn direct_serve_reverse_output_failure_propagates_before_any_reverse_read()->Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path().canonicalize()?.join("library");
        drop(litshop_core::Library::open(&root)?);
        let frame=app(9,Method::Initialize(Initialize{protocol_version:1,client_name:"output fault fixture".into(),
            host:Some(HostCapabilities{preview_capability:true,..Default::default()})}));
        let mut wire=vec![];write_frame(&mut wire,&frame)?;
        for fail_flush in [false,true]{
            let scope=ReadScope::open(&root,None)?;
            let mut input=InitialOnlyInput{wire:Cursor::new(wire.clone())};
            let mut output=FailedChallengeOutput{fail_flush,wire:vec![],flush_attempted:false};
            let failure=serve(scope,&mut input,&mut output).unwrap_err();
            assert_eq!(input.wire.position(),wire.len() as u64);
            assert_eq!(failure.downcast_ref::<io::Error>().map(io::Error::kind),Some(io::ErrorKind::BrokenPipe));
            assert_eq!(failure.to_string(),if fail_flush{"controlled reverse flush failure"}else{"controlled reverse write failure"});
            assert_eq!(output.flush_attempted,fail_flush);
            if fail_flush{
                // Bytes received by this sink are not a successful flush or
                // a delivered review. There must be no application reply.
                let mut written=output.wire.as_slice();
                assert_eq!(read_frame(&mut written)?,Some(Frame{direction:Some(Direction::HostRequest(HostRequest{
                    request_id:1,method:Some(preview_method())}))}));
                assert!(read_frame(&mut written)?.is_none());
            }else{assert!(output.wire.is_empty());}
        }
        Ok(())
    }

    #[test]
    fn direct_transport_reverse_rejects_eof_wrong_direction_id_and_truncation_without_extra_reply()->Result<()>{
        let challenge=Frame{direction:Some(Direction::HostRequest(HostRequest{request_id:3,method:Some(preview_method())}))};
        let mut wrong_id=vec![];write_frame(&mut wrong_id,&host(4,preview_reply()))?;
        let mut wrong_direction=vec![];write_frame(&mut wrong_direction,&app(3,Method::Capabilities(Empty{})))?;
        for (wire,expected) in [(vec![],Some("Exact reverse disconnected")),
            (wrong_id,Some("Exact reverse identity mismatch")),(wrong_direction,Some("Unexpected Host RPC direction")),
            (vec![0,0,0,2,0x0a],None)]{
            let mut input=wire.as_slice();let mut output=vec![];
            let err=DirectTransport{input:&mut input,output:&mut output}
                .reverse(3,preview_method(),"Exact reverse disconnected","Exact reverse identity mismatch").unwrap_err();
            if let Some(expected)=expected{assert_eq!(err.to_string(),expected)}
            let mut frames=output.as_slice();assert_eq!(read_frame(&mut frames)?,Some(challenge.clone()));
            assert!(read_frame(&mut frames)?.is_none());
        }
        let mut data=vec![];let unsolicited=host(1,preview_reply());write_frame(&mut data,&unsolicited)?;
        let mut input=data.as_slice();let mut output=vec![];
        let err=DirectTransport{input:&mut input,output:&mut output}.next_application().unwrap_err();
        assert_eq!(err.to_string(),"Unexpected RPC direction");assert!(output.is_empty());
        // The transport must not convert a valid Host error into approval
        // or a framing error: the existing dispatcher decides the result.
        let mut data=vec![];let error_reply=HostReply::Error(RpcError::new(-32602,"Fixture host declined"));
        write_frame(&mut data,&host(3,error_reply.clone()))?;
        let response=DirectTransport{input:data.as_slice(),output:Vec::new()}
            .reverse(3,preview_method(),"Exact reverse disconnected","Exact reverse identity mismatch")?;
        assert_eq!(response.result,Some(error_reply));
        Ok(())
    }
}
