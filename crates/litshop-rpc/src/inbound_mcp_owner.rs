//! Read-only embedded MCP, managed by an explicitly enabled native owner
//! connection. This is NOT an OAuth server implementation or a public RPC.
//! OAuth still owns PKCE, tokens, grants, membership snapshots and audit.
//! The private inherited stdio host must perform real native confirmation.
//! A peer's capability assertion alone cannot enable this mode.
use crate::{inbound_mcp_entry::Value, roots::RootBinding, *};
use anyhow::{ensure, Result};
use litshop_mcp::{ApprovalRequest, CollectionScopeDetail, McpControl};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, sync_channel, Receiver, SyncSender},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

type Wire<T> = std::result::Result<T, RpcError>;
fn unavailable() -> RpcError {
    RpcError::new(-32090, "Owner inbound MCP was not enabled or is unavailable")
}
fn stale() -> RpcError {
    RpcError::new(-32091, "Inbound MCP review changed; refresh and review again")
}
fn invalid() -> RpcError {
    RpcError::new(-32602, "Invalid inbound MCP owner request")
}
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn resource(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mcp")
}

struct Pending {
    // Contains the browser request token. Never derive Serialize or return
    // this struct through RPC. Only the sanitized entry is projected.
    request: ApprovalRequest,
    reply: SyncSender<bool>,
    deadline: Instant,
}
type Inbox = Arc<Mutex<BTreeMap<String, Pending>>>;
fn reject_all(inbox: &Inbox) {
    if let Ok(mut pending) = inbox.lock() {
        for (_, p) in std::mem::take(&mut *pending) {
            let _ = p.reply.try_send(false);
        }
    }
}
fn collections(rows: &[CollectionScopeDetail]) -> Vec<InboundMcpCollection> {
    rows.iter()
        .map(|r| InboundMcpCollection {
            membership_key: r.membership_key.clone(),
            native_id: r.native_id.clone(),
            display_path: r.display_path.clone(),
            status: r.status.clone(),
        })
        .collect()
}
fn pending_entry(id: &str, request: &ApprovalRequest) -> InboundMcpEntry {
    InboundMcpEntry {
        id: id.into(),
        value: Some(Value::Pending(InboundMcpApproval {
            client_name: request.client_name.clone(),
            redirect_uri: request.redirect_uri.clone(),
            scope: request.scope.clone(),
            collections: collections(&request.collection_details),
            refresh_allowed: request.refresh_allowed,
            grant_expires_in_seconds: request.grant_expires_in,
            approved_items: request.approved_items as u64,
            attachment_read_allowed: request.attachment_read_allowed,
            client_registration_sha256:format!("{:x}",Sha256::digest(request.client_id.as_bytes())),
        })),
    }
}

