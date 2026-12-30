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
pub struct Client {
    child: Option<Child>,
    writer: Option<mpsc::SyncSender<Frame>>,
    reader: mpsc::Receiver<Result<Frame>>,
    write_worker: Option<JoinHandle<()>>,
    read_worker: Option<JoinHandle<()>>,
    abort: AbortHandle,
    timeout: Duration,
    next_id: u64,
    host: Box<dyn HostBridge>,
    caps: Option<Capabilities>,
}
impl Client {
    pub fn connect(options: SpawnOptions) -> Result<Self> {
        Self::connect_with_host(options, Box::new(NoHost))
    }
    pub fn connect_with_host(options: SpawnOptions, host: Box<dyn HostBridge>) -> Result<Self> {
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
            host,
            caps: None,
        };
        let declared = client.host.capabilities();
        // v1 only implements previewCapability; do not let an adapter
        // accidentally claim other active host execution methods.
        let advertised = HostCapabilities {
            preview_capability: declared.preview_capability,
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
                        !reverse_seen && reverse.request_id == 1,
                        "Unexpected reverse Host RPC ID"
                    );
                    reverse_seen = true;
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
                        _ => HostReply::Error(RpcError::new(
                            -32601,
                            "Host operation unsupported in protocol v1",
                        )),
                    };
                    ensure!(
                        !self.abort.0.load(Ordering::Acquire),
                        "Application RPC session canceled"
                    );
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
