//! Owner-operated outbound MCP manager, separate from the embedded inbound
//! literature MCP server and from ACP grants. Connections live in one
//! app-local shared native manager; this view owns no socket or credential.
//! Every network request uses a single-use exact backend review, never an
//! automatically interpreted server descriptor or external result.
use super::*;
use crate::{
    design_system as ds,
    owned_dialog::{self, DialogSpec},
};
use gpui_component::{
    Sizable,
    button::Button,
    menu::{DropdownMenu, PopupMenuItem},
};
use litshop_network::{ProxyManager, ProxyRoute, ProxyTarget};
use litshop_plugins::{
    mcp_client::{
        CatalogKind, McpAuthentication, McpCatalogPage, McpProtocol, McpResult, McpReviewServer,
    },
    mcp_presets::{McpPreset, McpPresetRecoveryReview, McpPresetStore, PresetConnectReview},
    mcp_runtime::{
        CallReview, CatalogReview, CatalogSnapshot, ConnectionId, ConnectionReview,
        ConnectionSnapshot, ConnectionStatus, McpConnectionManager, parse_mcp_arguments,
    },
};
use serde_json::{Value, json};

mod native_selection;
pub(crate) use native_selection::{McpStart,NativeMcpPresentation};
const MAX_EXACT_REVIEW: usize = 1024 * 1024;
const MAX_RESULT_DISPLAY: usize = 4 * 1024 * 1024;
const CONNECT_DEADLINE: Duration = Duration::from_secs(30);

struct AppMcpManager(McpConnectionManager);
impl gpui::Global for AppMcpManager {}
/// This clone is also injected into scoped research reviews. Selection and
/// authorization do not accompany the manager itself.
pub(crate) fn shared_manager(cx: &mut App) -> McpConnectionManager {
    if !cx.has_global::<AppMcpManager>() {
        cx.set_global(AppMcpManager(McpConnectionManager::default()));
    }
    cx.global::<AppMcpManager>().0.clone()
}
pub(crate) fn open_for<T: 'static>(window: &mut Window, cx: &mut Context<T>) -> Result<()> {
    let manager = shared_manager(cx);
    open_for_start(manager,McpStart::Normal,window,cx)
}
/// Same actual owned manager, optional exact presented row only. The
/// physical settings adapter has already concealed its child and consumed
/// the single-use view. This does not approve any network or saved change.
pub(crate) fn open_for_start<T:'static>(manager:McpConnectionManager,start:McpStart,window:&mut Window,cx:&mut Context<T>)->Result<()>{
    owned_dialog::open(
        window,cx,DialogSpec::new(i18n::text("outmcp.connections"),980.,670.).min_size(760.,530.),
        move |owner,window,cx| {
            let mut dialog=McpManagerDialog::new(manager,Box::new(move |cx|owner.is_current(cx)),window,cx);
            dialog.enter_presented(start,window,cx);
            dialog
        },
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Dashboard,
    New,
    Review,
    Busy,
    Result,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RouteChoice {
    Current,
    Inherit,
    Direct,
    System,
    Explicit,
}
impl RouteChoice {
    fn key(self) -> &'static str {
        match self {
            Self::Current => "outmcp.route.current",
            Self::Inherit => "agent.proxy.inherit",
            Self::Direct => "agent.proxy.direct",
            Self::System => "agent.proxy.system",
            Self::Explicit => "agent.proxy.explicit",
        }
    }
}
const ROUTES: [RouteChoice; 5] = [
    RouteChoice::Current,
    RouteChoice::Inherit,
    RouteChoice::Direct,
    RouteChoice::System,
    RouteChoice::Explicit,
];

