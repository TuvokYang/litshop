//! Actual application client; run off the UI event loop. Timeout or cancel
//! kills the private owned daemon. No automatic reconnect/replay.
use crate::{
    application_request::Method, application_response::Result as Reply, frame::Direction,
    host_request::Method as HostMethod, host_response::Result as HostReply, *,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::BufReader,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
#[derive(Clone)]
pub struct AbortHandle(Arc<AtomicBool>);
impl AbortHandle {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
}
pub struct SpawnOptions {
    pub executable: PathBuf,
    pub library: PathBuf,
    pub research_base: Option<PathBuf>,
    pub client_name: String,
    pub timeout: Duration,
    /// Deliberate, reviewed application-only metadata writer authorization.
    /// Never turn this on just because a Core writer is available.
    pub metadata_writes: bool,
}
impl SpawnOptions {
    pub fn new(executable: PathBuf, library: PathBuf, client_name: impl Into<String>) -> Self {
        Self {
            executable,
            library,
            research_base: None,
            client_name: client_name.into(),
            timeout: Duration::from_secs(20),
            metadata_writes: false,
        }
    }
}
fn valid_agent_settings_view(view:&AgentSettingsProfiles,session:&str,can_review:bool)->bool{
    use std::collections::BTreeSet;
    let uuid=|v:&str|uuid::Uuid::parse_str(v).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==v);
    let safe=|v:&str,cap:usize|!v.trim().is_empty()&&v.len()<=cap&&!v.chars().any(char::is_control);
    let mut ids=BTreeSet::new();
    view.settings_session==session&&uuid(&view.view_id)&&view.role_review_available==can_review&&view.profiles.len()<=64
        &&view.profiles.iter().all(|p|safe(&p.id,64)&&p.id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')
            &&ids.insert(&p.id)&&p.revision>0&&safe(&p.name,256)&&p.roles.len()<=5
            &&p.roles.iter().all(|r|matches!(AgentSettingsRole::try_from(*r),Ok(AgentSettingsRole::Coordinator|AgentSettingsRole::Executor|AgentSettingsRole::Verifier|AgentSettingsRole::Writer|AgentSettingsRole::Reviewer)))
            &&p.roles.iter().collect::<BTreeSet<_>>().len()==p.roles.len()
            &&p.declared_provider.as_ref().is_none_or(|v|safe(v,64))
            &&p.context_budget.is_none_or(|n|n>0)
            &&matches!(AgentSettingsTransport::try_from(p.transport),Ok(AgentSettingsTransport::Native|AgentSettingsTransport::Xml|AgentSettingsTransport::Both))
            &&p.tool_count<=64
            &&[p.edit,p.delete,p.execute,p.external].iter().all(|m|matches!(AgentSettingsApprovalMode::try_from(*m),Ok(AgentSettingsApprovalMode::Manual|AgentSettingsApprovalMode::ScopedAuto|AgentSettingsApprovalMode::Reviewer))))
}
pub struct Client {
    child: Option<Child>,
    writer: Option<mpsc::SyncSender<Frame>>,
    reader: mpsc::Receiver<Result<Frame>>,
    write_worker: Option<JoinHandle<()>>,
    read_worker: Option<JoinHandle<()>>,
    abort: AbortHandle,
    timeout: Duration,
    next_id: u64,
    last_reverse_id:u64,
    host: Box<dyn HostBridge>,
    caps: Option<Capabilities>,
}
impl Client {
    pub fn connect(options: SpawnOptions) -> Result<Self> {
        Self::connect_with_host(options, Box::new(NoHost))
    }
    pub fn connect_with_host(options: SpawnOptions, host: Box<dyn HostBridge>) -> Result<Self> {
        Self::connect_with_host_and_progress_archive(options,host,None)
    }
    /// The archive base is a host-startup path only, never a protobuf
    /// parameter. Existing connect APIs deliberately opt out by default.
    pub fn connect_with_progress_archive(options:SpawnOptions,archive_base:PathBuf)->Result<Self>{
        Self::connect_with_host_and_progress_archive(options,Box::new(NoHost),Some(archive_base))
    }
    pub fn connect_with_host_and_progress_archive(options: SpawnOptions, host: Box<dyn HostBridge>,archive_base:Option<PathBuf>) -> Result<Self> {
        Self::connect_reviewed(options,host,archive_base,None)
    }
    /// Native local host call only, after explicit owner selection of the
    /// configuration directory and optional exact role review capability.
    /// Ordinary/default clients always pass None and cannot advertise owner
    /// settings. No provider launch or program permissions are implied.
    pub fn connect_with_agent_settings(options:SpawnOptions,host:Box<dyn HostBridge>,settings_root:PathBuf,allow_role_writes:bool)->Result<Self>{
        Self::connect_reviewed(options,host,None,Some((settings_root,allow_role_writes)))
    }
    fn connect_reviewed(options:SpawnOptions,host:Box<dyn HostBridge>,archive_base:Option<PathBuf>,settings:Option<(PathBuf,bool)>)->Result<Self>{
        ensure!(archive_base.as_ref().is_none_or(|p|p.is_absolute()&&options.research_base.is_some()),"Explicit reviewed research and archive bases required");
        let declared=host.capabilities();
        ensure!(settings.as_ref().is_none_or(|(p,write)|p.is_absolute()&&declared.agent_settings_owner&&(!*write||declared.agent_role_review)),"Explicit reviewed native settings host required");
        ensure!(
            options.executable.is_absolute()
                && options.library.is_absolute()
                && options
                    .research_base
                    .as_ref()
                    .is_none_or(|p| p.is_absolute()),
            "Explicit absolute executable and root paths required"
        );
        ensure!(
            !options.timeout.is_zero() && options.timeout <= Duration::from_secs(120),
            "Invalid RPC deadline"
        );
        let program = options
            .executable
            .canonicalize()
            .context("Reviewed application daemon unavailable")?;
        ensure!(
            program.is_file(),
            "Application daemon must be a regular file"
        );
        let mut command = Command::new(&program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            ensure!(
                program
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
                "Application daemon must be a native executable"
            );
            command.creation_flags(0x08000000);
        }
        command.arg("--library").arg(&options.library);
        if let Some(base) = &options.research_base {
            command.arg("--research-base").arg(base);
        }
        if let Some(base)=archive_base.as_ref(){
            command.arg("--research-progress-archive-base").arg(base);
        }
        if let Some((root,allow_role_writes))=&settings{
            command.arg("--agent-settings-root").arg(root);
            if *allow_role_writes{command.args(["--agent-role-writes","allow"]);}
        }
        if options.metadata_writes {
            command.args(["--metadata-writes", "allow"]);
        }
        command
            .current_dir(
                program
                    .parent()
                    .context("Daemon installation directory unavailable")?,
            )
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "LANG", "LC_ALL"] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        let mut child = command
            .spawn()
            .context("Could not start reviewed application daemon")?;
        let mut input = child.stdin.take().context("RPC input unavailable")?;
        let output = child.stdout.take().context("RPC output unavailable")?;
        let (writer, rx) = mpsc::sync_channel::<Frame>(1);
        let (tx, reader) = mpsc::sync_channel(4);
        let write_worker = thread::spawn(move || {
            while let Ok(frame) = rx.recv() {
                if write_frame(&mut input, &frame).is_err() {
                    break;
                }
            }
        });
        let read_worker = thread::spawn(move || {
            let mut stdout = BufReader::new(output);
            loop {
                match read_frame(&mut stdout) {
                    Ok(Some(frame)) => {
                        if tx.send(Ok(frame)).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = tx.send(Err(anyhow::anyhow!("Application daemon disconnected")));
                        break;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        let mut client = Self {
            child: Some(child),
            writer: Some(writer),
            reader,
            write_worker: Some(write_worker),
            read_worker: Some(read_worker),
            abort: AbortHandle(Arc::new(AtomicBool::new(false))),
            timeout: options.timeout,
            next_id: 1,
            last_reverse_id:0,
            host,
            caps: None,
        };
        // Native owner settings explicitly selected by the local startup
        // method only. Other active Host methods remain unavailable.
        let advertised = HostCapabilities {
            preview_capability: declared.preview_capability,
            agent_settings_owner:settings.is_some()&&declared.agent_settings_owner,
            agent_role_review:settings.as_ref().is_some_and(|(_,allow)|*allow)&&declared.agent_role_review,
            ..Default::default()
        };
        let caps = match client.request(Method::Initialize(Initialize {
            protocol_version: PROTOCOL_VERSION,
            client_name: options.client_name,
            host: Some(advertised),
        }))? {
            Reply::Capabilities(c) => c,
            _ => bail!("Expected application capabilities"),
        };
        ensure!(
            caps.protocol_version == PROTOCOL_VERSION
                && caps.library_read
                && caps.mutation == options.metadata_writes
                && caps.committed_event_poll == options.metadata_writes
                && (if options.metadata_writes {
                    uuid::Uuid::parse_str(&caps.owner_session).is_ok()
                } else {
                    caps.owner_session.is_empty()
                })
                && !caps.event_subscription
                && caps.agent_settings_owner==settings.is_some()
                && caps.agent_role_review==settings.as_ref().is_some_and(|(_,allow)|*allow)
                && (if caps.agent_settings_owner {
                    uuid::Uuid::parse_str(&caps.agent_settings_session).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==caps.agent_settings_session)
                }else{caps.agent_settings_session.is_empty()})
                && (!caps.research_progress_events||caps.research_progress)
                && (if caps.research_progress {
                    caps.research_read&&options.research_base.is_some()
                        && uuid::Uuid::parse_str(&caps.research_progress_session).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==caps.research_progress_session)
                        && (1..=crate::progress::MAX_VIEWS).contains(&caps.research_progress_max_views)
                        && (1..=crate::progress::MAX_PROGRESS_PAGE).contains(&caps.research_progress_max_page)
                        && (1..=crate::progress::IDLE_MS).contains(&caps.research_progress_idle_ms)
                }else{
                    caps.research_progress_session.is_empty()&&caps.research_progress_max_views==0
                        &&caps.research_progress_max_page==0&&caps.research_progress_idle_ms==0
                })
                && caps.max_frame_bytes == MAX_FRAME_BYTES as u32
                && caps.max_page == MAX_PAGE,
            "Unsupported application daemon capabilities"
        );
        client.caps = Some(caps);
        Ok(client)
    }
    pub fn capabilities(&self) -> &Capabilities {
        self.caps.as_ref().expect("initialized client")
    }
    pub fn abort_handle(&self) -> AbortHandle {
        self.abort.clone()
    }
    pub fn list(&mut self, p: ListItems) -> Result<ItemPage> {
        match self.request(Method::ListLibrary(p))? {
            Reply::ItemPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn search(&mut self, p: SearchItems) -> Result<ItemPage> {
        match self.request(Method::SearchLibrary(p))? {
            Reply::ItemPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn get(&mut self, p: GetItem) -> Result<ItemDetail> {
        match self.request(Method::GetItem(p))? {
            Reply::ItemDetail(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn research_list(&mut self, p: ListResearch) -> Result<ResearchPage> {
        match self.request(Method::ListResearch(p))? {
            Reply::ResearchPage(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    fn progress_session(&self)->Result<String>{
        let c=self.capabilities();
        ensure!(c.research_progress,"Research progress unavailable on this application daemon");
        Ok(c.research_progress_session.clone())
    }
    pub fn open_research_progress(&mut self,project_id:String,expected_project_generation:u64)->Result<ResearchProgressHeader>{
        let session=self.progress_session()?;
        match self.request(Method::OpenResearchProgress(OpenResearchProgress{progress_session:session,
            project_id:project_id.clone(),expected_project_generation}))?{
            Reply::ResearchProgressOpened(v) if v.scope.as_ref().is_some_and(|s|
                s.project_id==project_id&&s.project_generation==expected_project_generation&&
                uuid::Uuid::parse_str(&s.view_id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==s.view_id))=>Ok(v),
            _=>self.unexpected(),
        }
    }
    pub fn read_research_progress_page(&mut self,scope:ResearchProgressScope,selection:ResearchProgressSelection,
        cursor:Option<ResearchProgressCursor>,limit:u32)->Result<ResearchProgressPage>{
        let session=self.progress_session()?;
        ensure!((1..=self.capabilities().research_progress_max_page).contains(&limit),"Invalid research progress page limit");
        let offset=cursor.as_ref().map(|c|c.next_offset).unwrap_or(0);
        ensure!(cursor.as_ref().is_none_or(|c|c.view_id==scope.view_id&&c.selection.as_ref()==Some(&selection)),"Progress cursor belongs to another view or selection");
        let reply=self.request(Method::ReadResearchProgressPage(ReadResearchProgressPage{progress_session:session,
            scope:Some(scope.clone()),selection:Some(selection.clone()),cursor,limit}))?;
        let Reply::ResearchProgressPage(v)=reply else{return self.unexpected()};
        use research_progress_page::Rows;use research_progress_selection::Kind;
        let n=match (selection.kind.as_ref(),v.rows.as_ref()){
            (Some(Kind::Tasks(_)),Some(Rows::Tasks(r)))=>r.rows.len(),
            (Some(Kind::Todos(_)),Some(Rows::Todos(r)))=>r.rows.len(),
            (Some(Kind::Attempts(_)),Some(Rows::Attempts(r)))=>r.rows.len(),
            _=>return self.unexpected(),
        };
        let end=offset.checked_add(n as u32);
        if v.scope.as_ref()!=Some(&scope)||n>limit as usize||end.is_none_or(|e|e>v.total)
            ||match &v.next{
                Some(c)=>n==0||c.view_id!=scope.view_id||c.selection.as_ref()!=Some(&selection)||Some(c.next_offset)!=end||c.next_offset>=v.total,
                None=>end!=Some(v.total),
            }{
            return self.unexpected()
        }
        Ok(v)
    }
    /// Read a bounded actual event suffix, never the raw journal body.
    /// Callers advance the high-water mark only on a complete final page.
    pub fn read_research_progress_events(&mut self,scope:ResearchProgressScope,after_sequence:u64,limit:u32)->Result<ResearchProgressEventsPage>{
        ensure!(self.capabilities().research_progress_events&&(1..=self.capabilities().research_progress_max_page).contains(&limit)
            &&after_sequence<=scope.schedule_revision.unwrap_or(0),"Research progress events unavailable or invalid request");
        let session=self.progress_session()?;
        let reply=self.request(Method::ReadResearchProgressEvents(ReadResearchProgressEvents{progress_session:session,scope:Some(scope.clone()),after_sequence,limit}))?;
        let Reply::ResearchProgressEventsPage(v)=reply else{return self.unexpected()};
        let high=scope.schedule_revision.unwrap_or(0);
        let valid_id=|id:&str|uuid::Uuid::parse_str(id).is_ok_and(|u|!u.is_nil()&&u.to_string()==id);
        let mut previous=after_sequence.max(v.discarded_through);
        let rows_valid=v.events.iter().all(|row|{
            let valid=row.sequence>previous&&row.sequence<=high&&row.time_ms>0&&valid_id(&row.task_id)
                &&[row.attempt_id.as_deref(),row.parent_task_id.as_deref(),row.parent_attempt_id.as_deref(),row.todo_id.as_deref()].into_iter().flatten().all(valid_id)
                &&ResearchProgressEventKind::try_from(row.kind).is_ok_and(|k|k!=ResearchProgressEventKind::Unspecified)
                &&row.task_status.is_none_or(|status|ResearchTaskStatus::try_from(status).is_ok_and(|s|s!=ResearchTaskStatus::Unspecified))
                &&row.todo_status.is_none_or(|status|ResearchTodoStatus::try_from(status).is_ok_and(|s|s!=ResearchTodoStatus::Unspecified));
            previous=row.sequence;valid
        });
        if v.scope.as_ref()!=Some(&scope)||v.after_sequence!=after_sequence||v.high_water_sequence!=high
            ||v.discarded_through>high||v.history_gap!=(after_sequence<v.discarded_through)||v.events.len()>limit as usize||!rows_valid
            ||v.next_after_sequence.is_some_and(|n|n!=previous||v.events.len()!=limit as usize||n>=high){
            return self.unexpected();
        }
        Ok(v)
    }
    pub fn release_research_progress(&mut self,scope:ResearchProgressScope)->Result<()>{
        let session=self.progress_session()?;
        match self.request(Method::ReleaseResearchProgress(ReleaseResearchProgress{progress_session:session,scope:Some(scope)}))?{
            Reply::Completed(_)=>Ok(()),_=>self.unexpected(),
        }
    }
    pub fn review_metadata(&mut self, p: ReviewMetadataMutation) -> Result<MutationReview> {
        match self.request(Method::ReviewMetadata(p))? {
            Reply::MutationReview(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn commit_metadata(&mut self, p: CommitMetadataMutation) -> Result<MutationReceipt> {
        match self.request(Method::CommitMetadata(p))? {
            Reply::MutationReceipt(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn cancel_review(&mut self, p: CancelMutationReview) -> Result<()> {
        match self.request(Method::CancelReview(p))? {
            Reply::Completed(_) => Ok(()),
            _ => self.unexpected(),
        }
    }
    pub fn revoke_writer(&mut self, p: RevokeMetadataWriter) -> Result<()> {
        match self.request(Method::RevokeWriter(p))? {
            Reply::Completed(_) => {
                if let Some(c) = self.caps.as_mut() {
                    c.mutation = false;
                    c.committed_event_poll = false;
                    c.metadata_recovery = false;
                    c.owner_session.clear();
                }
                Ok(())
            }
            _ => self.unexpected(),
        }
    }
    pub fn poll_committed_events(&mut self, p: PollCommittedEvents) -> Result<CommittedEvents> {
        match self.request(Method::PollCommittedEvents(p))? {
            Reply::CommittedEvents(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn inspect_metadata_recovery(
        &mut self,
        p: InspectMetadataRecovery,
    ) -> Result<RecoveryStatus> {
        match self.request(Method::InspectMetadataRecovery(p))? {
            Reply::RecoveryStatus(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn review_metadata_recovery(
        &mut self,
        p: ReviewMetadataRecovery,
    ) -> Result<RecoveryReview> {
        match self.request(Method::ReviewMetadataRecovery(p))? {
            Reply::RecoveryReview(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn commit_metadata_recovery(
        &mut self,
        p: CommitMetadataRecovery,
    ) -> Result<RecoveryOutcome> {
        match self.request(Method::CommitMetadataRecovery(p))? {
            Reply::RecoveryOutcome(v) => Ok(v),
            _ => self.unexpected(),
        }
    }
    pub fn list_agent_settings_profiles(&mut self)->Result<AgentSettingsProfiles>{
        let caps=self.capabilities();
        ensure!(caps.agent_settings_owner,"Owner settings session not enabled");
        let session=caps.agent_settings_session.clone();
        let can_review=caps.agent_role_review;
        match self.request(Method::ListAgentSettingsProfiles(ListAgentSettingsProfiles{settings_session:session.clone()}))?{
            Reply::AgentSettingsProfiles(rows) if valid_agent_settings_view(&rows,&session,can_review)=>Ok(rows),
            _=>self.unexpected(),
        }
    }
    pub fn change_agent_settings_role(&mut self,request:ChangeAgentSettingsRole)->Result<AgentSettingsRoleResult>{
        let caps=self.capabilities();
        ensure!(caps.agent_role_review&&request.settings_session==caps.agent_settings_session,"Native owner role review unavailable");
        let session=request.settings_session.clone();
        let expected=request.clone();
        match self.request(Method::ChangeAgentSettingsRole(request))?{
            Reply::AgentSettingsRoleResult(result) if result.snapshot.as_ref().is_none_or(|s|
                valid_agent_settings_view(s,&session,true)&&(!result.applied||s.profiles.iter().any(|p|
                    p.id==expected.profile_id&&expected.expected_profile_revision.checked_add(1)==Some(p.revision)&&p.roles.contains(&expected.role)==expected.enabled)))=>Ok(result),
            _=>self.unexpected(),
        }
    }
    fn unexpected<T>(&mut self) -> Result<T> {
        self.stop();
        bail!("Unexpected typed application response")
    }
    fn request(&mut self, method: Method) -> Result<Reply> {
        let result = self.exchange(method);
        if result
            .as_ref()
            .err()
            .is_some_and(|e| e.downcast_ref::<RpcError>().is_none())
        {
            self.stop();
        }
        result
    }
    fn exchange(&mut self, method: Method) -> Result<Reply> {
        ensure!(
            self.child.is_some() && !self.abort.0.load(Ordering::Acquire),
            "Application RPC session canceled or closed"
        );
        let id = self.next_id;
        ensure!(
            id <= MAX_SAFE_ID,
            "Application request ID exhausted; reconnect"
        );
        self.next_id += 1;
        let initializing = matches!(method, Method::Initialize(_));
        let role_request=match &method{Method::ChangeAgentSettingsRole(request)=>Some(request.clone()),_=>None};
        let request = Frame {
            direction: Some(Direction::ApplicationRequest(ApplicationRequest {
                request_id: id,
                method: Some(method),
            })),
        };
        self.writer
            .as_ref()
            .context("Application RPC writer closed")?
            .try_send(request)
            .context("Application RPC writer unavailable")?;
        let start = Instant::now();
        let mut reverse_seen = false;
        let mut role_approved=None;
        loop {
            ensure!(
                !self.abort.0.load(Ordering::Acquire),
                "Application RPC session canceled"
            );
            let remaining = self
                .timeout
                .checked_sub(start.elapsed())
                .context("Application RPC deadline exceeded")?;
            let frame = match self
                .reader
                .recv_timeout(Duration::from_millis(40).min(remaining))
            {
                Ok(value) => value?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Application RPC output closed"),
            };
            match frame.direction {
                Some(Direction::HostRequest(reverse)) => {
                    ensure!(
                        !reverse_seen && self.last_reverse_id.checked_add(1)==Some(reverse.request_id),
                        "Unexpected reverse Host RPC ID"
                    );
                    reverse_seen = true;
                    self.last_reverse_id=reverse.request_id;
                    let result = match reverse.method {
                        Some(HostMethod::PreviewCapability(p))
                            if initializing && self.host.capabilities().preview_capability =>
                        {
                            match DocumentKind::try_from(p.kind) {
                                Ok(DocumentKind::Pdf) => HostReply::Preview(PreviewResult {
                                    availability: self.host.preview_capability(DocumentKind::Pdf)
                                        as i32,
                                }),
                                _ => HostReply::Error(RpcError::new(
                                    -32602,
                                    "Unsupported preview kind",
                                )),
                            }
                        }
                        Some(HostMethod::ReviewAgentSettingsRole(review)) if self.caps.as_ref().is_some_and(|c|c.agent_role_review)
                            &&role_request.as_ref()==review.requested.as_ref()&&role_request.is_some()
                            &&review.requested.as_ref().is_some_and(|r|r.enabled!=review.old_enabled)
                            &&uuid::Uuid::parse_str(&review.review_id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==review.review_id)
                            &&!review.profile_name.trim().is_empty()&&review.profile_name.len()<=256&&!review.profile_name.chars().any(char::is_control)=>{
                            let approved=self.host.review_agent_settings_role(&review);
                            role_approved=Some(approved);
                            HostReply::AgentSettingsRoleDecision(AgentSettingsRoleDecision{review_id:review.review_id,requested:review.requested,approved})
                        }
                        _ => HostReply::Error(RpcError::new(
                            -32601,
                            "Host operation unsupported in protocol v1",
                        )),
                    };
                    ensure!(
                        !self.abort.0.load(Ordering::Acquire),
                        "Application RPC session canceled"
                    );
                    ensure!(start.elapsed()<self.timeout,"Application RPC deadline exceeded during native review");
                    self.writer
                        .as_ref()
                        .context("Application RPC writer closed")?
                        .try_send(Frame {
                            direction: Some(Direction::HostResponse(HostResponse {
                                request_id: reverse.request_id,
                                result: Some(result),
                            })),
                        })
                        .context("Host response writer unavailable")?;
                }
                Some(Direction::ApplicationResponse(response)) => {
                    ensure!(
                        response.request_id == id,
                        "Mismatched application RPC response ID"
                    );
                    return match response.result {
                        Some(Reply::Error(e)) => Err(e.into()),
                        Some(Reply::AgentSettingsRoleResult(result)) if role_request.is_some()=>{
                            ensure!(role_approved.is_some()&&(!result.applied||role_approved==Some(true)),"Role result without exact native review");
                            Ok(Reply::AgentSettingsRoleResult(result))
                        },
                        Some(result) => Ok(result),
                        None => Err(anyhow::anyhow!("Missing application RPC result")),
                    };
                }
                _ => bail!("Unexpected application RPC direction"),
            }
        }
    }
    pub fn stop(&mut self) {
        self.abort.cancel();
        self.writer.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let (_, replacement) = mpsc::sync_channel(1);
        drop(std::mem::replace(&mut self.reader, replacement));
        if let Some(worker) = self.write_worker.take() {
            let _ = worker.join();
        }
        if let Some(worker) = self.read_worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}