enum Event {
    Ready(McpControl),
    Exited(bool),
}
struct Worker {
    stop: Arc<AtomicBool>,
    inbox: Inbox,
    events: Receiver<Event>,
    join: Option<JoinHandle<()>>,
    control: Option<McpControl>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        reject_all(&self.inbox);
        self.control.take();
        // The embedded server checks shutdown while waiting on its listener;
        // pending callback senders are drained before joining the worker.
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[derive(Clone)]
enum Selected {
    Pending,
    Grant(String), // native grant id, not surfaced to the stdio client
}
#[derive(Clone)]
struct Row {
    entry: InboundMcpEntry,
    selected: Selected,
}
struct View {
    id: String,
    state_revision: u64,
    rows: Vec<Row>,
}
pub(crate) struct Prepared {
    pub(crate) challenge: ReviewInboundMcpControl,
    selected: Option<Row>,
    state_revision: u64,
}
pub(crate) struct InboundMcpOwner {
    library: Arc<RootBinding>,
    store: Arc<RootBinding>,
    port: u16,
    session: String,
    active: bool,
    state: InboundMcpState,
    state_revision: u64,
    view: Option<View>,
    worker: Option<Worker>,
}
impl InboundMcpOwner {
    pub(crate) fn open(library: &Path, store: &Path, port: u16) -> Result<Self> {
        ensure!(port >= 1024, "MCP listener requires a fixed unprivileged loopback port");
        let library = Arc::new(RootBinding::open(library)?);
        library.verify_projection()?;
        let store = Arc::new(RootBinding::open(store)?);
        ensure!(
            !store.path().starts_with(library.path()) && !library.path().starts_with(store.path()),
            "MCP authorization directory must be separate"
        );
        // No socket, OAuth store, client lookup or authorization before an
        // actual owner-confirmed Start operation.
        Ok(Self {
            library, store, port, session: new_id(), active: false,
            state: InboundMcpState::Stopped, state_revision: 0, view: None, worker: None,
        })
    }
    pub(crate) fn activate(&mut self, host: Option<&HostCapabilities>) {
        self.active = host.is_some_and(|h| h.inbound_mcp_review);
    }
    pub(crate) fn active(&self) -> bool { self.active }
    pub(crate) fn session(&self) -> &str {
        if self.active { &self.session } else { "" }
    }
    fn verify(&self) -> Result<()> {
        self.library.verify_projection()?;
        self.store.verify()
    }
    fn state(&mut self, state: InboundMcpState) -> Wire<()> {
        self.state = state;
        self.state_revision = self.state_revision.checked_add(1).ok_or_else(unavailable)?;
        self.view = None;
        Ok(())
    }
    fn poll(&mut self) -> Wire<()> {
        if self.verify().is_err() {
            self.worker.take();
            self.active = false;
            self.view = None;
            return Err(unavailable());
        }
        let mut next = None;
        if let Some(worker) = self.worker.as_mut() {
            loop {
                match worker.events.try_recv() {
                    Ok(Event::Ready(control)) => {
                        worker.control = Some(control);
                        // Bound but the durable read-audit writer may still be starting.
                    }
                    Ok(Event::Exited(ok)) => {
                        next = Some(if ok { InboundMcpState::Stopped } else { InboundMcpState::Failed });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        next = Some(InboundMcpState::Failed);
                        break;
                    }
                }
            }
            if self.state==InboundMcpState::Starting&&next.is_none()&&worker.control.as_ref().is_some_and(|c|c.owner_ready()){
                next=Some(InboundMcpState::Running);
            }
            if worker.control.as_ref().is_some_and(|c| !c.owner_available())
                && next != Some(InboundMcpState::Stopped)
            {
                next = Some(InboundMcpState::Failed);
            }
        }
        if let Some(state) = next {
            if state != InboundMcpState::Running { self.worker.take(); }
            self.state(state)?;
        }
        Ok(())
    }
    fn guard(&mut self, session: &str) -> Wire<()> {
        if !self.active || session != self.session { return Err(unavailable()); }
        self.poll()
    }
    fn start(&mut self) -> Wire<()> {
        if self.worker.is_some() { return Err(stale()); }
        self.verify().map_err(|_| unavailable())?;
        let stop = Arc::new(AtomicBool::new(false));
        let inbox: Inbox = Default::default();
        let (events, receiver) = channel();
        let library = self.library.clone();
        let store = self.store.clone();
        let worker_stop = stop.clone();
        let callback_stop = stop.clone();
        let callback_inbox = inbox.clone();
        let exit_inbox=inbox.clone();
        let approve_library = library.clone();
        let approve_store = store.clone();
        let guard_library=library.clone();
        let guard_store=store.clone();
        let ready = events.clone();
        let port = self.port;
        let join = std::thread::Builder::new().name("litshop-mcp-native-owner".into()).spawn(move || {
            let result = litshop_mcp::serve_controlled_with_store_checked(
                library.path(), ([127, 0, 0, 1], port).into(),
                worker_stop.clone(), store.path(),
                move || { guard_library.verify_projection()?; guard_store.verify() },
                move |request| {
                    if callback_stop.load(Ordering::Acquire) || approve_library.verify_projection().is_err()
                        || approve_store.verify().is_err() || !request.write_scopes.is_empty()
                        || request.resource != resource(port)
                    { return false; }
                    let ttl = Duration::from_secs(request.expires_in.min(180));
                    let (reply, answer) = sync_channel(1);
                    let id = format!("p:{}", new_id());
                    if let Ok(mut pending) = callback_inbox.lock() {
                        if callback_stop.load(Ordering::Acquire) || pending.len() >= 16 { return false; }
                        pending.insert(id.clone(), Pending { request, reply, deadline: Instant::now()+ttl });
                    } else { return false; }
                    let approved = answer.recv_timeout(ttl).unwrap_or(false);
                    if let Ok(mut pending) = callback_inbox.lock() { pending.remove(&id); }
                    approved && !callback_stop.load(Ordering::Acquire)
                        && approve_library.verify_projection().is_ok() && approve_store.verify().is_ok()
                },
                move |control| { let _ = ready.send(Event::Ready(control)); },
            );
            worker_stop.store(true, Ordering::Release);
            reject_all(&exit_inbox);
            let _ = events.send(Event::Exited(result.is_ok()));
        }).map_err(|_| unavailable())?;
        self.worker = Some(Worker { stop, inbox, events: receiver, join: Some(join), control: None });
        self.state(InboundMcpState::Starting)
    }