fn kind_key(kind: CatalogKind) -> &'static str {
    match kind {
        CatalogKind::Tools => "outmcp.tools",
        CatalogKind::Resources => "outmcp.resources",
    }
}
fn kind_identity(kind: CatalogKind) -> &'static str {
    match kind {
        CatalogKind::Tools => "name",
        CatalogKind::Resources => "uri",
    }
}
fn status_key(status: ConnectionStatus) -> &'static str {
    match status {
        ConnectionStatus::Ready => "outmcp.ready",
        ConnectionStatus::Busy => "outmcp.busy",
        ConnectionStatus::Revoked => "outmcp.revoked",
    }
}
fn server_document(server: &McpReviewServer) -> Value {
    json!({
        "server_id":server.server_id,
        "endpoint":server.endpoint.as_str(),
        "protocol":server.protocol.version(),
        "self_reported_identity":server.self_reported_identity,
        "network_route":server.network_summary,
    })
}
fn snapshot_document(snapshot: &ConnectionSnapshot) -> Value {
    json!({
        "connection_id":snapshot.id.to_string(),"server_id":snapshot.server_id,"endpoint":snapshot.endpoint.as_str(),
        "protocol":snapshot.protocol.version(),"authentication":format!("{:?}",snapshot.auth),
        "self_reported_identity":snapshot.server_info,"capabilities":snapshot.capabilities,
        "network_route":snapshot.network_summary,"status":format!("{:?}",snapshot.status),
    })
}
fn same_connection(a: &ConnectionSnapshot, b: &ConnectionSnapshot) -> bool {
    a.id == b.id
        && a.server_id == b.server_id
        && a.endpoint == b.endpoint
        && a.protocol == b.protocol
        && a.auth == b.auth
        && a.server_info == b.server_info
        && a.capabilities == b.capabilities
        && a.network_summary == b.network_summary
        && a.status == b.status
}
fn preset_document(preset: &McpPreset) -> Value {
    json!({"server_id":preset.server_id(),"name":preset.name(),"endpoint":preset.endpoint(),"protocol":preset.protocol().version(),
        "route_target":preset.route_target(),"revision":preset.revision()})
}
fn same_preset(a: &McpPreset, b: &McpPreset) -> bool {
    a.server_id() == b.server_id()
        && a.name() == b.name()
        && a.endpoint() == b.endpoint()
        && a.protocol() == b.protocol()
        && a.route_target() == b.route_target()
        && a.revision() == b.revision()
}
fn current_preset(store: &McpPresetStore, expected: &McpPreset) -> Result<()> {
    anyhow::ensure!(
        store.presets().iter().any(|p| same_preset(p, expected)),
        i18n::text("outmcp.preset.stale")
    );
    Ok(())
}
fn connect_document(review: &ConnectionReview) -> Value {
    let r = review.review();
    json!({"operation":"connect","connection_id":review.connection_id().to_string(),"server_id":r.server_id(),
        "endpoint":r.endpoint().as_str(),"protocol":r.protocol().version(),"authentication":"none",
        "resolved_addresses":r.addresses().iter().map(ToString::to_string).collect::<Vec<_>>(),
        "network_route":r.network_summary(),"timeout_seconds":r.timeout().as_secs()})
}
enum Reviewed {
    Connect(ConnectionReview),
    Reconnect(PresetConnectReview),
    PresetChange {
        store: McpPresetStore,
        before: Option<McpPreset>,
        after: Option<McpPreset>,
    },
    RecoverPresets(McpPresetRecoveryReview),
    Catalog(CatalogReview, CatalogKind),
    Call(CallReview),
    Disconnect(ConnectionSnapshot),
    Route {
        server_id: String,
        route: Option<ProxyRoute>,
        manager: ProxyManager,
    },
}
impl Reviewed {
    fn action_key(&self) -> &'static str {
        match self {
            Self::Connect(_) | Self::Reconnect(_) => "outmcp.connect",
            Self::PresetChange { after: Some(_), .. } => "outmcp.preset.save",
            Self::PresetChange { after: None, .. } => "outmcp.preset.remove",
            Self::RecoverPresets(_) => "outmcp.preset.recover",
            Self::Catalog(..) => "outmcp.catalog",
            Self::Call(review) if review.review().method() == "resources/read" => "outmcp.read",
            Self::Call(_) => "outmcp.call",
            Self::Disconnect(_) => "outmcp.disconnect",
            Self::Route { .. } => "outmcp.apply.route",
        }
    }
    fn heading(&self) -> String {
        match self {
            Self::Connect(review) => approval_visible(review.review().server_id()),
            Self::Reconnect(review) => approval_visible(review.preset().name()),
            Self::PresetChange { before, after, .. } => after
                .as_ref()
                .or(before.as_ref())
                .map(|p| approval_visible(p.name()))
                .unwrap_or_default(),
            Self::RecoverPresets(review) => crate::path_display::visible_path(review.path()),
            Self::Catalog(review, _) => review.review().method().into(),
            Self::Call(review) => format!(
                "{} · {}",
                review.review().method(),
                approval_visible(review.review().identity())
            ),
            Self::Disconnect(snapshot) => approval_visible(&snapshot.server_id),
            Self::Route { server_id, .. } => approval_visible(server_id),
        }
    }
    fn document(&self) -> Value {
        match self {
            Self::Connect(review) => connect_document(review),
            Self::Reconnect(review) => {
                let mut document = connect_document(review.connection_review());
                document["preset"] = preset_document(review.preset());
                document
            }
            Self::PresetChange { before, after, .. } => {
                json!({"operation":if after.is_some(){"save_preset"}else{"remove_preset"},
                "device_only":true,"network_request":false,
                "before":before.as_ref().map(preset_document),"after":after.as_ref().map(preset_document)})
            }
            Self::RecoverPresets(review) => {
                json!({"operation":"preserve_corrupt_and_reset_presets","device_only":true,"network_request":false,
                "path":review.path().to_str().expect("exact reviewed path"),"size":review.size(),"sha256":review.sha256(),"preserve_original":true})
            }
            Self::Catalog(review, _) => {
                let r = review.review();
                json!({"operation":r.method(),"connection_id":review.connection_id().to_string(),
                "server":server_document(r.server()),"cursor":r.cursor()})
            }
            Self::Call(review) => {
                let r = review.review();
                json!({"operation":r.method(),"connection_id":review.connection_id().to_string(),
                "server":server_document(r.server()),"identity":r.identity(),"descriptor":r.descriptor(),
                "arguments":r.arguments(),"mirrored_headers":r.mirrored_headers(),"remote_side_effect_may_exist":true})
            }
            Self::Disconnect(snapshot) => {
                json!({"operation":"disconnect","connection":snapshot_document(snapshot)})
            }
            Self::Route {
                server_id, route, ..
            } => {
                json!({"operation":"save_device_route","target":{"module":"mcp","id":server_id},"route":route,
            "network_request":false})
            }
        }
    }
}
struct ExactDocument {
    rows: Vec<String>,
    seen: Vec<bool>,
    notified: bool,
}
impl ExactDocument {
    fn new(value: &Value, limit: usize) -> Result<Self> {
        let exact = crate::native_research_review::exact_json(value);
        anyhow::ensure!(exact.len() <= limit, i18n::text("outmcp.review.bound"));
        // No display truncation on approval. Draw every exact row and gate
        // confirmation on the rows displayed in this review generation.
        let rows = crate::native_research_review::lines(&exact, 64);
        let seen = vec![false; rows.len()];
        Ok(Self {
            rows,
            seen,
            notified: false,
        })
    }
    fn all_seen(&self) -> bool {
        !self.seen.is_empty() && self.seen.iter().all(|x| *x)
    }
    fn show(&mut self, index: usize) -> String {
        self.seen[index] = true;
        self.rows[index].clone()
    }
}
enum Reply {
    Reviewed(Reviewed),
    Connected(ConnectionId),
    Catalogued(ConnectionId, CatalogKind, McpCatalogPage),
    Called(McpResult),
    Disconnected,
    RouteSaved,
    PresetsSaved(McpPresetStore, Option<String>, Option<PathBuf>),
}
struct Pending {
    generation: u64,
    cancel: Arc<AtomicBool>,
    connection: Option<ConnectionId>,
    rx: mpsc::Receiver<Result<Reply>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct McpManagerDialog {
    manager: McpConnectionManager,
    owner_current: Box<dyn Fn(&App) -> bool>,
    connections: Vec<ConnectionSnapshot>,
    selected_connection: Option<ConnectionId>,
    kind: CatalogKind,
    catalog: Option<CatalogSnapshot>,
    selected_identity: Option<String>,
    preset_store: Option<McpPresetStore>,
    preset_load: Option<mpsc::Receiver<Result<McpPresetStore>>>,
    preset_error: Option<String>,
    initial_preset_review:Option<(McpPreset,String)>,
    initial_disconnect:Option<ConnectionSnapshot>,
    selected_preset: Option<McpPreset>,
    preset_name: Entity<InputState>,
    server_id: Entity<InputState>,
    endpoint: Entity<InputState>,
    route_endpoint: Entity<InputState>,
    route_bypass: Entity<InputState>,
    args: Entity<InputState>,
    _subscriptions: Vec<gpui::Subscription>,
    protocol: McpProtocol,
    route_choice: RouteChoice,
    generation: u64,
    reviewed: Option<Reviewed>,
    document: Option<ExactDocument>,
    result_error: bool,
    phase: Phase,
    pending: Option<Pending>,
    notice: Option<String>,
    error: Option<String>,
}
impl McpManagerDialog {
    fn new(
        manager: McpConnectionManager,
        owner_current: Box<dyn Fn(&App) -> bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preset_name =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::text("outmcp.preset.name")));
        let server_id =
            cx.new(|cx| InputState::new(window, cx).placeholder(i18n::text("outmcp.id")));
        let endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:8765/mcp"));
        let route_endpoint =
            cx.new(|cx| InputState::new(window, cx).placeholder("http://127.0.0.1:7890"));
        let route_bypass =
            cx.new(|cx| InputState::new(window, cx).placeholder("localhost, example.org"));
        let args = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .rows(6)
                .default_value("{}")
        });
        let subscriptions = [
            &preset_name,
            &server_id,
            &endpoint,
            &route_endpoint,
            &route_bypass,
            &args,
        ]
        .into_iter()
        .map(|state| {
            cx.subscribe(state, |_, _, event, cx| {
                if matches!(event, gpui_component::input::InputEvent::Change) {
                    cx.notify();
                }
            })
        })
        .collect();
        let connections = manager.connections();
        let selected_connection = connections.first().map(|c| c.id);
        let phase = if selected_connection.is_some() {
            Phase::Dashboard
        } else {
            Phase::New
        };
        let catalog = selected_connection
            .and_then(|id| manager.catalog_snapshot(id, CatalogKind::Tools).ok());
        let executor = cx.background_executor().clone();
        cx.spawn(async move |weak, cx| {
            loop {
                executor.timer(Duration::from_millis(120)).await;
                let keep = weak.update(cx, |this, cx| {
                    if !(this.owner_current)(cx) {
                        this.cancel_pending();
                        return false;
                    }
                    let changed = this.poll_presets() | this.poll(cx) | this.prepare_initial_review(cx);
                    let enable = this.phase == Phase::Review
                        && this.document.as_mut().is_some_and(|d| {
                            if d.all_seen() && !d.notified {
                                d.notified = true;
                                true
                            } else {
                                false
                            }
                        });
                    if changed || enable {
                        cx.notify();
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        let (preset_tx, preset_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = preset_tx.send(McpPresetStore::load_device());
        });
        Self {
            manager,
            owner_current,
            connections,
            selected_connection,
            kind: CatalogKind::Tools,
            catalog,
            selected_identity: None,
            preset_store: None,
            preset_load: Some(preset_rx),
            preset_error: None,
            initial_preset_review:None,
            initial_disconnect:None,
            selected_preset: None,
            preset_name,
            server_id,
            endpoint,
            route_endpoint,
            route_bypass,
            args,
            _subscriptions: subscriptions,
            protocol: McpProtocol::V2025_11_25,
            route_choice: RouteChoice::Current,
            generation: 0,
            reviewed: None,
            document: None,
            result_error: false,
            phase,
            pending: None,
            notice: None,
            error: None,
        }
    }
    fn enter_presented(&mut self,start:McpStart,window:&mut Window,cx:&mut Context<Self>){
        match start{
            McpStart::Normal=>{},
            McpStart::New=>self.new_connection(window,cx),
            McpStart::Preset(preset,action)=>{
                self.choose_preset(preset.clone(),window,cx);
                if matches!(action.as_str(),"reconnect"|"delete"){self.initial_preset_review=Some((preset,action));}
            }
            McpStart::Connection(snapshot,action)=>{
                self.refresh();
                if !self.connections.iter().any(|c|same_connection(c,&snapshot)){
                    self.error=Some(i18n::text("outmcp.stale").into());return
                }
                self.choose_connection(snapshot.id,window,cx);
                if !self.selected().is_some_and(|c|same_connection(c,&snapshot)){
                    self.error=Some(i18n::text("outmcp.stale").into());return
                }
                if action=="disconnect" {
                    // Original prepare/approve lane retains its independent
                    // exact snapshot and one-use native document review.
                    self.initial_disconnect=Some(snapshot);
                }
            }
        }
    }
    fn prepare_initial_review(&mut self,cx:&mut Context<Self>)->bool{
        // DialogOwner becomes current only AFTER the initial GPUI factory.
        // No network or mutation may run from its constructor.
        if let Some(snapshot)=self.initial_disconnect.take(){
            let result=(||{
                self.current(cx)?;
                anyhow::ensure!(self.phase==Phase::Dashboard&&!self.busy()&&snapshot.status!=ConnectionStatus::Busy,i18n::text("outmcp.stale"));
                self.refresh();
                anyhow::ensure!(self.selected().is_some_and(|c|same_connection(c,&snapshot)),i18n::text("outmcp.stale"));
                self.generation=self.generation.wrapping_add(1);
                self.set_review(Reviewed::Disconnect(snapshot))
            })();
            self.report(result,cx);return true
        }
        if self.preset_load.is_some(){return false}
        let Some((preset,action))=self.initial_preset_review.take()else{return false};
        // A user who changes selection, inputs or begins a different review
        // before local read completion must not trigger the old request.
        let result=if self.phase==Phase::New&&!self.busy()&&self.selected_preset.as_ref().is_some_and(|p|same_preset(p,&preset))&&self.preset_draft_matches(cx){
            if action=="reconnect"{self.prepare_connect(cx)}else{self.prepare_preset_change(true,cx)}
        }else{Err(anyhow!(i18n::text("outmcp.preset.stale")))};
        self.report(result,cx);true
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn editable(&self) -> bool {
        !self.busy() && matches!(self.phase, Phase::Dashboard | Phase::New)
    }
    fn current(&self, cx: &App) -> Result<()> {
        anyhow::ensure!((self.owner_current)(cx), i18n::text("outmcp.stale"));
        Ok(())
    }
    fn selected(&self) -> Option<&ConnectionSnapshot> {
        self.connections
            .iter()
            .find(|s| Some(s.id) == self.selected_connection)
    }
    fn refresh(&mut self) {
        self.connections = self.manager.connections();
        if self
            .selected_connection
            .is_some_and(|id| !self.connections.iter().any(|s| s.id == id))
        {
            self.selected_connection = None;
            self.catalog = None;
            self.selected_identity = None;
        }
    }
    fn refresh_catalog(&mut self) {
        self.catalog = self
            .selected_connection
            .and_then(|id| self.manager.catalog_snapshot(id, self.kind).ok());
        if self.selected_identity.as_ref().is_some_and(|identity| {
            !self.catalog.as_ref().is_some_and(|c| {
                c.entries
                    .iter()
                    .any(|entry| entry[kind_identity(self.kind)].as_str() == Some(identity))
            })
        }) {
            self.selected_identity = None;
        }
    }
    fn selected_entry(&self) -> Option<&Value> {
        let identity = self.selected_identity.as_deref()?;
        self.catalog
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry[kind_identity(self.kind)].as_str() == Some(identity))
    }
    fn reset_review(&mut self) {
        self.initial_preset_review=None;
        self.initial_disconnect=None;
        self.reviewed = None;
        self.document = None;
        self.error = None;
        self.notice = None;
    }
    fn back(&mut self) {
        if self.busy() {
            return;
        }
        self.reset_review();
        self.phase = if self.selected_connection.is_some() {
            Phase::Dashboard
        } else {
            Phase::New
        };
        self.refresh();
        self.refresh_catalog();
    }
    fn new_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        self.reset_review();
        self.selected_connection = None;
        self.selected_preset = None;
        self.preset_name
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.catalog = None;
        self.selected_identity = None;
        self.phase = Phase::New;
        self.protocol = McpProtocol::V2025_11_25;
        self.route_choice = RouteChoice::Current;
        self.server_id
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.endpoint
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.route_endpoint
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.route_bypass
            .update(cx, |s, cx| s.set_value("", window, cx));
    }
    fn choose_connection(&mut self, id: ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        self.reset_review();
        self.selected_connection = Some(id);
        self.selected_preset = None;
        self.kind = CatalogKind::Tools;
        self.selected_identity = None;
        self.phase = Phase::Dashboard;
        self.refresh();
        self.refresh_catalog();
        self.args.update(cx, |s, cx| s.set_value("{}", window, cx));
    }
    fn choose_kind(&mut self, kind: CatalogKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase != Phase::Dashboard || self.busy() {
            return;
        }
        self.kind = kind;
        self.selected_identity = None;
        self.refresh_catalog();
        self.args.update(cx, |s, cx| s.set_value("{}", window, cx));
        self.reset_review();
        cx.notify();
    }
    fn select_entry(&mut self, identity: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.phase != Phase::Dashboard || self.busy() {
            return;
        }
        if self.catalog.as_ref().is_some_and(|c| {
            c.entries
                .iter()
                .any(|entry| entry[kind_identity(self.kind)].as_str() == Some(identity.as_str()))
        }) {
            self.selected_identity = Some(identity);
            self.args.update(cx, |s, cx| s.set_value("{}", window, cx));
            self.reset_review();
            cx.notify();
        }
    }
    fn begin(
        &mut self,
        connection: Option<ConnectionId>,
        job: impl FnOnce(&AtomicBool) -> Result<Reply> + Send + 'static,
    ) -> Result<()> {
        anyhow::ensure!(!self.busy(), i18n::text("outmcp.busy"));
        self.generation = self.generation.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("litshop-outbound-mcp".into())
            .spawn(move || {
                let _ = tx.send(job(&worker_cancel));
            })?;
        self.pending = Some(Pending {
            generation: self.generation,
            cancel,
            connection,
            rx,
        });
        self.phase = Phase::Busy;
        self.notice = None;
        self.error = None;
        Ok(())
    }
    fn set_review(&mut self, review: Reviewed) -> Result<()> {
        self.document = Some(ExactDocument::new(&review.document(), MAX_EXACT_REVIEW)?);
        self.reviewed = Some(review);
        self.phase = Phase::Review;
        Ok(())
    }
    fn prepare_connect(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::New && !self.busy(),
            i18n::text("outmcp.stale")
        );
        anyhow::ensure!(
            self.route_choice == RouteChoice::Current,
            i18n::text("outmcp.route.apply.first")
        );
        let id = self.server_id.read(cx).value().trim().to_owned();
        let endpoint = self.endpoint.read(cx).value().trim().to_owned();
        let protocol = self.protocol;
        let saved = self.selected_preset.clone();
        if saved.is_some() {
            anyhow::ensure!(
                self.preset_draft_matches(cx),
                i18n::text("outmcp.preset.save.first")
            );
        }
        let manager = self.manager.clone();
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            if let Some(preset) = saved {
                let store = McpPresetStore::load_device()?;
                current_preset(&store, &preset)?;
                let review = store.prepare_reconnect(
                    preset.server_id(),
                    preset.revision(),
                    &manager,
                    McpAuthentication::None,
                    CONNECT_DEADLINE,
                )?;
                return Ok(Reply::Reviewed(Reviewed::Reconnect(review)));
            }
            let review = manager.prepare_connect(
                id,
                &endpoint,
                protocol,
                McpAuthentication::None,
                CONNECT_DEADLINE,
            )?;
            Ok(Reply::Reviewed(Reviewed::Connect(review)))
        })
    }
    fn poll_presets(&mut self) -> bool {
        let Some(rx) = &self.preset_load else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow!(i18n::text("outmcp.worker.failed")))
            }
        };
        self.preset_load = None;
        match result {
            Ok(store) => {
                self.preset_store = Some(store);
                self.preset_error = None;
            }
            Err(_) => {
                self.preset_store = None;
                self.preset_error = Some(i18n::text("outmcp.preset.unavailable").into());
            }
        }
        true
    }
    fn refresh_presets(&mut self) {
        if self.preset_load.is_some() {
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let _ = tx.send(McpPresetStore::load_device());
        });
        self.preset_load = Some(rx);
    }
    fn preset_draft_matches(&self, cx: &Context<Self>) -> bool {
        self.selected_preset.as_ref().is_some_and(|preset| {
            self.preset_store
                .as_ref()
                .is_some_and(|store| current_preset(store, preset).is_ok())
                && self.server_id.read(cx).value().trim() == preset.server_id()
                && self.preset_name.read(cx).value().trim() == preset.name()
                && self.endpoint.read(cx).value().trim() == preset.endpoint()
                && self.protocol == preset.protocol()
        })
    }
    fn choose_preset(&mut self, preset: McpPreset, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        self.reset_review();
        self.selected_connection = None;
        self.catalog = None;
        self.selected_identity = None;
        self.server_id.update(cx, |s, cx| {
            s.set_value(preset.server_id().to_owned(), window, cx)
        });
        self.preset_name.update(cx, |s, cx| {
            s.set_value(preset.name().to_owned(), window, cx)
        });
        self.endpoint.update(cx, |s, cx| {
            s.set_value(preset.endpoint().to_owned(), window, cx)
        });
        self.protocol = preset.protocol();
        self.route_choice = RouteChoice::Current;
        self.selected_preset = Some(preset);
        self.phase = Phase::New;
    }
    fn prepare_preset_change(&mut self, remove: bool, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::New
                && !self.busy()
                && self.preset_store.is_some()
                && self.preset_load.is_none(),
            i18n::text("outmcp.preset.unavailable")
        );
        let before = self.selected_preset.clone();
        if remove {
            anyhow::ensure!(before.is_some(), i18n::text("outmcp.preset.stale"));
        }
        let id = self.server_id.read(cx).value().trim().to_owned();
        let name = self.preset_name.read(cx).value().trim().to_owned();
        let endpoint = self.endpoint.read(cx).value().trim().to_owned();
        let protocol = self.protocol;
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            let mut store = McpPresetStore::load_device()?;
            let after = if let Some(previous) = before.as_ref() {
                current_preset(&store, previous)?;
                if remove {
                    store.remove(previous.server_id(), previous.revision())?;
                    None
                } else {
                    anyhow::ensure!(
                        id == previous.server_id(),
                        i18n::text("outmcp.preset.stale")
                    );
                    store.update(
                        previous.server_id(),
                        previous.revision(),
                        &name,
                        &endpoint,
                        protocol,
                    )?;
                    Some(
                        store
                            .presets()
                            .iter()
                            .find(|p| p.server_id() == id)
                            .context(i18n::text("outmcp.preset.stale"))?
                            .clone(),
                    )
                }
            } else {
                let preset = McpPreset::new(&id, &name, &endpoint, protocol)?;
                store.insert(preset.clone())?;
                Some(preset)
            };
            Ok(Reply::Reviewed(Reviewed::PresetChange {
                store,
                before,
                after,
            }))
        })
    }
    fn prepare_recovery(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.editable() && self.preset_error.is_some() && self.preset_load.is_none(),
            i18n::text("outmcp.preset.unavailable")
        );
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            let review = McpPresetRecoveryReview::prepare_device()?;
            anyhow::ensure!(
                review.path().to_str().is_some(),
                i18n::text("outmcp.review.bound")
            );
            Ok(Reply::Reviewed(Reviewed::RecoverPresets(review)))
        })
    }
    fn presets_saved(
        &mut self,
        store: McpPresetStore,
        selected: Option<String>,
        backup: Option<PathBuf>,
    ) {
        self.selected_preset = selected
            .as_deref()
            .and_then(|id| store.presets().iter().find(|p| p.server_id() == id))
            .cloned();
        self.preset_store = Some(store);
        self.preset_error = None;
        self.preset_load = None;
        self.phase = if self.selected_connection.is_some() {
            Phase::Dashboard
        } else {
            Phase::New
        };
        self.notice = Some(match backup {
            Some(path) => format!(
                "{}: {}",
                i18n::text("outmcp.preset.recovered"),
                crate::path_display::visible_path(&path)
            ),
            None => i18n::text("outmcp.preset.saved").into(),
        });
    }
    fn prepare_route(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::New && !self.busy() && self.route_choice != RouteChoice::Current,
            i18n::text("outmcp.stale")
        );
        let id = self.server_id.read(cx).value().trim().to_owned();
        anyhow::ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            i18n::text("outmcp.id.invalid")
        );
        let route = match self.route_choice {
            RouteChoice::Inherit => None,
            RouteChoice::Direct => Some(ProxyRoute::Direct),
            RouteChoice::System => Some(ProxyRoute::System),
            RouteChoice::Explicit => Some(ProxyRoute::Explicit {
                endpoint: self.route_endpoint.read(cx).value().trim().to_owned(),
                bypass: self
                    .route_bypass
                    .read(cx)
                    .value()
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
            }),
            RouteChoice::Current => return Err(anyhow!(i18n::text("outmcp.stale"))),
        };
        let manager = self.manager.clone();
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            anyhow::ensure!(
                !manager
                    .connections()
                    .iter()
                    .any(|c| c.server_id == id && c.status != ConnectionStatus::Revoked),
                i18n::text("outmcp.route.disconnect.first")
            );
            let mut proxy = ProxyManager::load_device()?;
            let target = ProxyTarget::Mcp(id.clone());
            if let Some(route) = route {
                proxy.set_route(target.clone(), route)?;
            } else {
                proxy.clear_route(&target);
            }
            let normalized = proxy.routes().get(&target).cloned();
            Ok(Reply::Reviewed(Reviewed::Route {
                server_id: id,
                route: normalized,
                manager: proxy,
            }))
        })
    }
    fn prepare_catalog(
        &mut self,
        kind: CatalogKind,
        next: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::Dashboard && !self.busy(),
            i18n::text("outmcp.stale")
        );
        let selected = self.selected().context(i18n::text("outmcp.select"))?;
        anyhow::ensure!(
            selected.status == ConnectionStatus::Ready,
            i18n::text("outmcp.stale")
        );
        let id = selected.id;
        let manager = self.manager.clone();
        let cursor = if next {
            Some(
                self.catalog
                    .as_ref()
                    .filter(|c| c.kind == kind && c.connection_id == id)
                    .and_then(|c| c.next_cursor.clone())
                    .context(i18n::text("outmcp.stale"))?,
            )
        } else {
            None
        };
        self.kind = kind;
        self.selected_identity = None;
        self.catalog = None;
        self.reset_review();
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            Ok(Reply::Reviewed(Reviewed::Catalog(
                manager.prepare_catalog(id, kind, cursor)?,
                kind,
            )))
        })
    }
    fn prepare_call(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::Dashboard && !self.busy(),
            i18n::text("outmcp.stale")
        );
        let snapshot = self
            .catalog
            .as_ref()
            .context(i18n::text("outmcp.catalog.required"))?
            .clone();
        let identity = self
            .selected_identity
            .clone()
            .context(i18n::text("outmcp.select.tool"))?;
        anyhow::ensure!(
            self.selected_connection == Some(snapshot.connection_id) && self.kind == snapshot.kind,
            i18n::text("outmcp.stale")
        );
        let args = if snapshot.kind == CatalogKind::Tools {
            Some(
                parse_mcp_arguments(&self.args.read(cx).value())
                    .map_err(|_| anyhow!(i18n::text("outmcp.args.invalid")))?,
            )
        } else {
            None
        };
        let manager = self.manager.clone();
        self.begin(None, move |cancel| {
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                i18n::text("outmcp.cancelled")
            );
            let review = match (snapshot.kind, args) {
                (CatalogKind::Tools, Some(args)) => {
                    manager.prepare_tool_call_scoped(&snapshot, &identity, args)?
                }
                (CatalogKind::Resources, None) => {
                    manager.prepare_resource_read_scoped(&snapshot, &identity)?
                }
                _ => return Err(anyhow!(i18n::text("outmcp.stale"))),
            };
            Ok(Reply::Reviewed(Reviewed::Call(review)))
        })
    }
    fn prepare_disconnect(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::Dashboard && !self.busy(),
            i18n::text("outmcp.stale")
        );
        self.refresh();
        let snapshot = self
            .selected()
            .context(i18n::text("outmcp.select"))?
            .clone();
        anyhow::ensure!(
            snapshot.status != ConnectionStatus::Busy,
            i18n::text("outmcp.busy")
        );
        self.generation = self.generation.wrapping_add(1);
        self.set_review(Reviewed::Disconnect(snapshot))
    }
    fn approve(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        anyhow::ensure!(
            self.phase == Phase::Review
                && !self.busy()
                && self.document.as_ref().is_some_and(ExactDocument::all_seen),
            i18n::text("outmcp.review.remaining")
        );
        let review = self.reviewed.take().context(i18n::text("outmcp.stale"))?;
        self.document = None;
        let connection = match &review {
            Reviewed::Connect(r) => Some(r.connection_id()),
            Reviewed::Reconnect(r) => Some(r.connection_review().connection_id()),
            Reviewed::Catalog(r, _) => Some(r.connection_id()),
            Reviewed::Call(r) => Some(r.connection_id()),
            Reviewed::Disconnect(r) => Some(r.id),
            Reviewed::Route { .. }
            | Reviewed::PresetChange { .. }
            | Reviewed::RecoverPresets(_) => None,
        };
        let manager = self.manager.clone();
        self.begin(connection, move |cancel| {
            let live = || !cancel.load(Ordering::Acquire);
            anyhow::ensure!(live(), i18n::text("outmcp.cancelled"));
            match review {
                Reviewed::Connect(review) => {
                    let id = manager.approve_connect_guarded(review, true, None, &live)?;
                    if !live() {
                        let _ = manager.revoke(id);
                        let _ = manager.disconnect(id, true);
                        return Err(anyhow!(i18n::text("outmcp.cancelled")));
                    }
                    Ok(Reply::Connected(id))
                }
                Reviewed::Reconnect(review) => {
                    let id = review.approve(&manager, true, None, &live)?;
                    if !live() {
                        let _ = manager.revoke(id);
                        let _ = manager.disconnect(id, true);
                        return Err(anyhow!(i18n::text("outmcp.cancelled")));
                    }
                    Ok(Reply::Connected(id))
                }
                Reviewed::PresetChange {
                    mut store, after, ..
                } => {
                    anyhow::ensure!(live(), i18n::text("outmcp.cancelled"));
                    let selected = after.map(|p| p.server_id().to_owned());
                    store.save()?;
                    Ok(Reply::PresetsSaved(store, selected, None))
                }
                Reviewed::RecoverPresets(review) => {
                    anyhow::ensure!(live(), i18n::text("outmcp.cancelled"));
                    let backup = review.recover(true)?;
                    let store = McpPresetStore::load_device()?;
                    Ok(Reply::PresetsSaved(store, None, Some(backup)))
                }
                Reviewed::Catalog(review, kind) => {
                    let id = review.connection_id();
                    let result = manager.execute_catalog(review, true)?;
                    anyhow::ensure!(live(), i18n::text("outmcp.cancelled"));
                    Ok(Reply::Catalogued(id, kind, result))
                }
                Reviewed::Call(review) => Ok(Reply::Called(
                    manager.execute_call_guarded(review, true, &live)?,
                )),
                Reviewed::Disconnect(snapshot) => {
                    let current = manager
                        .connections()
                        .into_iter()
                        .find(|s| s.id == snapshot.id)
                        .context(i18n::text("outmcp.stale"))?;
                    anyhow::ensure!(
                        same_connection(&snapshot, &current) && live(),
                        i18n::text("outmcp.stale")
                    );
                    manager.disconnect(snapshot.id, true)?;
                    Ok(Reply::Disconnected)
                }
                Reviewed::Route {
                    server_id,
                    route: _,
                    manager: mut proxy,
                } => {
                    anyhow::ensure!(
                        live()
                            && !manager
                                .connections()
                                .iter()
                                .any(|c| c.server_id == server_id
                                    && c.status != ConnectionStatus::Revoked),
                        i18n::text("outmcp.route.disconnect.first")
                    );
                    proxy.save_device()?;
                    Ok(Reply::RouteSaved)
                }
            }
        })
    }
    fn poll(&mut self, _cx: &mut Context<Self>) -> bool {
        let Some(job) = &self.pending else {
            return false;
        };
        let reply = match job.rx.try_recv() {
            Ok(value) => value,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow!(i18n::text("outmcp.worker.failed")))
            }
        };
        let job = self.pending.take().expect("pending checked");
        let cancelled = job.cancel.load(Ordering::Acquire) || job.generation != self.generation;
        self.refresh();
        if cancelled {
            let reply = match reply {
                Ok(Reply::PresetsSaved(store, id, backup)) => {
                    self.presets_saved(store, id, backup);
                    return true;
                }
                reply => reply,
            };
            let notice = match reply {
                Ok(Reply::Connected(id)) => {
                    let _ = self.manager.revoke(id);
                    let _ = self.manager.disconnect(id, true);
                    i18n::text("outmcp.cancelled")
                }
                Ok(Reply::RouteSaved) => {
                    self.route_choice = RouteChoice::Current;
                    i18n::text("outmcp.route.saved")
                }
                Ok(Reply::Disconnected) => {
                    self.selected_connection = None;
                    self.catalog = None;
                    i18n::text("outmcp.disconnected")
                }
                _ => i18n::text("outmcp.cancelled"),
            };
            self.back();
            self.notice = Some(notice.into());
            return true;
        }
        let result=reply.and_then(|reply|{
            match reply{
                Reply::Reviewed(review)=>self.set_review(review)?,
                Reply::Connected(id)=>{
                    self.selected_connection=Some(id);self.kind=CatalogKind::Tools;self.catalog=None;self.selected_identity=None;
                    self.phase=Phase::Dashboard;self.refresh_catalog();self.notice=Some(i18n::text("outmcp.connected").into());
                }
                Reply::Catalogued(id,kind,page)=>{
                    self.selected_connection=Some(id);self.kind=kind;self.phase=Phase::Dashboard;self.refresh_catalog();
                    self.notice=Some(format!("{}: {} · {}: {}",i18n::text("outmcp.entries"),self.catalog.as_ref().map(|s|s.entries.len()).unwrap_or(0),i18n::text("outmcp.rejected"),page.rejected_tools.len()));
                }
                Reply::Called(result)=>{
                    self.result_error=result.tool_reported_error;
                    self.document=Some(ExactDocument::new(&json!({"untrusted":result.untrusted,"tool_reported_error":result.tool_reported_error}),MAX_RESULT_DISPLAY)?);
                    self.phase=Phase::Result;
                }
                Reply::Disconnected=>{
                    self.selected_connection=None;self.catalog=None;self.selected_identity=None;self.phase=Phase::New;self.notice=Some(i18n::text("outmcp.disconnected").into());
                }
                Reply::RouteSaved=>{
                    self.route_choice=RouteChoice::Current;self.phase=Phase::New;self.notice=Some(i18n::text("outmcp.route.saved").into());
                }
                Reply::PresetsSaved(store,id,backup)=>self.presets_saved(store,id,backup),
            }
            Ok(())
        });
        if let Err(error) = result {
            self.error = Some(approval_visible(&format!("{error:#}")));
            self.reviewed = None;
            self.document = None;
            self.phase = if self.selected_connection.is_some() {
                Phase::Dashboard
            } else {
                Phase::New
            };
            self.refresh_catalog();
        }
        true
    }
    fn cancel_pending(&mut self) {
        if let Some(job) = &self.pending {
            job.cancel.store(true, Ordering::Release);
            if let Some(id) = job.connection {
                let _ = self.manager.revoke(id);
            }
        }
    }
    fn cancel_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            self.cancel_pending();
            self.notice = Some(i18n::text("outmcp.cancelling").into());
            cx.notify();
        } else {
            self.reset_review();
            window.remove_window();
        }
    }
    fn revoke_selected(&mut self, cx: &mut Context<Self>) -> Result<()> {
        self.current(cx)?;
        let id = self
            .selected_connection
            .context(i18n::text("outmcp.select"))?;
        self.manager.revoke(id)?;
        self.refresh();
        self.catalog = None;
        self.selected_identity = None;
        self.notice = Some(i18n::text("outmcp.revoked").into());
        cx.notify();
        Ok(())
    }
    fn report(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        if let Err(error) = result {
            self.error = Some(approval_visible(&format!("{error:#}")));
        } else {
            self.error = None;
        }
        cx.notify();
    }
}
impl Drop for McpManagerDialog {
    fn drop(&mut self) {
        self.cancel_pending();
    }
}

