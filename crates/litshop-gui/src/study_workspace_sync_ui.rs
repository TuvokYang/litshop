//! Separate owner-bound workspace Sync/Restore operation; no ACP grants,
//! literature sync credentials, automatic network operations, or active-tree
//! replacement. Only explicit approvals launch blocking workers.
use super::*;
use crate::owned_dialog::{self, DialogSpec};
use gpui_component::Disableable;
use litshop_research::workspace_sync_service::{
    FreshWorkspaceBindingReview, FreshWorkspaceCandidate, WorkspaceOperationHandle,
    WorkspaceOperationState, WorkspaceOperationStatus, WorkspaceRemoteSession,
    WorkspaceRestoreOperation, WorkspaceUploadOperation,
};
use litshop_sync::workspace_webdav::{
    WorkspacePublication, WorkspaceSnapshotManifest, WorkspaceSnapshotRef, WorkspaceTransferPhase,
};
use std::{
    collections::BTreeSet,
    sync::{mpsc, Arc},
    time::Duration,
};
#[path = "study_workspace_sync_controller.rs"]
mod controller;
use controller::{Binding, Scan};

const PAGE: usize = 18;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sync,
    Restore,
}
enum Operation {
    Upload(WorkspaceUploadOperation),
    Restore(WorkspaceRestoreOperation),
}
impl Operation {
    fn handle(&self) -> WorkspaceOperationHandle {
        match self {
            Self::Upload(o) => o.handle(),
            Self::Restore(o) => o.handle(),
        }
    }
    fn inventory(&self) -> &WorkspaceSnapshotManifest {
        match self {
            Self::Upload(o) => o.inventory(),
            Self::Restore(o) => o.inventory(),
        }
    }
}
enum Reply {
    Connected(Result<Arc<WorkspaceRemoteSession>>),
    Head(Result<Option<WorkspaceRestoreOperation>>),
    Scanned(Result<Scan>),
    Prepared(Result<WorkspaceUploadOperation>),
    Published(WorkspaceUploadOperation, Option<WorkspacePublication>),
    Staged(
        WorkspaceRestoreOperation,
        Option<FreshWorkspaceBindingReview>,
    ),
    Retained(WorkspaceRestoreOperation, Option<FreshWorkspaceCandidate>),
}
struct WorkspaceSyncDialog {
    binding: Binding,
    workspace_path: PathBuf,
    mode: Mode,
    url: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    chunk: Entity<InputState>,
    remote: Option<Arc<WorkspaceRemoteSession>>,
    checked: bool,
    head: Option<WorkspaceSnapshotRef>,
    restore: Option<WorkspaceRestoreOperation>,
    scan: Option<Scan>,
    selected: BTreeSet<String>,
    page: usize,
    operation: Option<Operation>,
    active_inventory: Option<WorkspaceSnapshotManifest>,
    handle: Option<WorkspaceOperationHandle>,
    status: Option<WorkspaceOperationStatus>,
    staged: Option<FreshWorkspaceBindingReview>,
    retained: Option<FreshWorkspaceCandidate>,
    pending: Option<mpsc::Receiver<Reply>>,
    error: Option<&'static str>,
}
fn t(key: &str) -> &'static str {
    i18n::text(key)
}
fn field(label: &str, entity: &Entity<InputState>, disabled: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().text_xs().text_color(rgb(ds::MUTED)).child(t(label)))
        .child(Input::new(entity).disabled(disabled))
}
fn action(id: &'static str, key: &str, enabled: bool) -> Stateful<Div> {
    button(id, i18n::action(key)).when(!enabled, |el| el.opacity(0.42))
}
fn kv(key: &str, value: impl Into<SharedString>) -> Div {
    let value = value.into();
    let tip = value.clone();
    div()
        .flex()
        .items_center()
        .gap_2()
        .min_w_0()
        .child(
            div()
                .w(px(96.))
                .flex_shrink_0()
                .text_xs()
                .text_color(rgb(ds::MUTED))
                .truncate()
                .child(i18n::compact(key)),
        )
        .child(
            div()
                .id(SharedString::from(format!("workspace-sync-kv-{key}")))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .child(value)
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, cx)
                }),
        )
}
fn bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.2} MiB", n as f64 / (1024. * 1024.))
    } else if n >= 1024 {
        format!("{:.2} KiB", n as f64 / 1024.)
    } else {
        format!("{n} B")
    }
}
fn phase_key(phase: WorkspaceTransferPhase) -> &'static str {
    use WorkspaceTransferPhase::*;
    match phase {
        CheckHead => "workspace.sync.phase.head",
        VerifyParent => "workspace.sync.phase.parent",
        PrepareRemote => "workspace.sync.phase.prepare",
        UploadChunks => "workspace.sync.phase.upload",
        PublishManifest => "workspace.sync.phase.manifest",
        VerifyCandidate => "workspace.sync.phase.verify",
        CommitHead => "workspace.sync.phase.commit",
        ConfirmPublished => "workspace.sync.phase.reconcile",
        DownloadManifest => "workspace.sync.phase.manifest",
        DownloadFiles => "workspace.sync.phase.download",
        VerifyStage => "workspace.sync.phase.stage",
    }
}
fn state_key(state: WorkspaceOperationState) -> &'static str {
    use WorkspaceOperationState::*;
    match state {
        AwaitingApproval => "workspace.sync.state.review",
        Running => "workspace.sync.state.running",
        CancelRequested => "workspace.sync.state.cancel-requested",
        Cancelled => "workspace.sync.state.cancelled",
        RetryableFailure => "workspace.sync.state.retry",
        ReconciliationRequired => "workspace.sync.state.reconcile",
        SourceReviewExpired => "workspace.sync.state.expired",
        Abandoned => "workspace.sync.state.abandoned",
        Published => "workspace.sync.state.published",
        AwaitingBindingReview => "workspace.sync.state.staged",
        RetainingFreshWorkspace => "workspace.sync.state.retaining",
        RetainedFreshWorkspace => "workspace.sync.state.retained",
    }
}
fn retryable(state: WorkspaceOperationState) -> bool {
    matches!(
        state,
        WorkspaceOperationState::AwaitingApproval
            | WorkspaceOperationState::Cancelled
            | WorkspaceOperationState::RetryableFailure
            | WorkspaceOperationState::ReconciliationRequired
    )
}
impl WorkspaceSyncDialog {
    fn new(binding: Binding, workspace_path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            binding,
            workspace_path,
            mode: Mode::Sync,
            url: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://example.org/dav/workspaces/")
            }),
            user: cx.new(|cx| InputState::new(window, cx)),
            password: cx.new(|cx| InputState::new(window, cx).masked(true)),
            chunk: cx.new(|cx| InputState::new(window, cx).default_value("64")),
            remote: None,
            checked: false,
            head: None,
            restore: None,
            scan: None,
            selected: BTreeSet::new(),
            page: 0,
            operation: None,
            active_inventory: None,
            handle: None,
            status: None,
            staged: None,
            retained: None,
            pending: None,
            error: None,
        }
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn start(&mut self, job: impl FnOnce() -> Reply + Send + 'static, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.error = None;
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("reviewed-workspace-sync".into())
            .spawn(move || {
                let _ = tx.send(job());
            })
            .is_err()
        {
            self.error = Some("workspace.sync.error.worker");
            self.active_inventory = None;
            self.refresh_status(cx);
            cx.notify();
            return;
        }
        self.pending = Some(rx);
        cx.notify();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| loop {
            executor.timer(Duration::from_millis(80)).await;
            let current = weak.update(cx, |this, cx| this.poll(cx));
            if !matches!(current, Ok(true)) {
                break;
            }
        })
        .detach();
    }
    fn refresh_status(&mut self, cx: &mut Context<Self>) {
        let latest = self.handle.as_ref().and_then(|h| h.status().ok());
        if latest != self.status {
            self.status = latest;
            cx.notify();
        }
    }
    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        self.refresh_status(cx);
        let Some(rx) = self.pending.as_ref() else {
            return false;
        };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                self.error = Some("workspace.sync.error.worker");
                cx.notify();
                return false;
            }
        };
        self.pending = None;
        self.active_inventory = None;
        match reply {
            Reply::Connected(Ok(remote)) => {
                self.remote = Some(remote);
            }
            Reply::Connected(Err(_)) => self.error = Some("workspace.sync.error.connection"),
            Reply::Head(Ok(restore)) => {
                self.checked = true;
                self.head = restore.as_ref().map(|o| o.snapshot().clone());
                self.restore = restore;
                self.page = 0;
            }
            Reply::Head(Err(_)) => {
                self.checked = false;
                self.error = Some("workspace.sync.error.head");
            }
            Reply::Scanned(Ok(scan)) => {
                self.scan = Some(scan);
                self.selected.clear();
                self.page = 0;
            }
            Reply::Scanned(Err(_)) => self.error = Some("workspace.sync.error.scan"),
            Reply::Prepared(Ok(op)) => {
                self.handle = Some(op.handle());
                self.operation = Some(Operation::Upload(op));
                self.page = 0;
            }
            Reply::Prepared(Err(_)) => self.error = Some("workspace.sync.error.capture"),
            Reply::Published(op, receipt) => {
                let status = op.handle().status().ok();
                if controller::accept_publication_head(
                    &mut self.head,
                    receipt.as_ref(),
                    status.as_ref(),
                    op.inventory().workspace_id,
                    op.inventory().revision_id,
                ) {
                    // The old restore preview was for the preflight HEAD.
                    // Never reuse it after a verified publication.
                    self.checked = true;
                    self.restore = None;
                } else {
                    self.error = Some("workspace.sync.error.operation");
                }
                self.operation = Some(Operation::Upload(op));
            }
            Reply::Staged(op, review) => {
                self.operation = Some(Operation::Restore(op));
                self.staged = review;
                if self.staged.is_none() {
                    self.error = Some("workspace.sync.error.operation");
                }
            }
            Reply::Retained(op, candidate) => {
                self.operation = Some(Operation::Restore(op));
                self.retained = candidate;
                self.staged = None;
                if self.retained.is_none() {
                    self.error = Some("workspace.sync.error.retain");
                }
            }
        }
        self.refresh_status(cx);
        if self
            .status
            .as_ref()
            .is_some_and(|status| status.state == WorkspaceOperationState::Cancelled)
        {
            self.error = None;
        }
        cx.notify();
        false
    }
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.remote.is_some() {
            return;
        }
        let url = self.url.read(cx).value().to_string();
        let user = self.user.read(cx).value().to_string();
        let pass = self.password.read(cx).value().to_string();
        if url.trim().is_empty() || user.is_empty() != pass.is_empty() {
            self.error = Some("workspace.sync.error.connection");
            cx.notify();
            return;
        }
        // Drop whole entities (including their private undo buffers). No
        // credentials go in the connection review, logs or persisted setup.
        self.password = cx.new(|cx| InputState::new(window, cx).masked(true));
        self.user = cx.new(|cx| InputState::new(window, cx));
        let binding = self.binding.clone();
        self.start(
            move || Reply::Connected(binding.endpoint(url.trim(), &user, &pass)),
            cx,
        );
    }
    fn check_head(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.operation.is_some() {
            return;
        }
        let Some(remote) = self.remote.clone() else {
            return;
        };
        self.checked = false;
        self.head = None;
        self.restore = None;
        let binding = self.binding.clone();
        self.start(
            move || {
                Reply::Head(
                    binding
                        .open()
                        .and_then(|_| remote.review_restore(binding.id, None, true)),
                )
            },
            cx,
        );
    }
    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.operation.is_some() || !self.checked {
            return;
        }
        let binding = self.binding.clone();
        self.start(move || Reply::Scanned(controller::scan(&binding)), cx);
    }
    fn prepare(&mut self, cx: &mut Context<Self>) {
        if self.busy() || self.operation.is_some() || !self.checked {
            return;
        }
        let (Some(remote), Some(scan)) = (self.remote.clone(), self.scan.clone()) else {
            return;
        };
        let Ok(chunk) = self.chunk.read(cx).value().trim().parse::<usize>() else {
            self.error = Some("workspace.sync.error.chunk");
            cx.notify();
            return;
        };
        if !(8..=256).contains(&chunk) || self.selected.is_empty() {
            self.error = Some("workspace.sync.error.chunk");
            cx.notify();
            return;
        }
        let binding = self.binding.clone();
        let selected = self.selected.clone();
        let parent = self.head.clone();
        self.start(
            move || {
                Reply::Prepared(controller::prepare(
                    &binding, remote, &scan, &selected, chunk, parent,
                ))
            },
            cx,
        );
    }
    fn run(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.operation.is_none() && self.mode == Mode::Restore {
            if let Some(op) = self.restore.take() {
                self.handle = Some(op.handle());
                self.operation = Some(Operation::Restore(op));
            }
        }
        let Some(op) = self.operation.take() else {
            return;
        };
        let handle = op.handle();
        let Ok(status) = handle.status() else {
            self.operation = Some(op);
            return;
        };
        if !retryable(status.state) {
            self.operation = Some(op);
            return;
        }
        self.active_inventory = Some(op.inventory().clone());
        self.handle = Some(handle);
        self.status = Some(status.clone());
        let id = status.operation_id;
        match op {
            Operation::Upload(mut op) => self.start(
                move || {
                    let receipt = op.execute(id, true).ok();
                    Reply::Published(op, receipt)
                },
                cx,
            ),
            Operation::Restore(mut op) => self.start(
                move || {
                    let review = op.execute(id, true).ok();
                    Reply::Staged(op, review)
                },
                cx,
            ),
        }
    }
    fn retain(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(review) = self.staged.clone() else {
            return;
        };
        let Some(Operation::Restore(mut op)) = self.operation.take() else {
            return;
        };
        self.start(
            move || {
                let result = op.retain(&review, true).ok();
                Reply::Retained(op, result)
            },
            cx,
        );
    }
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        // The caller can deliberately revise the reviewed endpoint/selection.
        // Never secretly replace a pending operation or adopt a remote HEAD.
        let mode = self.mode;
        let binding = self.binding.clone();
        let endpoint = self
            .remote
            .as_ref()
            .map(|remote| remote.review().endpoint().to_owned())
            .unwrap_or_default();
        let workspace_path=self.workspace_path.clone();
        *self = Self::new(binding, workspace_path, window, cx);
        self.url
            .update(cx, |state, cx| state.set_value(endpoint, window, cx));
        self.mode = mode;
        cx.notify();
    }
    fn change_page(&mut self, delta: isize, total: usize, cx: &mut Context<Self>) {
        let max = total.div_ceil(PAGE).max(1) - 1;
        self.page = self.page.saturating_add_signed(delta).min(max);
        cx.notify();
    }
    fn pager(&self, total: usize, cx: &mut Context<Self>) -> Div {
        let pages = total.div_ceil(PAGE).max(1);
        let current = self.page.min(pages - 1);
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!(
                "{}/{}",
                current + 1,
                pages
            )))
            .child(div().flex_1())
            .children((current > 0).then(|| {
                ds::chat_action(
                    "ws-sync-prev",
                    "chevron-left",
                    i18n::action("study.previous"),
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.change_page(-1, total, cx)))
            }))
            .children((current + 1 < pages).then(|| {
                ds::chat_action(
                    "ws-sync-next",
                    "chevron-right",
                    i18n::action("study.next"),
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.change_page(1, total, cx)))
            }))
    }
    fn selection(&self, scan: &Scan, cx: &mut Context<Self>) -> Div {
        let total = scan.rows.len();
        let current = self.page.min(total.div_ceil(PAGE).max(1) - 1);
        let editable = !self.busy();
        div().flex().flex_col().gap_2().min_h_0()
            .child(div().flex().items_center().gap_2().child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD)
                .child(format!("{} {}/{}",t("workspace.sync.selected"),self.selected.len(),total)))
                .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} {}",t("workspace.sync.excluded"),scan.excluded))).child(div().flex_1())
                .children(editable.then(||action("ws-select-all","workspace.sync.select-all",true).on_click(cx.listener(|this,_,_,cx|{
                    if let Some(scan)=&this.scan{this.selected=scan.rows.iter().map(|r|r.path.as_str().to_owned()).collect();cx.notify();}
                }))))
                .children(editable.then(||action("ws-select-none","workspace.sync.select-none",true).on_click(cx.listener(|this,_,_,cx|{this.selected.clear();cx.notify();})))))
            .children(scan.limited.then(||div().text_xs().text_color(rgb(ds::DANGER)).child(t("workspace.sync.scan-limited"))))
            .child(div().id("ws-sync-selection-list").h(px(230.)).overflow_y_scroll().border_1().border_color(rgb(ds::LINE)).rounded_md()
                .children(scan.rows.iter().skip(current*PAGE).take(PAGE).enumerate().map(|(i,row)|{
                    let path=row.path.as_str().to_owned();let picked=self.selected.contains(&path);let tip:SharedString=approval_visible(&path).into();
                    let row_view=div().id(("ws-select-row",current*PAGE+i)).h(px(28.)).px_2().flex().items_center().gap_2()
                        .child(div().size(px(15.)).rounded_sm().border_1().border_color(rgb(if picked{ds::ACCENT}else{ds::LINE}))
                            .flex().items_center().justify_center().children(picked.then(||ds::icon("check",ds::ACCENT,12.))))
                        .child(ds::icon(if row.dependency_link.is_some(){"link"}else if row.kind==litshop_research::study_workspace::EntryKind::Directory{"folder"}else{"file"},ds::MUTED,14.))
                        .child(div().flex_1().min_w_0().truncate().text_sm().child(approval_visible(&path)))
                        .children(row.bytes.map(|n|div().text_xs().text_color(rgb(ds::MUTED)).child(bytes(n))))
                        .tooltip(move|w,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(w,cx));
                    if editable{row_view.tab_index(0).cursor_pointer().hover(|d|d.bg(rgb(ds::HOVER))).on_click(cx.listener(move|this,_,_,cx|{
                        if !this.selected.remove(&path){this.selected.insert(path.clone());}cx.notify();
                    }))}else{row_view}
                })))
            .child(self.pager(total,cx))
    }
    fn inventory(&self, m: &WorkspaceSnapshotManifest, cx: &mut Context<Self>) -> Div {
        let total = m.files.len() + m.directories.len()+m.dependency_links.len();
        let current = self.page.min(total.div_ceil(PAGE).max(1) - 1);
        let size = m.files.iter().map(|f| f.bytes).sum::<u64>();
        let dirs = m.directories.iter().map(|p| (p.as_str(), None, None,false,None));
        let files = m.files.iter().map(|f| {
            (
                f.relative_path.as_str(),
                Some(f.bytes),
                Some(f.sha256.as_str()),false,None,
            )
        });
        let links=m.dependency_links.iter().map(|link|(link.relative_path.as_str(),None,None,true,link.target_path.as_deref()));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(kv("workspace.sync.revision", m.revision_id.to_string()))
            .child(kv("workspace.sync.chunk", bytes(m.chunk_size as u64)))
            .child(div().text_xs().text_color(rgb(ds::MUTED)).child(format!(
                "{} {} · {} {} · {} {} · {}",
                t("workspace.sync.files"),
                m.files.len(),
                t("workspace.sync.directories"),
                m.directories.len(),
                t("workspace.sync.links"),m.dependency_links.len(),bytes(size)
            )))
            .child(
                div()
                    .id("ws-sync-inventory-list")
                    .h(px(230.))
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .children(
                        dirs.chain(files).chain(links)
                            .skip(current * PAGE)
                            .take(PAGE)
                            .enumerate()
                            .map(|(i, (path, size, hash,is_link,target))| {
                                let hint: SharedString = format!(
                                    "{}{}{}",
                                    approval_visible(path),
                                    hash.map(|h| format!("\nSHA-256 {h}")).unwrap_or_default(),
                                    if is_link{target.map(|v|format!("\n{}",approval_visible(v))).unwrap_or_else(||format!("\n{}",t("workspace.sync.unresolved-links")))}else{String::new()}
                                )
                                .into();
                                div()
                                    .id(("ws-inventory-row", current * PAGE + i))
                                    .h(px(28.))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(ds::icon(
                                        if is_link{"link"}else if size.is_none() { "folder" } else { "file" },
                                        ds::MUTED,
                                        14.,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .child(approval_visible(path)),
                                    )
                                    .children((is_link&&target.is_none()).then(||div().text_xs().text_color(rgb(ds::WARN)).child(t("workspace.sync.unresolved-links"))))
                                    .children(size.map(|n| {
                                        div().text_xs().text_color(rgb(ds::MUTED)).child(bytes(n))
                                    }))
                                    .children(hash.map(|h| {
                                        div()
                                            .text_xs()
                                            .text_color(rgb(ds::MUTED))
                                            .child(h.chars().take(12).collect::<String>())
                                    }))
                                    .tooltip(move |w, cx| {
                                        gpui_component::tooltip::Tooltip::new(hint.clone())
                                            .build(w, cx)
                                    })
                            }),
                    ),
            )
            .child(self.pager(total, cx))
    }
    fn body(&self, cx: &mut Context<Self>) -> Div {
        if self.remote.is_none() {
            return div()
                .flex()
                .flex_col()
                .gap_2()
                .child(field("workspace.sync.endpoint", &self.url, self.busy()))
                .child(field("workspace.sync.user", &self.user, self.busy()))
                .child(field(
                    "workspace.sync.password",
                    &self.password,
                    self.busy(),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ds::MUTED))
                        .child(t("workspace.sync.connection-note")),
                )
                .children((!self.busy()).then(|| {
                    action("ws-connection-review", "workspace.sync.review", true)
                        .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx)))
                }));
        }
        let remote = self.remote.as_ref().unwrap();
        let review = remote.review();
        let route = review
            .route_summary()
            .split("; ACP child routing")
            .next()
            .unwrap_or(review.route_summary());
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(kv(
                "workspace.sync.endpoint",
                approval_visible(review.endpoint()),
            ))
            .child(kv("workspace.sync.proxy", approval_visible(route)))
            .child(kv(
                "workspace.sync.auth",
                t(if review.authenticated() {
                    "workspace.sync.auth-private"
                } else {
                    "workspace.sync.auth-none"
                }),
            ));
        if !self.checked {
            return body
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ds::MUTED))
                        .child(t("workspace.sync.head-review")),
                )
                .children((!self.busy()).then(|| {
                    action("ws-head-check", "workspace.sync.check", true)
                        .on_click(cx.listener(|this, _, _, cx| this.check_head(cx)))
                }));
        }
        body = body.child(kv(
            "workspace.sync.head",
            self.head
                .as_ref()
                .map(|p| p.revision_id.to_string())
                .unwrap_or_else(|| t("workspace.sync.head-none").to_owned()),
        ));
        if let Some(pin) = &self.head {
            body = body.child(kv(
                "workspace.sync.manifest-hash",
                pin.manifest_sha256.clone(),
            ));
        }
        if let Some(retained) = &self.retained {
            let path = crate::path_display::visible_path(retained.path());
            let copy = path.clone();
            return body
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(ds::ACCENT))
                        .child(t("workspace.sync.retained-note")),
                )
                .child(kv("workspace.sync.fresh-folder", path))
                .child(
                    ds::chat_action("ws-fresh-copy", "copy", i18n::action("study.copy"), true)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        })),
                );
        }
        if let Some(review) = &self.staged {
            return body
                .children((!review.unresolved_links.is_empty()).then(||div().text_xs().text_color(rgb(ds::WARN)).child(
                    format!("{}: {}",t("workspace.sync.unresolved-links"),review.unresolved_links.len()))))
                .child(self.inventory(&review.inventory, cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ds::MUTED))
                        .child(t("workspace.sync.binding-review")),
                )
                .children((!self.busy()).then(|| {
                    action("ws-retain", "workspace.sync.retain", true)
                        .on_click(cx.listener(|this, _, _, cx| this.retain(cx)))
                }));
        }
        if let Some(op) = &self.operation {
            let state = self
                .status
                .as_ref()
                .map(|s| s.state)
                .unwrap_or(WorkspaceOperationState::AwaitingApproval);
            let can_run = !self.busy() && retryable(state);
            let label = if state == WorkspaceOperationState::ReconciliationRequired {
                "workspace.sync.reconcile"
            } else if state != WorkspaceOperationState::AwaitingApproval {
                "workspace.sync.retry"
            } else if matches!(op, Operation::Upload(_)) {
                "workspace.sync.sync"
            } else {
                "workspace.sync.download"
            };
            return body
                .child(self.inventory(op.inventory(), cx))
                .children(matches!(op, Operation::Upload(_)).then(|| {
                    div()
                        .text_xs()
                        .text_color(rgb(ds::MUTED))
                        .child(t("workspace.sync.upload-review"))
                }))
                .children(can_run.then(|| {
                    action("ws-execute", label, true)
                        .on_click(cx.listener(|this, _, _, cx| this.run(cx)))
                }));
        }
        if self.busy() {
            return if let Some(inventory) = &self.active_inventory {
                body.child(self.inventory(inventory, cx))
            } else {
                body
            };
        }
        if self.mode == Mode::Restore {
            return match &self.restore {
                Some(op) => body
                    .child(self.inventory(op.inventory(), cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ds::MUTED))
                            .child(t("workspace.sync.download-review")),
                    )
                    .child(
                        action("ws-download", "workspace.sync.download", true)
                            .on_click(cx.listener(|this, _, _, cx| this.run(cx))),
                    ),
                None => body.child(
                    div()
                        .text_sm()
                        .text_color(rgb(ds::MUTED))
                        .child(t("workspace.sync.no-restore")),
                ),
            };
        }
        match &self.scan {
            None => body.child(
                action("ws-scan", "workspace.sync.scan", true)
                    .on_click(cx.listener(|this, _, _, cx| this.scan(cx))),
            ),
            Some(scan) => body.child(self.selection(scan, cx)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(ds::MUTED))
                            .child(t("workspace.sync.chunk")),
                    )
                    .child(div().w(px(110.)).child(Input::new(&self.chunk)))
                    .child(div().flex_1())
                    .children((!self.selected.is_empty()).then(|| {
                        action("ws-capture", "workspace.sync.preview", true)
                            .on_click(cx.listener(|this, _, _, cx| this.prepare(cx)))
                    })),
            ),
        }
    }
}
impl Drop for WorkspaceSyncDialog {
    fn drop(&mut self) {
        if let Some(handle) = &self.handle {
            let _ = handle.cancel();
        }
    }
}
impl Render for WorkspaceSyncDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy();
        let mode_switch = !busy && self.operation.is_none() && self.retained.is_none();
        let active_cancel = busy
            && self.status.as_ref().is_some_and(|s| {
                matches!(
                    s.state,
                    WorkspaceOperationState::Running | WorkspaceOperationState::CancelRequested
                )
            });
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(ds::SURFACE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        action("ws-mode-sync", "workspace.sync.sync", mode_switch)
                            .when(self.mode == Mode::Sync, |d| d.bg(rgb(ds::ACCENT_HOVER)))
                            .when(mode_switch, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = Mode::Sync;
                                    this.page = 0;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(
                        action("ws-mode-restore", "workspace.sync.restore", mode_switch)
                            .when(self.mode == Mode::Restore, |d| d.bg(rgb(ds::ACCENT_HOVER)))
                            .when(mode_switch, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = Mode::Restore;
                                    this.page = 0;
                                    cx.notify();
                                }))
                            }),
                    )
                    .child(div().flex_1())
                    .children((!busy && self.remote.is_some()).then(|| {
                        action("ws-reset", "workspace.sync.reset", true)
                            .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx)))
                    })),
            )
            // The local path is owner-visible only in this explicitly opened
            // workspace dialog; it is not sent with sync requests.
            .child(div().flex().items_center().gap_2().min_w_0()
                .child(div().flex_1().min_w_0().child(kv("study.workspace",
                    super::agent_review_view::path_review_text(&self.workspace_path.to_string_lossy()))))
                .child(ds::chat_action("study-copy-workspace","copy",i18n::action("study.copy"),true)
                    .on_click(cx.listener(|this,_,_,cx|{
                        let path=crate::path_display::visible_path(&this.workspace_path);
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(path));
                    }))))
            .child(kv(
                "workspace.sync.workspace-id",
                self.binding.id.to_string(),
            ))
            .child(kv(
                "workspace.sync.source-generation",
                self.binding.generation.to_string(),
            ))
            .child(
                div()
                    .id("ws-sync-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.body(cx)),
            )
            .children(
                self.error
                    .map(|key| div().text_xs().text_color(rgb(ds::DANGER)).child(t(key))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(ds::LINE))
                    .pt_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(ds::MUTED))
                            .child(
                                self.status
                                    .as_ref()
                                    .map(|s| {
                                        let mut text = t(state_key(s.state)).to_owned();
                                        if let Some(phase) = s.phase {
                                            text.push_str(" · ");
                                            text.push_str(t(phase_key(phase)));
                                        }
                                        if s.attempt > 1 {
                                            text.push_str(&format!(" · #{}", s.attempt));
                                        }
                                        text
                                    })
                                    .unwrap_or_else(|| {
                                        if busy {
                                            t("study.busy").into()
                                        } else {
                                            String::new()
                                        }
                                    }),
                            ),
                    )
                    .children(active_cancel.then(|| {
                        action("ws-cancel", "workspace.sync.cancel", true).on_click(cx.listener(
                            |this, _, _, cx| {
                                if let Some(handle) = &this.handle {
                                    let _ = handle.cancel();
                                    this.refresh_status(cx);
                                }
                            },
                        ))
                    }))
                    .child(
                        action("ws-close", "workspace.sync.close", !busy).when(!busy, |d| {
                            d.on_click(cx.listener(|_, _, window, _| window.remove_window()))
                        }),
                    ),
            )
    }
}
impl AgentWindow {
    pub(super) fn open_workspace_sync(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(!self.project_navigation_blocked(), t("study.busy"));
        let current = self
            .project_ui
            .current_binding()
            .context(t("study.stale"))?;
        let workspace_path=self.project_ui.current_workspace_path().context(t("study.stale"))?.to_path_buf();
        let binding = Binding {
            root: current.root,
            library: self.library_root.clone(),
            id: uuid::Uuid::parse_str(&current.id)?,
            generation: current.generation,
        };
        owned_dialog::open(
            window,
            cx,
            DialogSpec::new(t("workspace.sync.title"), 720., 590.).min_size(540., 420.),
            move |_, window, cx| WorkspaceSyncDialog::new(binding, workspace_path, window, cx),
        )
        .map(|_| ())
    }
}