    fn rows(&self) -> Wire<Vec<Row>> {
        if self.state!=InboundMcpState::Running{return Ok(vec![])}
        let Some(worker) = &self.worker else { return Ok(vec![]) };
        let Some(control) = &worker.control else { return Ok(vec![]) };
        if !control.owner_available() { return Err(unavailable()); }
        let mut rows = vec![];
        // The native callback does not take the OAuth lock while inserting
        // or waiting on this inbox. Expired/invalidated consent is omitted.
        {
            let pending = worker.inbox.lock().map_err(|_| unavailable())?;
            for (id, p) in pending.iter() {
                if Instant::now() < p.deadline && control.owner_approval_waiting(&p.request.request_id) {
                    rows.push(Row { entry: pending_entry(id, &p.request), selected: Selected::Pending });
                }
            }
        }
        for grant in control.authorizations() {
            let id = format!("g:{:x}", Sha256::digest(grant.family_id.as_bytes()));
            rows.push(Row { entry: InboundMcpEntry {
                id,
                value: Some(Value::Grant(InboundMcpGrant {
                    client_name: grant.client_name,
                    scope: grant.scope,
                    collections: collections(&grant.collection_details),
                    expires_unix_seconds: grant.expires,
                    revoked: grant.revoked,
                    client_registration_sha256:format!("{:x}",Sha256::digest(grant.client_id.as_bytes())),
                })),
            }, selected: Selected::Grant(grant.family_id) });
        }
        if !control.owner_available() { return Err(unavailable()); }
        rows.sort_by(|a,b| a.entry.id.cmp(&b.entry.id));
        Ok(rows)
    }
    pub(crate) fn status(&mut self, request: InboundMcpStatusRequest) -> Wire<InboundMcpStatus> {
        use prost::Message;
        self.guard(&request.owner_session)?;
        if !(1..=16).contains(&request.limit) || request.after_id.len()>80
            || request.after_id.chars().any(char::is_control) { return Err(invalid()); }
        let rows = self.rows()?;
        let pending_count = rows.iter().filter(|r| matches!(r.selected, Selected::Pending)).count() as u32;
        let grant_count = rows.len() as u32 - pending_count;
        let mut page = vec![];
        let mut bytes = 0usize;
        let mut next_after_id = String::new();
        for row in rows.into_iter().filter(|r| r.entry.id > request.after_id) {
            // No silently truncated scope; leave sufficient framing and
            // reverse-review headroom. Oversize individual entries fail closed.
            let size = row.entry.encoded_len().saturating_add(32);
            if size > MAX_FRAME_BYTES/2 { return Err(unavailable()); }
            if page.len() >= request.limit as usize || bytes.saturating_add(size)>MAX_FRAME_BYTES/2 {
                next_after_id = page.last().map(|r: &Row|r.entry.id.clone()).ok_or_else(unavailable)?;
                break;
            }
            bytes+=size; page.push(row);
        }
        let view_id = new_id();
        let reply = InboundMcpStatus {
            owner_session: self.session.clone(), view_id: view_id.clone(),
            state: self.state as i32, resource: resource(self.port),
            entries: page.iter().map(|r|r.entry.clone()).collect(),
            next_after_id, pending_count, grant_count,
        };
        self.view = Some(View { id:view_id, state_revision: self.state_revision, rows:page });
        Ok(reply)
    }
    fn check_row(&self, row: &Row) -> Wire<()> {
        let current = self.rows()?.into_iter().find(|r|r.entry.id==row.entry.id).ok_or_else(stale)?;
        if current.entry != row.entry { return Err(stale()); }
        match (&current.selected,&row.selected) {
            (Selected::Pending,Selected::Pending)=>Ok(()),
            (Selected::Grant(a),Selected::Grant(b)) if a==b=>Ok(()),
            _=>Err(stale()),
        }
    }
    pub(crate) fn prepare(&mut self, request: InboundMcpControlRequest) -> Wire<Prepared> {
        self.guard(&request.owner_session)?;
        let op=InboundMcpOperation::try_from(request.operation).map_err(|_| invalid())?;
        let view = self.view.take().ok_or_else(stale)?;
        if view.id != request.view_id || view.state_revision != self.state_revision { return Err(stale()); }
        let row = match op {
            InboundMcpOperation::Start if request.target_id.is_empty() && self.worker.is_none()=>None,
            InboundMcpOperation::Stop if request.target_id.is_empty() && self.worker.is_some()=>None,
            InboundMcpOperation::Approve|InboundMcpOperation::Deny|InboundMcpOperation::Revoke=>{
                let row=view.rows.into_iter().find(|r|r.entry.id==request.target_id).ok_or_else(stale)?;
                match (&row.entry.value, op) {
                    (Some(Value::Pending(_)), InboundMcpOperation::Approve|InboundMcpOperation::Deny)=>{},
                    (Some(Value::Grant(g)), InboundMcpOperation::Revoke) if !g.revoked=>{},
                    _=>return Err(invalid()),
                }
                self.check_row(&row)?;Some(row)
            },
            _=>return Err(stale()),
        };
        Ok(Prepared {
            challenge: ReviewInboundMcpControl { review_id:new_id(), requested:Some(request),
                resource:resource(self.port), entry:row.as_ref().map(|r|r.entry.clone()) },
            selected:row,state_revision:self.state_revision,
        })
    }
    pub(crate) fn finish(&mut self, prepared: Prepared, decision: InboundMcpControlDecision) -> Wire<InboundMcpControlResult> {
        let req=prepared.challenge.requested.as_ref().ok_or_else(invalid)?;
        // Exact daemon-issued challenge, no boolean-only approval and no
        // second use of an old view. The synchronous reverse frame is consumed.
        if decision.reviewed.as_ref()!=Some(&prepared.challenge) { return Err(stale()); }
        self.guard(&req.owner_session)?;
        if self.state_revision!=prepared.state_revision { return Err(stale()); }
        if !decision.confirmed { return Ok(InboundMcpControlResult { accepted:false }); }
        if let Some(row)=&prepared.selected { self.check_row(row)?; }
        match InboundMcpOperation::try_from(req.operation).map_err(|_|invalid())? {
            InboundMcpOperation::Start=>self.start()?,
            InboundMcpOperation::Stop=>{
                self.worker.take();
                self.state(InboundMcpState::Stopped)?;
            }
            InboundMcpOperation::Approve|InboundMcpOperation::Deny=>{
                let worker=self.worker.as_ref().ok_or_else(stale)?;
                let control=worker.control.as_ref().ok_or_else(stale)?;
                let mut pending=worker.inbox.lock().map_err(|_| unavailable())?;
                let p=pending.get(&req.target_id).ok_or_else(stale)?;
                if Instant::now()>=p.deadline || !control.owner_approval_waiting(&p.request.request_id)
                    || pending_entry(&req.target_id,&p.request)!=prepared.selected.as_ref().ok_or_else(stale)?.entry {
                    return Err(stale());
                }
                let p=pending.remove(&req.target_id).ok_or_else(stale)?;
                p.reply.try_send(req.operation==InboundMcpOperation::Approve as i32).map_err(|_|stale())?;
            }
            InboundMcpOperation::Revoke=>{
                let worker=self.worker.as_ref().ok_or_else(stale)?;
                let control=worker.control.as_ref().ok_or_else(stale)?;
                let Some(Selected::Grant(id))=prepared.selected.as_ref().map(|r|&r.selected) else{return Err(stale())};
                control.revoke_family(id).map_err(|_| unavailable())?;
            }
            _=>return Err(invalid()),
        }
        Ok(InboundMcpControlResult { accepted:true })
    }
}