fn action(id: &'static str, icon: &'static str, key: &'static str, enabled: bool) -> Stateful<Div> {
    ds::action(id, icon, i18n::action(key), true).when(!enabled, |d| d.opacity(0.4))
}
fn field(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .min_w_0()
        .child(
            div()
                .w(px(118.))
                .flex_shrink_0()
                .text_sm()
                .text_color(rgb(ds::MUTED))
                .child(i18n::text(label)),
        )
        .child(div().flex_1().min_w_0().child(content))
}
impl McpManagerDialog {
    fn render_connections(&self, cx: &mut Context<Self>) -> Div {
        let editable = self.editable();
        div()
            .w(px(208.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(rgb(ds::APP_BG))
            .border_r_1()
            .border_color(rgb(ds::LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .flex_1()
                            .child(i18n::text("outmcp.connections")),
                    )
                    .child(
                        ds::action(
                            "outmcp-refresh",
                            "refresh",
                            i18n::action("outmcp.refresh"),
                            false,
                        )
                        .when(!editable, |d| d.opacity(0.4))
                        .when(editable, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                this.refresh();
                                this.refresh_catalog();
                                this.refresh_presets();
                                cx.notify();
                            }))
                        }),
                    )
                    .child(
                        ds::action("outmcp-new", "add", i18n::action("outmcp.new"), false)
                            .when(!editable, |d| d.opacity(0.4))
                            .when(editable, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.new_connection(window, cx);
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(self.render_presets(cx))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(ds::MUTED))
                    .px_2()
                    .child(i18n::text("outmcp.preset.live")),
            )
            .child(
                div()
                    .id("outmcp-connections-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(self.connections.iter().enumerate().map(|(i, s)| {
                        let id = s.id;
                        let name = approval_visible(&s.server_id);
                        let tip = approval_visible(s.endpoint.as_str());
                        let ready = s.status == ConnectionStatus::Ready && self.manager.is_live(id);
                        let status = if self.manager.is_live(id) {
                            s.status
                        } else {
                            ConnectionStatus::Revoked
                        };
                        div()
                            .id(("outmcp-connection", i))
                            .flex_shrink_0()
                            .h(px(54.))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .bg(rgb(if Some(id) == self.selected_connection {
                                ds::SELECTED
                            } else {
                                ds::APP_BG
                            }))
                            .when(editable, |d| {
                                d.cursor_pointer().hover(|s| s.bg(rgb(ds::HOVER)))
                            })
                            .child(ds::icon(
                                "plug",
                                if ready { ds::ACCENT } else { ds::MUTED },
                                17.,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(ds::MUTED))
                                            .truncate()
                                            .child(i18n::text(status_key(status))),
                                    ),
                            )
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                            .when(editable, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_connection(id, window, cx);
                                    cx.notify();
                                }))
                            })
                    })),
            )
    }
    fn render_presets(&self, cx: &mut Context<Self>) -> Div {
        let editable = self.editable();
        let items = self
            .preset_store
            .as_ref()
            .map(McpPresetStore::presets)
            .unwrap_or(&[]);
        let recover = editable && self.preset_error.is_some() && self.preset_load.is_none();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(ds::MUTED))
                            .child(i18n::text("outmcp.preset.saved.list")),
                    )
                    .children(recover.then(|| {
                        ds::action(
                            "outmcp-preset-recover",
                            "history",
                            i18n::action("outmcp.preset.recover"),
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let result = this.prepare_recovery(cx);
                            this.report(result, cx);
                        }))
                    })),
            )
            .children(self.preset_load.is_some().then(|| {
                div()
                    .px_2()
                    .child(muted(i18n::text("outmcp.preset.loading")))
            }))
            .children(self.preset_error.as_ref().map(|error| {
                div()
                    .px_2()
                    .text_xs()
                    .text_color(rgb(0xB42318))
                    .child(error.clone())
            }))
            .children(
                (items.is_empty() && self.preset_load.is_none() && self.preset_error.is_none())
                    .then(|| div().px_2().child(muted(i18n::text("outmcp.preset.empty")))),
            )
            .child(
                div()
                    .id("outmcp-presets-list")
                    .max_h(px(210.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(items.iter().enumerate().map(|(i, preset)| {
                        let preset = preset.clone();
                        let selected = self
                            .selected_preset
                            .as_ref()
                            .is_some_and(|p| same_preset(p, &preset));
                        let tip = approval_visible(preset.endpoint());
                        div()
                            .id(("outmcp-preset", i))
                            .h(px(48.))
                            .flex_shrink_0()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_md()
                            .bg(rgb(if selected { ds::SELECTED } else { ds::APP_BG }))
                            .when(editable, |d| {
                                d.cursor_pointer().hover(|s| s.bg(rgb(ds::HOVER)))
                            })
                            .child(ds::icon("bookmark", ds::MUTED, 16.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .truncate()
                                            .child(approval_visible(preset.name())),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(ds::MUTED))
                                            .truncate()
                                            .child(approval_visible(preset.server_id())),
                                    ),
                            )
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                            .when(editable, |d| {
                                d.on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_preset(preset.clone(), window, cx);
                                    cx.notify();
                                }))
                            })
                    })),
            )
    }
    fn render_new(&self, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let protocol = Button::new("outmcp-protocol")
            .small()
            .outline()
            .label(self.protocol.version())
            .tooltip(self.protocol.version())
            .dropdown_menu(move |mut menu, _, _| {
                for protocol in [McpProtocol::V2025_11_25, McpProtocol::V2026_07_28] {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(protocol.version()).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if this.phase == Phase::New && this.editable() {
                                    this.protocol = protocol;
                                }
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        let weak = cx.weak_entity();
        let route = Button::new("outmcp-route")
            .small()
            .outline()
            .label(i18n::text(self.route_choice.key()))
            .tooltip(i18n::text(self.route_choice.key()))
            .dropdown_menu(move |mut menu, _, _| {
                for choice in ROUTES {
                    let weak = weak.clone();
                    menu = menu.item(PopupMenuItem::new(i18n::text(choice.key())).on_click(
                        move |_, _, cx| {
                            let _ = weak.update(cx, |this, cx| {
                                if this.phase == Phase::New && this.editable() {
                                    this.route_choice = choice;
                                }
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        let loaded = self.preset_store.is_some() && self.preset_load.is_none();
        let selected = self.selected_preset.is_some();
        let stale = self.selected_preset.as_ref().is_some_and(|p| {
            !self
                .preset_store
                .as_ref()
                .is_some_and(|s| current_preset(s, p).is_ok())
        });
        let dirty = selected && !self.preset_draft_matches(cx);
        let can_save = loaded
            && !stale
            && (!selected || dirty)
            && !self.preset_name.read(cx).value().trim().is_empty()
            && !self.server_id.read(cx).value().trim().is_empty()
            && !self.endpoint.read(cx).value().trim().is_empty();
        let can_remove = loaded && selected && !stale;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ds::icon(
                        if selected { "bookmark" } else { "plug" },
                        ds::ACCENT,
                        22.,
                    ))
                    .child(heading(i18n::text(if selected {
                        "outmcp.preset.edit"
                    } else {
                        "outmcp.new"
                    })))
                    .child(div().flex_1())
                    .child(
                        action(
                            "outmcp-preset-save",
                            "bookmark",
                            if selected {
                                "outmcp.preset.update"
                            } else {
                                "outmcp.preset.save"
                            },
                            can_save,
                        )
                        .when(can_save, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.prepare_preset_change(false, cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .child(
                        action(
                            "outmcp-preset-remove",
                            "trash",
                            "outmcp.preset.remove",
                            can_remove,
                        )
                        .when(can_remove, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.prepare_preset_change(true, cx);
                                this.report(result, cx);
                            }))
                        }),
                    ),
            )
            .child(field("outmcp.preset.name", Input::new(&self.preset_name)))
            .child(field(
                "outmcp.id",
                Input::new(&self.server_id).disabled(selected),
            ))
            .child(field("outmcp.endpoint", Input::new(&self.endpoint)))
            .child(field("outmcp.protocol", protocol))
            .child(field(
                "outmcp.authentication",
                muted(i18n::text("outmcp.auth.none")),
            ))
            .child(field("outmcp.route", route))
            .children((self.route_choice == RouteChoice::Explicit).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(field(
                        "outmcp.proxy.endpoint",
                        Input::new(&self.route_endpoint),
                    ))
                    .child(field("outmcp.proxy.bypass", Input::new(&self.route_bypass)))
            }))
            .children(
                (self.route_choice != RouteChoice::Current)
                    .then(|| muted(i18n::text("outmcp.route.apply.first"))),
            )
            .children(stale.then(|| muted(i18n::text("outmcp.preset.stale"))))
            .children(
                (dirty && !stale && self.route_choice == RouteChoice::Current)
                    .then(|| muted(i18n::text("outmcp.preset.save.first"))),
            )
    }
    fn render_dashboard(&self, cx: &mut Context<Self>) -> Div {
        let Some(connection) = self.selected() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(muted(i18n::text("outmcp.select")));
        };
        let ready =
            connection.status == ConnectionStatus::Ready && self.manager.is_live(connection.id);
        let can_stop = self.manager.is_live(connection.id);
        let can_disconnect = connection.status != ConnectionStatus::Busy;
        let count = self.catalog.as_ref().map(|s| s.entries.len()).unwrap_or(0);
        let next = ready
            && self
                .catalog
                .as_ref()
                .is_some_and(|s| s.kind == self.kind && s.next_cursor.is_some());
        let advertised = connection.capabilities[if self.kind == CatalogKind::Tools {
            "tools"
        } else {
            "resources"
        }]
        .is_object();
        let endpoint = approval_visible(connection.endpoint.as_str());
        let server_identity = connection
            .server_info
            .as_ref()
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .map(approval_visible);
        let list = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(rgb(ds::LINE))
            .rounded_md()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(32.))
                    .flex_shrink_0()
                    .px_2()
                    .bg(rgb(ds::APP_BG))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .child(i18n::text(kind_key(self.kind))),
                    )
                    .child(muted(count.to_string())),
            )
            .children((count == 0).then(|| {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(ds::icon("list", ds::MUTED, 24.))
                    .child(muted(i18n::text("outmcp.catalog.required")))
            }))
            .children((count != 0).then(|| {
                div().flex_1().min_h_0().child(
                    uniform_list(
                        (
                            "outmcp-catalog",
                            self.catalog.as_ref().map(|s| s.revision).unwrap_or(0),
                        ),
                        count,
                        cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|i| {
                                    let kind = this.kind;
                                    let entry =
                                        &this.catalog.as_ref().expect("catalog view").entries[i];
                                    let identity =
                                        entry[kind_identity(kind)].as_str().unwrap_or("");
                                    let name = entry["title"]
                                        .as_str()
                                        .or_else(|| entry["name"].as_str())
                                        .unwrap_or(identity);
                                    let subtitle = entry["description"].as_str().unwrap_or("");
                                    let id = identity.to_owned();
                                    let tip = approval_visible(identity);
                                    let selected =
                                        this.selected_identity.as_deref() == Some(identity);
                                    div()
                                        .id(("outmcp-catalog-entry", i))
                                        .w_full()
                                        .h(px(55.))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_2()
                                        .border_b_1()
                                        .border_color(rgb(ds::LINE))
                                        .when(selected, |d| d.bg(rgb(ds::SELECTED)))
                                        .hover(|s| s.bg(rgb(ds::HOVER)))
                                        .cursor_pointer()
                                        .child(ds::icon(
                                            if kind == CatalogKind::Tools {
                                                "settings"
                                            } else {
                                                "document"
                                            },
                                            ds::ACCENT,
                                            18.,
                                        ))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .truncate()
                                                        .child(approval_visible(name)),
                                                )
                                                .children((!subtitle.is_empty()).then(|| {
                                                    muted(approval_visible(subtitle)).truncate()
                                                })),
                                        )
                                        .tooltip(move |window, cx| {
                                            gpui_component::tooltip::Tooltip::new(tip.clone())
                                                .build(window, cx)
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_entry(id.clone(), window, cx)
                                        }))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .min_h_0(),
                )
            }));
        let selected = self.selected_entry();
        let detail = div()
            .w(px(235.))
            .flex_shrink_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_1()
            .border_color(rgb(ds::LINE))
            .rounded_md()
            .children(selected.map(|entry| {
                let identity = entry[kind_identity(self.kind)].as_str().unwrap_or("");
                let description = entry["description"].as_str().unwrap_or("");
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(approval_visible(identity)),
                    )
                    .children((!description.is_empty()).then(|| {
                        muted(approval_visible(description))
                            .max_h(px(88.))
                            .overflow_hidden()
                    }))
                    .children((self.kind == CatalogKind::Tools).then(|| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(muted(i18n::text("outmcp.args")))
                            .child(Input::new(&self.args).h(px(156.)).disabled(!ready))
                    }))
            }))
            .children(
                selected
                    .is_none()
                    .then(|| muted(i18n::text("outmcp.select.tool"))),
            );
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(ds::icon(
                        "plug",
                        if ready { ds::ACCENT } else { ds::MUTED },
                        20.,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(approval_visible(&connection.server_id)),
                            )
                            .child(
                                div()
                                    .id("outmcp-endpoint-display")
                                    .text_xs()
                                    .text_color(rgb(ds::MUTED))
                                    .truncate()
                                    .child(endpoint.clone())
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(endpoint.clone())
                                            .build(window, cx)
                                    }),
                            ),
                    )
                    .child(muted(connection.protocol.version()))
                    .child(
                        action("outmcp-revoke", "stop", "outmcp.revoke", can_stop).when(
                            can_stop,
                            |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    let result = this.revoke_selected(cx);
                                    this.report(result, cx);
                                }))
                            },
                        ),
                    )
                    .child(
                        action(
                            "outmcp-disconnect",
                            "disconnect",
                            "outmcp.disconnect",
                            can_disconnect,
                        )
                        .when(can_disconnect, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.prepare_disconnect(cx);
                                this.report(result, cx);
                            }))
                        }),
                    ),
            )
            .children(server_identity.map(|name| muted(name).truncate()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .children(
                        [CatalogKind::Tools, CatalogKind::Resources]
                            .into_iter()
                            .enumerate()
                            .map(|(i, kind)| {
                                ds::action(
                                    ("outmcp-tab", i),
                                    if kind == CatalogKind::Tools {
                                        "settings"
                                    } else {
                                        "document"
                                    },
                                    i18n::selected(i18n::action(kind_key(kind)), self.kind == kind),
                                    true,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.choose_kind(kind, window, cx),
                                ))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        action(
                            "outmcp-catalog-review",
                            "list",
                            "outmcp.catalog",
                            ready && advertised,
                        )
                        .when(ready && advertised, |d| {
                            d.on_click(cx.listener(|this, _, _, cx| {
                                let result = this.prepare_catalog(this.kind, false, cx);
                                this.report(result, cx);
                            }))
                        }),
                    )
                    .child(
                        action("outmcp-next-page", "chevron-right", "outmcp.next", next).when(
                            next,
                            |d| {
                                d.on_click(cx.listener(|this, _, _, cx| {
                                    let result = this.prepare_catalog(this.kind, true, cx);
                                    this.report(result, cx);
                                }))
                            },
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .child(list)
                    .child(detail),
            )
    }
    fn render_document(&self, cx: &mut Context<Self>) -> Div {
        let count = self.document.as_ref().map(|d| d.rows.len()).unwrap_or(0);
        let title = self
            .reviewed
            .as_ref()
            .map(Reviewed::heading)
            .unwrap_or_else(|| i18n::text("outmcp.result").into());
        let result = self.phase == Phase::Result;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .child(ds::icon(
                        if result { "document" } else { "shield" },
                        ds::ACCENT,
                        20.,
                    ))
                    .child(heading(i18n::text(if result {
                        "outmcp.result"
                    } else {
                        "outmcp.review"
                    })))
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(title)),
            )
            .children(result.then(|| {
                muted(i18n::text(if self.result_error {
                    "outmcp.result.error"
                } else {
                    "outmcp.result.untrusted"
                }))
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .border_1()
                    .border_color(rgb(ds::LINE))
                    .rounded_md()
                    .p_2()
                    .child(
                        uniform_list(
                            ("outmcp-doc", self.generation),
                            count,
                            cx.processor(|this: &mut Self, range: std::ops::Range<usize>, _, _| {
                                range
                                    .map(|i| {
                                        div()
                                            .w_full()
                                            .h(px(19.))
                                            .font_family("monospace")
                                            .text_xs()
                                            .child(
                                                this.document
                                                    .as_mut()
                                                    .expect("document generation")
                                                    .show(i),
                                            )
                                    })
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .min_h_0(),
                    ),
            )
    }
    fn render_busy(&self) -> Div {
        let cancelling = self
            .pending
            .as_ref()
            .is_some_and(|p| p.cancel.load(Ordering::Acquire));
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(ds::icon(
                if cancelling { "stop" } else { "sync" },
                ds::ACCENT,
                30.,
            ))
            .child(heading(i18n::text(if cancelling {
                "outmcp.cancelling"
            } else {
                "outmcp.busy"
            })))
    }
    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let allow_back = matches!(self.phase, Phase::Review | Phase::Result) && !self.busy();
        let seen = self.document.as_ref().is_some_and(ExactDocument::all_seen);
        let allow_confirm =
            self.phase == Phase::Review && seen && self.reviewed.is_some() && !self.busy();
        let allow_prepare = match self.phase {
            Phase::New => {
                !self.busy()
                    && !self.server_id.read(cx).value().trim().is_empty()
                    && (self.route_choice != RouteChoice::Current
                        || (!self.endpoint.read(cx).value().trim().is_empty()
                            && (self.selected_preset.is_none() || self.preset_draft_matches(cx))))
            }
            Phase::Dashboard => {
                !self.busy()
                    && self.selected_entry().is_some()
                    && self.selected().is_some_and(|s| {
                        s.status == ConnectionStatus::Ready && self.manager.is_live(s.id)
                    })
            }
            _ => false,
        };
        let approve_key = self
            .reviewed
            .as_ref()
            .map(Reviewed::action_key)
            .unwrap_or("outmcp.confirm");
        // Separate immutable slots. Review and confirmation never occupy
        // the same hit target, including after an asynchronous prepare.
        div()
            .h(px(42.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_t_1()
            .border_color(rgb(ds::LINE))
            .child(
                div().w(px(96.)).child(
                    action(
                        "outmcp-close",
                        "close",
                        if self.busy() {
                            "outmcp.cancel"
                        } else {
                            "outmcp.close"
                        },
                        true,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_or_close(window, cx))),
                ),
            )
            .child(div().w(px(96.)).child(
                action("outmcp-back", "chevron-left", "outmcp.back", allow_back).when(
                    allow_back,
                    |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.back();
                            cx.notify();
                        }))
                    },
                ),
            ))
            .child(
                div().flex_1().min_w_0().children(
                    (self.phase == Phase::Review && !seen)
                        .then(|| muted(i18n::text("outmcp.review.remaining"))),
                ),
            )
            .child(div().w(px(102.)).child(
                action("outmcp-prepare", "shield", "outmcp.review", allow_prepare).when(
                    allow_prepare,
                    |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            let result = match this.phase {
                                Phase::New => {
                                    if this.route_choice == RouteChoice::Current {
                                        this.prepare_connect(cx)
                                    } else {
                                        this.prepare_route(cx)
                                    }
                                }
                                Phase::Dashboard => this.prepare_call(cx),
                                _ => Err(anyhow!(i18n::text("outmcp.stale"))),
                            };
                            this.report(result, cx);
                        }))
                    },
                ),
            ))
            .child(div().w(px(112.)).child(
                action("outmcp-confirm", "check", approve_key, allow_confirm).when(
                    allow_confirm,
                    |d| {
                        d.bg(rgb(ds::SELECTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let result = this.approve(cx);
                                this.report(result, cx);
                            }))
                    },
                ),
            ))
    }
}
impl Render for McpManagerDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.phase {
            Phase::New => self.render_new(cx),
            Phase::Dashboard => self.render_dashboard(cx),
            Phase::Busy => self.render_busy(),
            Phase::Review | Phase::Result => self.render_document(cx),
        };
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(rgb(ds::SURFACE))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_connections(cx))
                    .child(body),
            )
            .children((self.error.is_some()||self.notice.is_some()).then(||
                div().flex().flex_col().gap_1().py_1()
                    .flex_shrink_0()
                    .px_3()
                    .min_w_0()
                    .children(self.error.as_ref().map(|message| {
                        div()
                            .id("outmcp-error")
                            .text_sm()
                            .text_color(rgb(0xB42318))
                            .truncate()
                            .child(message.clone())
                            .tooltip({
                                let message = message.clone();
                                move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(message.clone())
                                        .build(window, cx)
                                }
                            })
                    }))
                    .children(self.notice.as_ref().filter(|_|self.error.is_none()).map(|text| {
                        div()
                            .id("outmcp-notice")
                            .text_sm()
                            .text_color(rgb(ds::MUTED))
                            .truncate()
                            .child(text.clone())
                            .tooltip({
                                let tip = text.clone();
                                move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone())
                                        .build(window, cx)
                                }
                            })
                    })),
            ))
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_review_requires_every_row_and_never_normalizes_hidden_controls() {
        let value = json!({"arguments":{"name":"x\u{202e}y","key":"\u{200b}"},"descriptor":{"name":"fixture"}});
        let mut view = ExactDocument::new(&value, MAX_EXACT_REVIEW).unwrap();
        assert!(!view.all_seen());
        let n = view.rows.len();
        assert!(view.rows.join("").contains("\\u202e") && view.rows.join("").contains("\\u200b"));
        for i in (0..n).rev() {
            let _ = view.show(i);
        }
        assert!(view.all_seen());
        assert!(ExactDocument::new(&json!({"data":"0123456789"}), 2).is_err());
    }
    #[test]
    fn generation_cancel_gate_cannot_deliver_late_reply() {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1);
        let pending = Pending {
            generation: 9,
            cancel: cancel.clone(),
            connection: None,
            rx,
        };
        drop(pending);
        assert!(cancel.load(Ordering::Acquire));
        assert!(tx.send(Ok(Reply::Disconnected)).is_err());
    }
}
