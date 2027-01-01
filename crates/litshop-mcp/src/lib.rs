//! Loopback-only, read-default MCP service and embedded OAuth authorization server.
//! Native approval is injected by the application. No remote authorization server
//! or browser-based approval button exists. Authorization state is process-local.
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use litshop_core::{LibraryReader, UnitManifest};
#[cfg(test)] mod phase_profile;
macro_rules! phase {
    ($label:expr,$expr:expr)=>{{
        #[cfg(test)] let started=std::time::Instant::now();
        let answer=$expr;
        #[cfg(test)] $crate::phase_profile::record($label,started.elapsed());
        answer
    }}
}
mod audit_group;
mod auth_store;
mod private_store;
mod mutation;
mod staged_upload;
mod research_prompts;
mod evidence_excerpt;
mod item_text;
mod evidence_note_read;
mod resources;
pub use resources::ATTACHMENT_SCOPE;
/// Static prompt descriptors for the trusted native application (no library access).
pub fn research_prompt_catalog() -> Value { research_prompts::list() }
pub use auth_store::AuditEntry;
use auth_store::{hex, now, Disk, Store};
pub use mutation::{
    FieldChange, MutationPlan, MutationRequest, MutationResult, WRITE_CREATE, WRITE_METADATA,
    WRITE_NOTES, WRITE_EVIDENCE_NOTES, WRITE_TRASH, WRITE_ATTACHMENTS, WRITE_STAGED_ATTACHMENTS, WRITE_BATCH_METADATA, BatchAction, BatchReview, BatchReviewEntry, BatchTagChange,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tiny_http::{Header, Method, Request, Response, StatusCode};
use url::Url;

const READ_SCOPE: &str = "library:read";
const MAX_BODY: u64 = 1024 * 1024;
const MAX_CLIENTS: usize = 128;
const MAX_PENDING: usize = 16;
const MAX_SCOPE_PREPARATIONS:usize=2;
const PREPARATION_TTL:Duration=Duration::from_secs(60);
const MAX_CODES: usize = 128;
const MAX_TOKENS: usize = 256;
const PENDING_TTL: Duration = Duration::from_secs(180);
const CODE_TTL: Duration = Duration::from_secs(60);
const TOKEN_TTL: Duration = Duration::from_secs(3600);
const MCP_VERSION: &str = "2025-11-25";
const MODERN_VERSION: &str = "2026-07-28";
const VERSIONS: &[&str] = &[MODERN_VERSION, MCP_VERSION, "2025-06-18", "2025-03-26"];
const REFRESH_TTL: u64 = 7 * 24 * 3600;
const MAX_FAMILIES: usize = 128;
const MAX_REFRESH_HISTORY: usize = 32768;
const COLLECTION_PREFIX: &str = "collection:read:";

/// Native display only; permission remains bound to the exact stored membership
/// key, not a display or historical path.
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
pub struct CollectionScopeDetail {
    pub membership_key:String,
    pub native_id:Option<String>,
    pub display_path:Option<String>,
    pub status:String,
}
fn collection_scope_details(root:&Path,keys:&[String])->Vec<CollectionScopeDetail>{
    let has_native=keys.iter().any(|k|k.starts_with("lit-collection:"));
    let organization=if has_native { LibraryReader::open(root).and_then(|r|r.organization()).ok() } else {None};
    let definitions=organization.as_ref().map(|org|org.collections.iter().map(|d|(d.id.as_str(),d)).collect::<BTreeMap<_,_>>()).unwrap_or_default();
    keys.iter().map(|key|{
        if !key.starts_with("lit-collection:"){
            return CollectionScopeDetail{membership_key:key.clone(),native_id:None,display_path:Some(key.clone()),status:"legacy_literal".into()};
        }
        let Some(id)=litshop_core::collection_id_from_membership(key) else {
            return CollectionScopeDetail{membership_key:key.clone(),native_id:None,display_path:None,status:"invalid_key".into()};
        };
        let mut current=Some(id);let mut seen=BTreeSet::new();let mut parts=Vec::new();let mut valid=organization.is_some();
        while valid {
            let Some(next)=current else{break};
            let Some(d)=definitions.get(next) else{valid=false;break};
            if d.deleted||!seen.insert(next){valid=false;break;}
            parts.push(d.name.as_str());current=d.parent_id.as_deref();
        }
        parts.reverse();
        CollectionScopeDetail{membership_key:key.clone(),native_id:Some(id.into()),display_path:valid.then(||parts.join("/")),status:(if valid{"active"}else if organization.is_none(){"unavailable"}else{"missing_or_deleted"}).into()}
    }).collect()
}
/// A request shown on the application's own approval surface.
/// The client name is self-declared (not a verified identity).
#[derive(Clone, Debug, Serialize)]
pub struct ApprovalRequest {
    pub request_id: String,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub scope: String,
    pub resource: String,
    pub library_root: PathBuf,
    pub expires_in: u64,
    pub collections: Vec<String>,
    pub collection_details:Vec<CollectionScopeDetail>,
    pub refresh_allowed: bool,
    pub grant_expires_in: u64,
    pub approved_items: usize,
    pub write_scopes: Vec<String>,
    pub attachment_read_allowed: bool,
}

type ApprovalHandler = Arc<dyn Fn(ApprovalRequest) -> bool + Send + Sync>;
// Present only for explicitly bound native-owner serving.
type OwnerServeGuard=Arc<dyn Fn()->Result<()>+Send+Sync>;

#[derive(Clone, Serialize, Deserialize)]
struct Client {
    name: String,
    redirects: Vec<String>,
    #[serde(default)]
    refresh: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Capability {
    library: bool,
    collections: Vec<String>,
    approved_ids: BTreeSet<String>,
    offline: bool,
    #[serde(default)]
    attachment_read: bool,
    #[serde(default)]
    writes: BTreeSet<String>,
}
impl Capability {
    #[cfg(test)]
    fn library() -> Self {
        Self {
            library: true,
            collections: vec![],
            approved_ids: BTreeSet::new(),
            offline: false,
            attachment_read: false,
            writes: BTreeSet::new(),
        }
    }
    fn scope(&self) -> String {
        let mut names = if self.library {
            vec![READ_SCOPE.to_owned()]
        } else {
            self.collections
                .iter()
                .map(|c| {
                    format!(
                        "{COLLECTION_PREFIX}{}",
                        URL_SAFE_NO_PAD.encode(c.as_bytes())
                    )
                })
                .collect::<Vec<_>>()
        };
        if self.offline {
            names.push("offline_access".into());
        }
        if self.attachment_read { names.push(ATTACHMENT_SCOPE.into()); }
        names.extend(self.writes.iter().cloned());
        names.join(" ")
    }
    fn live_collection_keys(&self,root:&Path)->BTreeSet<String>{
        collection_scope_details(root,&self.collections).into_iter()
            .filter(|d|d.status=="active"||d.status=="legacy_literal")
            .map(|d|d.membership_key).collect()
    }
    fn permits_with_keys(&self,m:&UnitManifest,live:&BTreeSet<String>)->bool{
        !m.deleted&&(self.library||(self.approved_ids.contains(&m.id)&&m.metadata.collections.iter().any(|c|live.contains(c))))
    }
    fn permits_live(&self,root:&Path,m:&UnitManifest)->bool{
        self.permits_with_keys(m,&self.live_collection_keys(root))
    }
}
fn parse_capability_spec(raw: &str) -> Result<Capability> {
    let values = raw.split_ascii_whitespace().collect::<Vec<_>>();
    if values.len() > 32 {
        bail!("too many scopes")
    }
    let mut cap = Capability {
        library: values.is_empty(),
        collections: vec![],
        approved_ids: BTreeSet::new(),
        offline: false,
            attachment_read: false,
        writes: BTreeSet::new(),
    };
    for value in values {
        if value == READ_SCOPE {
            cap.library = true;
        } else if value == "offline_access" {
            cap.offline = true;
        } else if value == ATTACHMENT_SCOPE {
            cap.attachment_read = true;
        } else if mutation::WRITE_SCOPES.contains(&value) {
            cap.writes.insert(value.to_owned());
        } else if let Some(enc) = value.strip_prefix(COLLECTION_PREFIX) {
            let decoded = URL_SAFE_NO_PAD.decode(enc)?;
            let name = String::from_utf8(decoded)?;
            if name.is_empty()
                || name.len() > 1024
                || name.chars().any(char::is_control)
                || URL_SAFE_NO_PAD.encode(name.as_bytes()) != enc
            {
                bail!("invalid collection scope")
            }
            if name.starts_with("lit-collection:")&&litshop_core::collection_id_from_membership(&name).is_none(){
                bail!("invalid native collection membership key");
            }
            if !cap.collections.contains(&name) {cap.collections.push(name);}
        } else {
            bail!("unknown scope")
        }
    }
    if cap.library && !cap.collections.is_empty() {
        bail!("mixed whole-library and collection scopes")
    }
    if !cap.library {
        if cap.collections.is_empty() {
            bail!("read scope required")
        }
        cap.collections.sort();
    }
    if cap.writes.contains(WRITE_TRASH) && !cap.library { bail!("trash requires whole-library read scope"); }
    if cap.writes.contains(WRITE_BATCH_METADATA) && !cap.library { bail!("metadata batch requires whole-library read scope"); }
    if cap.writes.contains(WRITE_CREATE) && !cap.library {
        bail!("creation requires whole-library read scope")
    }
    Ok(cap)
}
/// Native consent construction only. The sealed public membership
/// projection identifies candidates before any native manifest hydration.
/// A stale/missing projection cannot widen a request or reconstruct private
/// data. The exact stable key set/definitions are rechecked after preparation.
fn prepare_capability(
    root:&Path, mut cap:Capability,
    mut progress:impl FnMut(usize,usize)->Result<()>,
)->Result<(Capability,Vec<CollectionScopeDetail>)>{
    if cap.library{return Ok((cap,vec![]));}
    let initial=collection_scope_details(root,&cap.collections);
    let live=initial.iter().filter(|d|matches!(d.status.as_str(),"active"|"legacy_literal"))
        .map(|d|d.membership_key.clone()).collect::<BTreeSet<_>>();
    let reader=LibraryReader::open(root)?;
    // Even an empty/missing scope is reviewed natively as a zero-item
    // requested scope. No existence or count is returned to the HTTP page.
    // Require the same sealed projection even for an empty key set:
    // a broken index must not become a pre-consent collection-existence
    // oracle by returning a fast empty success for missing definitions.
    cap.approved_ids=reader.collection_approval_ids_with_progress(&live,100_000,&mut progress)?;
    let details=collection_scope_details(root,&cap.collections);
    anyhow::ensure!(initial==details,"collection definitions changed preparing native approval");
    Ok((cap,details))
}
#[cfg(test)]
fn parse_capability(root:&Path,raw:&str)->Result<Capability>{
    Ok(prepare_capability(root,parse_capability_spec(raw)?,|_,_|Ok(()))?.0)
}
#[derive(Clone, Serialize, Deserialize)]
struct Family {
    client_id: String,
    resource: String,
    cap: Capability,
    expires: u64,
    revoked: bool,
    rotations: u16,
}
#[derive(Clone, Serialize, Deserialize)]
struct RefreshEntry {
    family: String,
    used: bool,
}
#[derive(Debug, Clone, Serialize)]
pub struct AuthorizationSummary {
    pub family_id: String,
    pub client_id: String,
    pub client_name: String,
    pub scope: String,
    pub collections: Vec<String>,
    pub collection_details:Vec<CollectionScopeDetail>,
    pub expires: u64,
    pub revoked: bool,
}

/// Device-local registrations only. Names are self-declared; no bearer,
/// refresh token, verifier or authorization code is present.
#[derive(Debug, Clone, Serialize)]
pub struct RegisteredClientSummary {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    pub refresh_allowed: bool,
    pub active_authorizations: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Preparing,
    Waiting,
    Approved,
    Denied,
    Unavailable,
}
struct Pending {
    client_id: String,
    redirect_uri: String,
    state: String,
    challenge: String,
    resource: String,
    expires: Instant,
    decision: Decision,
    progress:Option<(usize,usize)>,
    cap: Capability,
}
struct CodeGrant {
    cap: Capability,
    client_id: String,
    redirect_uri: String,
    challenge: String,
    resource: String,
    expires: Instant,
}
#[derive(Clone)]
struct AccessGrant {
    grant_id: String,
    // Immutable approved snapshot can be large (up to 100k item IDs). Every
    // authenticated request/recheck shares it; the authorization lock still
    // checks current token, expiry, revocation and live membership.
    cap: Arc<Capability>,
    family: Option<String>,
    client_id: String,
    resource: String,
    expires: Instant,
}
#[derive(Clone)]
struct LegacySession {
    grant_id: String,
    version: String,
    expires: Instant,
}
#[derive(Default)]
struct AuthState {
    consent_epoch: u64,
    clients: HashMap<String, Client>,
    pending: HashMap<String, Pending>,
    codes: HashMap<[u8; 32], CodeGrant>,
    tokens: HashMap<[u8; 32], AccessGrant>,
    families: HashMap<String, Family>,
    refresh: HashMap<String, RefreshEntry>,
    store: Option<Store>,
    faulted: bool,
    sessions: HashMap<[u8; 32], LegacySession>,
}
impl AuthState {
    fn prune(&mut self) {
        let now = Instant::now();
        self.pending.retain(|_, x| x.expires > now);
        self.codes.retain(|_, x| x.expires > now);
        self.tokens.retain(|_, x| x.expires > now);
        let seconds = auth_store::now();
        self.families.retain(|_, f| f.expires > seconds);
        self.refresh
            .retain(|_, r| self.families.contains_key(&r.family));
        self.tokens.retain(|_, a| {
            a.family
                .as_ref()
                .map(|id| self.families.get(id).map(|f| !f.revoked).unwrap_or(false))
                .unwrap_or(true)
        });
        self.sessions.retain(|_, session| {
            session.expires > now && self.tokens.values().any(|t| t.grant_id == session.grant_id)
        });
    }
    fn persistent(store: Store) -> Result<Self> {
        let disk = store.load()?;
        let mut this = Self {
            clients: disk.clients,
            families: disk.families,
            refresh: disk.refresh,
            store: Some(store),
            ..Default::default()
        };
        this.prune();
        Ok(this)
    }
    fn is_faulted(&self)->bool{self.faulted||self.store.as_ref().is_some_and(Store::read_faulted)}
    /// One-way active-service fault on native library identity replacement.
    /// No marker/root path enters the public error or audit payload.
    fn verify_library(&mut self)->bool{
        if self.is_faulted(){return false;}
        if self.store.as_ref().is_some_and(|s|!s.library_matches()){
            let _=self.audit("native-library","library_identity_changed","service_faulted","");
            self.faulted=true;
            self.pending.clear();self.codes.clear();self.tokens.clear();self.sessions.clear();
            return false;
        }
        true
    }
    fn disk(&self)->Disk{
        Disk{clients:self.clients.clone(),families:self.families.clone(),refresh:self.refresh.clone()}
    }
    #[cfg(test)]
    fn save(&mut self)->Result<()>{
        if let Some(store)=&self.store {
            if let Err(e)=store.save(&self.disk()){self.faulted=true;return Err(e);}
        }
        Ok(())
    }
    fn save_audit(&mut self,client:&str,event:&str,outcome:&str,scope:&str)->Result<()>{
        if let Some(store)=&self.store {
            if let Err(e)=store.save_and_audit(&self.disk(),client,event,outcome,scope){self.faulted=true;return Err(e);}
        }
        Ok(())
    }
    fn audit(&mut self, client: &str, event: &str, outcome: &str, scope: &str) -> Result<()> {
        if let Some(store) = &self.store {
            if let Err(e) = store.audit(client, event, outcome, scope) {
                self.faulted = true;
                return Err(e);
            }
        }
        Ok(())
    }
    fn revoke_family(&mut self, id: &str) {
        if let Some(f) = self.families.get_mut(id) {
            f.revoked = true;
        }
        self.tokens.retain(|_, a| a.family.as_deref() != Some(id));
        self.sessions.retain(|_, session| session.grant_id != id);
    }
    fn summaries(&self) -> Vec<AuthorizationSummary> {
        let mut out = self
            .families
            .iter()
            .map(|(id, f)| AuthorizationSummary {
                family_id: id.clone(),
                client_id: f.client_id.clone(),
                client_name: self
                    .clients
                    .get(&f.client_id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default(),
                scope: f.cap.scope(),
                collections: f.cap.collections.clone(),
                collection_details:vec![],
                expires: f.expires,
                revoked: f.revoked,
            })
            .collect::<Vec<_>>();
        for token in self.tokens.values().filter(|a| a.family.is_none()) {
            out.push(AuthorizationSummary {
                family_id: token.grant_id.clone(),
                client_id: token.client_id.clone(),
                client_name: self
                    .clients
                    .get(&token.client_id)
                    .map(|c| c.name.clone())
                    .unwrap_or_default(),
                scope: token.cap.scope(),
                collections: token.cap.collections.clone(),
                collection_details:vec![],
                expires: now()
                    + token
                        .expires
                        .saturating_duration_since(Instant::now())
                        .as_secs(),
                revoked: false,
            });
        }
        out
    }
}
struct ServerState {
    cursor_key: [u8;32],
    auth: Mutex<AuthState>,
    root: PathBuf,
    origin: String,
    resource: String,
    approval: ApprovalHandler,
    active_approvals: AtomicUsize,
    active_preparations:AtomicUsize,
    active_requests: AtomicUsize,
    stopping: AtomicBool,
    mutator: Option<mutation::Mutator>,
    active_mutations: AtomicUsize,
    active_read_tools:AtomicUsize,
    active_attachment_reads:AtomicUsize,
    read_audit:std::sync::OnceLock<audit_group::GroupAudit>,
    #[cfg(test)] disable_read_group:bool,
    #[cfg(test)] force_read_group:bool,
    #[cfg(test)] profile:Option<phase_profile::Probe>,
    #[cfg(test)] release_hook:Option<Arc<dyn Fn()+Send+Sync>>,
    #[cfg(test)] preparation_hook:Option<Arc<dyn Fn()+Send+Sync>>,
    #[cfg(test)] profile_baseline:AtomicBool,
}

fn secret() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn hash(s: &str) -> [u8; 32] {
    Sha256::digest(s.as_bytes()).into()
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(hash(verifier))
}
fn verifier_valid(s: &str) -> bool {
    (43..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}
fn challenge_valid(s: &str) -> bool {
    s.len() == 43
        && URL_SAFE_NO_PAD
            .decode(s)
            .map(|b| b.len() == 32)
            .unwrap_or(false)
}
fn redirect_valid(uri: &str) -> bool {
    let Ok(url) = Url::parse(uri) else {
        return false;
    };
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.query().is_some()
        || url.port().filter(|p| *p > 0).is_none()
        || uri != url.as_str()
    {
        return false;
    }
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    }
}

fn make_state(
    root: &Path,
    address: SocketAddr,
    approval: ApprovalHandler,
) -> Result<Arc<ServerState>> {
    if !address.ip().is_loopback() || address.port() == 0 || address.port() == 80 {
        bail!("MCP must bind a specified nonzero loopback IP address/port");
    }
    let origin = format!("http://{address}");
    Ok(Arc::new(ServerState {
        cursor_key: hash(&secret()),
        auth: Mutex::new(AuthState::default()),
        root: root.to_path_buf(),
        resource: format!("{origin}/mcp"),
        origin,
        approval,
        active_approvals: AtomicUsize::new(0),
        active_preparations:AtomicUsize::new(0),
        active_requests: AtomicUsize::new(0),
        stopping: AtomicBool::new(false),
        mutator: None,
        active_mutations: AtomicUsize::new(0),
        active_read_tools:AtomicUsize::new(0),
        active_attachment_reads:AtomicUsize::new(0),
        read_audit:std::sync::OnceLock::new(),
        #[cfg(test)] disable_read_group:false,
        #[cfg(test)] force_read_group:false,
        #[cfg(test)] profile:None,
        #[cfg(test)] release_hook:None,
        #[cfg(test)] preparation_hook:None,
        #[cfg(test)] profile_baseline:AtomicBool::new(false),
    }))
}
/// CLI entrypoint. For desktop integration use [serve_with_approval].
/// Every authorization needs a new explicit confirmation at this console.
/// Revocation is supported; short access/session state is process-local, explicitly approved offline refresh metadata persists until revoked or expired.
pub fn serve(library_root: &Path, address: SocketAddr) -> Result<()> {
    let console = Arc::new(Mutex::new(()));
    serve_with_approval(library_root, address, move |request| {
        let Ok(_guard) = console.lock() else {
            return false;
        };
        // JSON formatting escapes terminal control characters from self-declared
        // client metadata; never print raw user-controlled terminal sequences.
        eprintln!("\nLocal OAuth request (client name is self-declared):");
        match serde_json::to_string_pretty(&request) {
            Ok(s) => eprintln!("{s}"),
            Err(_) => return false,
        }
        eprint!("Authorize requested read-only access{}? Type YES to approve: ",if request.attachment_read_allowed {" including original attachment bytes"}else{""});
        let _ = io::stderr().flush();
        let mut answer = String::new();
        io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "YES"
    })
}

/// Starts the local MCP server. The native callback runs on a separate thread
/// and must return true only following explicit human consent. Panics, timeout,
/// and denied requests never produce a token. Do not use a permissive callback.
pub fn serve_with_approval(
    library_root: &Path,
    address: SocketAddr,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
) -> Result<()> {
    serve_until(
        library_root,
        address,
        Arc::new(AtomicBool::new(false)),
        approve,
    )
}

/// Native host lifecycle. Set `shutdown` to true to stop accepting requests
/// and revoke all process-local grants. A host should also dismiss and deny any
/// outstanding approval cards on stop. Do not reuse the shutdown flag for restart.
pub fn serve_until(
    library_root: &Path,
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
) -> Result<()> {
    let base = auth_store::default_base()?;
    serve_with_store(library_root, address, shutdown, &base, approve)
}
/// Explicit separate device-local store path, useful for profile isolation and tests.
pub fn serve_with_store(
    library_root: &Path,
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    store_base: &Path,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
) -> Result<()> {
    let reader = LibraryReader::open(library_root)?;
    let state = make_state(reader.root(), address, Arc::new(approve))?;
    let server = tiny_http::Server::http(address)
        .map_err(|e| anyhow::anyhow!("binding loopback MCP server: {e}"))?;
    *state.auth.lock().unwrap() =
        AuthState::persistent(Store::open(store_base, reader.root(), &state.origin)?)?;
    run_server(state, server, shutdown)
}
/// Native-only scope preparation state. No browser request capability or
/// token/code is exposed; remote polling shows generic waiting instead.
#[derive(Clone,Debug,Serialize)]
pub struct ScopePreparationSummary{
    pub preparation_id:String,
    pub client_id:String,
    pub client_name:String,
    pub verified_candidates:usize,
    pub total_candidates:Option<usize>,
    pub expires_in:u64,
}
/// Native management handle for UI listing and revoking grants, no raw secrets.
#[derive(Clone)]
pub struct McpControl {
    state: Arc<ServerState>,
}
impl McpControl {
    /// Native management only: distinguish a faulted/expired server from an
    /// empty collection of grants. Revalidates actual library identity.
    pub fn owner_available(&self)->bool{
        !self.state.stopping.load(Ordering::Acquire) &&
            self.state.auth.lock().is_ok_and(|mut a| a.verify_library())
    }
    /// True only after serving initialized the durable read-audit group.
    pub fn owner_ready(&self)->bool{self.state.read_audit.get().is_some()&&self.owner_available()}
    /// Internal native callback fence. The browser polling request ID must
    /// remain private to the host; never expose it in a management DTO.
    pub fn owner_approval_waiting(&self, request_id:&str)->bool{
        let Ok(mut a)=self.state.auth.lock() else{return false};
        a.prune();
        !self.state.stopping.load(Ordering::Acquire) && a.verify_library() &&
            a.pending.get(request_id).is_some_and(|p|p.decision==Decision::Waiting)
    }

    pub fn scope_preparations(&self)->Vec<ScopePreparationSummary>{
        let mut a=self.state.auth.lock().unwrap();a.prune();
        if self.state.stopping.load(Ordering::Acquire)||!a.verify_library(){return vec![];}
        let now=Instant::now();
        let mut rows=a.pending.iter().filter(|(_,p)|p.decision==Decision::Preparing).filter_map(|(id,p)|{
            let client=a.clients.get(&p.client_id)?;
            Some(ScopePreparationSummary{preparation_id:hex(&hash(id)),client_id:p.client_id.clone(),client_name:client.name.clone(),
                verified_candidates:p.progress.map(|v|v.0).unwrap_or(0),total_candidates:p.progress.map(|v|v.1),
                expires_in:p.expires.saturating_duration_since(now).as_secs()})
        }).collect::<Vec<_>>();
        rows.sort_by(|a,b|a.client_name.cmp(&b.client_name).then(a.client_id.cmp(&b.client_id)));
        rows
    }
    /// Cancel exactly one still-preparing native request. Only the hashed
    /// management identity is accepted, never a browser request token. The
    /// worker's next gate discards all partial state; existing client/grants
    /// and unrelated preparation requests are unchanged.
    pub fn cancel_scope_preparation(&self,preparation_id:&str)->Result<()>{
        anyhow::ensure!(preparation_id.len()==64&&preparation_id.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase()),"invalid preparation identity");
        let mut a=self.state.auth.lock().unwrap();a.prune();
        anyhow::ensure!(!self.state.stopping.load(Ordering::Acquire)&&a.verify_library(),"MCP management handle unavailable");
        let id=a.pending.iter().find(|(id,p)|p.decision==Decision::Preparing&&hex(&hash(id))==preparation_id)
            .map(|(id,_)|id.clone()).context("scope preparation no longer pending")?;
        let (client,scope)={let p=&a.pending[&id];(p.client_id.clone(),p.cap.scope())};
        a.audit(&client,"native_cancel_scope_prepare","deny",&scope)?;
        if let Some(p)=a.pending.get_mut(&id){p.decision=Decision::Denied;p.progress=None;}
        Ok(())
    }
    pub fn authorizations(&self) -> Vec<AuthorizationSummary> {
        let mut summaries={
            let mut a=self.state.auth.lock().unwrap();a.prune();a.summaries()
        };
        // Native-only labels resolved outside the auth mutex; raw scope keys
        // and snapshot counts remain authoritative.
        let keys=summaries.iter().flat_map(|s|s.collections.iter().cloned()).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
        let details=collection_scope_details(&self.state.root,&keys).into_iter().map(|d|(d.membership_key.clone(),d)).collect::<BTreeMap<_,_>>();
        for s in &mut summaries{s.collection_details=s.collections.iter().filter_map(|k|details.get(k).cloned()).collect();}
        summaries
    }
    pub fn audit(&self, limit: usize) -> Result<Vec<AuditEntry>> {
        let a = self.state.auth.lock().unwrap();
        match &a.store {
            Some(s) => s.audits(limit),
            None => Ok(vec![]),
        }
    }
    pub fn registered_clients(&self) -> Vec<RegisteredClientSummary> {
        let mut a=self.state.auth.lock().unwrap();
        a.prune();
        let grants=a.summaries();
        let mut rows=a.clients.iter().map(|(id,c)| RegisteredClientSummary {
            client_id:id.clone(), client_name:c.name.clone(),redirect_uris:c.redirects.clone(),
            refresh_allowed:c.refresh,
            active_authorizations:grants.iter().filter(|g|g.client_id==*id&&!g.revoked).count(),
        }).collect::<Vec<_>>();
        rows.sort_by(|a,b|a.client_name.cmp(&b.client_name).then(a.client_id.cmp(&b.client_id)));
        rows
    }
    /// Forget one self-registered client and invalidate all of its credentials,
    /// including pending native consent and unexchanged authorization codes.
    /// This frees registry capacity without granting any replacement client.
    pub fn remove_client(&self, id:&str) -> Result<()> {
        if self.state.stopping.load(Ordering::Acquire) {
            bail!("MCP management handle expired");
        }
        let mut a=self.state.auth.lock().unwrap();
        if a.is_faulted(){bail!("authorization store unavailable");}
        if !a.clients.contains_key(id){bail!("unknown client");}
        let families=a.families.iter().filter(|(_,f)|f.client_id==id).map(|(i,_)|i.clone()).collect::<BTreeSet<_>>();
        let grants=a.tokens.values().filter(|t|t.client_id==id).map(|t|t.grant_id.clone()).collect::<BTreeSet<_>>();
        a.pending.retain(|_,p|p.client_id!=id);
        a.codes.retain(|_,c|c.client_id!=id);
        a.tokens.retain(|_,t|t.client_id!=id);
        a.sessions.retain(|_,session|!grants.contains(&session.grant_id)&&!families.contains(&session.grant_id));
        a.refresh.retain(|_,r|!families.contains(&r.family));
        a.families.retain(|_,f|f.client_id!=id);
        a.clients.remove(id);
        a.save_audit(id,"native_remove_client","ok","")
    }
    pub fn revoke_all(&self) -> Result<()> {
        if self.state.stopping.load(Ordering::Acquire) {
            bail!("MCP management handle expired")
        }
        let mut a = self.state.auth.lock().unwrap();
        a.consent_epoch=a.consent_epoch.checked_add(1).ok_or_else(||anyhow::anyhow!("consent epoch exhausted"))?;
        let ids = a.families.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            a.revoke_family(&id);
        }
        a.tokens.clear();
        a.sessions.clear();
        a.pending.clear();
        a.codes.clear();
        a.save_audit("native-user", "revoke_all", "ok", "")
    }
    pub fn revoke_family(&self, id: &str) -> Result<()> {
        if self.state.stopping.load(Ordering::Acquire) {
            bail!("MCP management handle expired")
        }
        let mut a = self.state.auth.lock().unwrap();
        if a.families.contains_key(id) {
            a.revoke_family(id);
        } else if a.tokens.values().any(|t| t.grant_id == id) {
            a.tokens.retain(|_, t| t.grant_id != id);
            a.sessions.retain(|_, s| s.grant_id != id);
        } else {
            bail!("unknown authorization")
        }
        a.save_audit("native-user", "revoke_family", "ok", "")
    }
}
/// Same server, plus a native management notification containing a live handle.
pub fn serve_controlled(
    library_root: &Path,
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
    ready: impl FnOnce(McpControl),
) -> Result<()> {
    serve_controlled_with_store(library_root,address,shutdown,&auth_store::default_base()?,approve,ready)
}
/// Read-only server with a native management handle and an explicit private
/// device-store path. Useful for independent application profiles and tests.
pub fn serve_controlled_with_store(
    library_root:&Path,address:SocketAddr,shutdown:Arc<AtomicBool>,store_base:&Path,
    approve:impl Fn(ApprovalRequest)->bool+Send+Sync+'static,
    ready:impl FnOnce(McpControl),
)->Result<()> {
    serve_controlled_with_store_inner(library_root,address,shutdown,store_base,None,approve,ready)
}
/// Native owner host may retain an additional startup-reviewed physical root
/// binding. Revalidate before opening storage and again before publishing a
/// handle / serving any requests. The existing OAuth library marker guard
/// remains in force for every request; this does not authorize a new root.
pub fn serve_controlled_with_store_checked(
    library_root:&Path,address:SocketAddr,shutdown:Arc<AtomicBool>,store_base:&Path,
    verify:impl Fn()->Result<()>+Send+Sync+'static,
    approve:impl Fn(ApprovalRequest)->bool+Send+Sync+'static,
    ready:impl FnOnce(McpControl),
)->Result<()> {
    serve_controlled_with_store_inner(library_root,address,shutdown,store_base,Some(Arc::new(verify)),approve,ready)
}
fn verify_owner_binding(guard:&Option<OwnerServeGuard>)->Result<()>{
    if let Some(verify)=guard{verify()?;}
    Ok(())
}
fn serve_controlled_with_store_inner(
    library_root:&Path,address:SocketAddr,shutdown:Arc<AtomicBool>,store_base:&Path,
    verify:Option<OwnerServeGuard>,
    approve:impl Fn(ApprovalRequest)->bool+Send+Sync+'static,
    ready:impl FnOnce(McpControl),
)->Result<()> {
    verify_owner_binding(&verify)?;
    anyhow::ensure!(!shutdown.load(Ordering::Acquire),"native owner closed");
    let root = LibraryReader::open(library_root)?;
    let state = make_state(root.root(), address, Arc::new(approve))?;
    let server = tiny_http::Server::http(address)
        .map_err(|e| anyhow::anyhow!("binding loopback MCP server: {e}"))?;
    verify_owner_binding(&verify)?;
    *state.auth.lock().unwrap() = AuthState::persistent(Store::open(
        store_base,root.root(),&state.origin,
    )?)?;
    verify_owner_binding(&verify)?;
    anyhow::ensure!(!shutdown.load(Ordering::Acquire),"native owner closed");
    ready(McpControl { state: state.clone() });
    run_server_checked(state, server, shutdown, verify)
}
/// Explicitly enabled write mode. The native host must display each
/// MutationRequest and call its sealed apply method on the sole Core writer
/// only after human confirmation. Without this handler the service is read-only.
pub fn serve_controlled_with_mutations(
    library_root: &Path,
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
    mutate: impl Fn(MutationRequest) -> Result<MutationResult> + Send + Sync + 'static,
    ready: impl FnOnce(McpControl),
) -> Result<()> {
    serve_mutations_with_store(
        library_root,
        address,
        shutdown,
        &auth_store::default_base()?,
        approve,
        mutate,
        ready,
    )
}
pub fn serve_mutations_with_store(
    library_root: &Path,
    address: SocketAddr,
    shutdown: Arc<AtomicBool>,
    store_base: &Path,
    approve: impl Fn(ApprovalRequest) -> bool + Send + Sync + 'static,
    mutate: impl Fn(MutationRequest) -> Result<MutationResult> + Send + Sync + 'static,
    ready: impl FnOnce(McpControl),
) -> Result<()> {
    let root = LibraryReader::open(library_root)?;
    let mut state = make_state(root.root(), address, Arc::new(approve))?;
    Arc::get_mut(&mut state)
        .expect("fresh server state")
        .mutator = Some(Arc::new(mutate));
    let server = tiny_http::Server::http(address)
        .map_err(|e| anyhow::anyhow!("binding loopback MCP server: {e}"))?;
    *state.auth.lock().unwrap() =
        AuthState::persistent(Store::open(store_base, root.root(), &state.origin)?)?;
    ready(McpControl {
        state: state.clone(),
    });
    run_server(state, server, shutdown)
}
fn run_server(
    state: Arc<ServerState>,
    server: tiny_http::Server,
    shutdown: Arc<AtomicBool>,
) -> Result<()> {
    run_server_checked(state,server,shutdown,None)
}
fn run_server_checked(
    state: Arc<ServerState>,
    server: tiny_http::Server,
    shutdown: Arc<AtomicBool>,
    verify:Option<OwnerServeGuard>,
) -> Result<()> {
    // Invalidate the native handle and close the read-audit sender on every
    // server exit, including startup or receive errors.
    struct ServerExit<'a>(&'a ServerState);
    impl Drop for ServerExit<'_>{fn drop(&mut self){
        let state=self.0;
        state.stopping.store(true,Ordering::Release);
        if let Some(group)=state.read_audit.get(){group.close();}
        if let Ok(mut a)=state.auth.lock(){
            a.tokens.clear();a.sessions.clear();a.pending.clear();a.codes.clear();
        }
    }}
    let _exit=ServerExit(&state);
    // Only the actual serving path starts a second validated WAL/FULL
    // connection. Test-only legacy phase profiles retain original behavior.
    let enable_group = {
        #[cfg(test)] { !state.disable_read_group && state.profile.is_none() }
        #[cfg(not(test))] { true }
    };
    if enable_group {
        let a=state.auth.lock().unwrap();
        if let Some(store)=&a.store{
            state.read_audit.set(store.start_group()?).map_err(|_|anyhow::anyhow!("read audit writer already started"))?;
        }
    }
    eprintln!("MCP resource: {}", state.resource);
    let mut next_stage_cleanup=Instant::now();
    while !shutdown.load(Ordering::Acquire)&&!state.stopping.load(Ordering::Acquire) {
        verify_owner_binding(&verify)?;
        if state.mutator.is_some()&&Instant::now()>=next_stage_cleanup{
            next_stage_cleanup=Instant::now()+Duration::from_secs(60);
            let weak=Arc::downgrade(&state);
            let _=thread::Builder::new().name("lit-mcp-stage-expiry".into()).spawn(move||{
                if let Some(state)=weak.upgrade(){let _=mutation::staged_transport::cleanup_existing(&state);}
            });
        }
        let Some(mut request) = server.recv_timeout(Duration::from_millis(100))? else {
            continue;
        };
        if shutdown.load(Ordering::Acquire)||state.stopping.load(Ordering::Acquire) {
            let _ = request.respond(oauth_error(503, "temporarily_unavailable"));
            break;
        }
        verify_owner_binding(&verify)?;
        if state.active_requests.load(Ordering::Acquire) >= 16 {
            let _ = request.respond(oauth_error(429, "temporarily_unavailable"));
            continue;
        }
        state.active_requests.fetch_add(1, Ordering::AcqRel);
        let inner = state.clone();
        let worker_guard=verify.clone();
        #[cfg(test)] let accepted=Instant::now();
        let worker = thread::Builder::new()
            .name("lit-mcp-request".into())
            .spawn(move || {
                struct Active<'a>(&'a AtomicUsize);
                impl Drop for Active<'_> {
                    fn drop(&mut self) {
                        self.0.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _active = Active(&inner.active_requests);
                #[cfg(test)] if inner.profile.is_some(){phase_profile::begin();phase_profile::record("http_admit_to_worker",accepted.elapsed());}
                // The listening loop is not a data-release boundary. A
                // queued/running worker may outlive the latest receive-side
                // identity check. Revalidate at dispatch and immediately
                // before response, including OAuth metadata/token responses.
                // The new owner-mode guard is optional; legacy serving adds
                // no new filesystem walk or callback.
                let permitted=||{
                    if inner.stopping.load(Ordering::Acquire){return false;}
                    if verify_owner_binding(&worker_guard).is_err(){
                        inner.stopping.store(true,Ordering::Release);
                        return false;
                    }
                    !inner.stopping.load(Ordering::Acquire)
                };
                let reply=if permitted(){phase!("http_dispatch",dispatch(&inner, &mut request))}
                    else{oauth_error(503,"temporarily_unavailable")};
                let reply = if !permitted() {
                    oauth_error(503, "temporarily_unavailable")
                } else {
                    reply
                };
                if let Err(e) = phase!("http_response_write",request.respond(reply)) {
                    eprintln!("MCP response failed: {e}");
                }
                #[cfg(test)] if let Some(probe)=&inner.profile{probe.lock().unwrap().push(phase_profile::end());}
            });
        if worker.is_err() {
            state.active_requests.fetch_sub(1, Ordering::AcqRel);
        }
    }
    // An independent request worker can discover binding loss before the
    // listener does. The stopping flag is one-way; even if the path changes
    // back, this instance is unavailable and must be explicitly restarted.
    anyhow::ensure!(!state.stopping.load(Ordering::Acquire)||shutdown.load(Ordering::Acquire),
        "native owner serving authority changed");
    Ok(())
}

type Reply = Response<std::io::Cursor<Vec<u8>>>;
fn h(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("server-generated HTTP header")
}
fn reply(status: u16, body: String, content_type: &str) -> Reply {
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(h("Content-Type", content_type))
        .with_header(h("Cache-Control", "no-store"))
        .with_header(h("Pragma", "no-cache"))
        .with_header(h("X-Content-Type-Options", "nosniff"))
        .with_header(h("Referrer-Policy", "no-referrer"))
}
fn js(status: u16, value: Value) -> Reply {
    reply(status, phase!("json_response_serialization",value.to_string()), "application/json")
}
fn oauth_error(status: u16, error: &str) -> Reply {
    js(status, json!({"error":error}))
}
fn no_content(status: u16) -> Reply {
    reply(status, String::new(), "text/plain")
}
fn redirect(location: &str) -> Reply {
    no_content(302).with_header(h("Location", location))
}
fn auth_required(state: &ServerState) -> Reply {
    oauth_error(401, "invalid_token").with_header(h(
        "WWW-Authenticate",
        &format!("Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"{}\"", state.origin, READ_SCOPE),
    ))
}
fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    let mut values = req.headers().iter().filter(|h| h.field.equiv(name));
    let value = values.next()?.value.as_str();
    if values.next().is_some() {
        return None;
    }
    Some(value)
}
fn body(req: &mut Request) -> Result<Vec<u8>> {
    if let Some(length) = header(req, "Content-Length") {
        if length.parse::<u64>()? > MAX_BODY {
            bail!("request too large")
        }
    }
    let mut bytes = Vec::new();
    req.as_reader().take(MAX_BODY + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BODY {
        bail!("request too large")
    }
    Ok(bytes)
}
fn params(iter: impl IntoIterator<Item = (String, String)>) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (k, v) in iter {
        if k.len() > 128 || v.len() > 8192 {
            bail!("parameter too large")
        }
        if map.insert(k, v).is_some() {
            bail!("duplicate parameter")
        }
    }
    Ok(map)
}
fn getp<'a>(m: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    m.get(key).map(String::as_str).unwrap_or("")
}
fn form(req: &mut Request) -> Result<BTreeMap<String, String>> {
    if !header(req, "Content-Type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    {
        bail!("wrong form Content-Type")
    }
    let bytes = body(req)?;
    params(url::form_urlencoded::parse(&bytes).map(|(k, v)| (k.into_owned(), v.into_owned())))
}
fn json_body(req: &mut Request) -> Result<Value> {
    if !header(req, "Content-Type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
    {
        bail!("wrong JSON Content-Type")
    }
    serde_json::from_slice(&body(req)?).context("invalid JSON")
}
fn supported_scopes(s: &ServerState) -> Vec<&'static str> {
    let mut scopes = vec![READ_SCOPE, "offline_access", ATTACHMENT_SCOPE];
    if s.mutator.is_some() {
        scopes.extend_from_slice(mutation::WRITE_SCOPES);
    }
    scopes
}
fn dispatch(s: &Arc<ServerState>, req: &mut Request) -> Reply {
    if s.stopping.load(Ordering::Acquire) {
        return oauth_error(503, "temporarily_unavailable");
    }
    if req.headers().len() > 64 || req.headers().iter().any(|h| h.value.as_str().len() > 16384) {
        return oauth_error(431, "request_header_fields_too_large");
    }
    // Require exact local authority and reject untrusted browser origins (DNS
    // rebinding/CSRF). Never infer auth resource or issuer from client headers.
    let authority = s.origin.strip_prefix("http://").unwrap();
    if header(req, "Host") != Some(authority) {
        return oauth_error(403, "invalid_host");
    }
    let origin_count = req
        .headers()
        .iter()
        .filter(|h| h.field.equiv("Origin"))
        .count();
    if origin_count > 0 && header(req, "Origin") != Some(s.origin.as_str()) {
        return oauth_error(403, "invalid_origin");
    }
    if !req.url().starts_with('/') || req.url().starts_with("//") || req.url().len() > 16000 {
        return oauth_error(400, "invalid_request");
    }
    let Ok(url) = Url::parse(&format!("{}{}", s.origin, req.url())) else {
        return oauth_error(400, "invalid_request");
    };
    if url.origin().ascii_serialization() != s.origin {
        return oauth_error(403, "invalid_request");
    }
    let method = req.method().clone();
    match (method, url.path()) {
        (
            Method::Get,
            "/.well-known/oauth-protected-resource" | "/.well-known/oauth-protected-resource/mcp",
        ) => js(
            200,
            json!({"resource":s.resource,"authorization_servers":[s.origin],"scopes_supported":supported_scopes(s),"bearer_methods_supported":["header"]}),
        ),
        (Method::Get, "/.well-known/oauth-authorization-server") => js(
            200,
            json!({"issuer":s.origin,"authorization_endpoint":format!("{}/oauth/authorize",s.origin),"token_endpoint":format!("{}/oauth/token",s.origin),"registration_endpoint":format!("{}/oauth/register",s.origin),"revocation_endpoint":format!("{}/oauth/revoke",s.origin),"response_types_supported":["code"],"grant_types_supported":["authorization_code","refresh_token"],"authorization_response_iss_parameter_supported":true,"client_id_metadata_document_supported":false,"scopes_supported":supported_scopes(s),"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"],"revocation_endpoint_auth_methods_supported":["none"]}),
        ),
        (Method::Post, "/oauth/register") => match json_body(req) {
            Ok(v) => register(s, v),
            Err(_) => oauth_error(400, "invalid_client_metadata"),
        },
        (Method::Get, "/oauth/authorize") => match params(
            url.query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned())),
        ) {
            Ok(q) => authorize(s, q),
            Err(_) => oauth_error(400, "invalid_request"),
        },
        (Method::Get, "/oauth/pending") => match params(
            url.query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned())),
        ) {
            Ok(q) => pending_status(s, getp(&q, "request_id")),
            Err(_) => oauth_error(400, "invalid_request"),
        },
        (Method::Post, "/oauth/token") => match form(req) {
            Ok(f) => token(s, f),
            Err(_) => oauth_error(400, "invalid_request"),
        },
        (Method::Post, "/oauth/revoke") => match form(req) {
            Ok(f) => revoke(s, f),
            Err(_) => oauth_error(400, "invalid_request"),
        },
        (Method::Post, "/mcp") => {
            let Some(digest)=bearer_digest(req) else {return auth_required(s);};
            let Some(grant) = phase!("authentication",authenticated_digest(s,&digest,true)) else {
                return auth_required(s);
            };
            match phase!("http_body_parse",json_body(req)) {
                Ok(v) => mcp_dispatch(s, req, grant, digest, v),
                Err(_) => js(400, rpc_error(Value::Null, -32700, "Parse error")),
            }
        }
        (Method::Delete, "/mcp") => {
            let Some(grant) = phase!("authentication",authenticated(s, req)) else {
                return auth_required(s);
            };
            let Some(session) = header(req, "Mcp-Session-Id") else {
                return no_content(405).with_header(h("Allow", "POST"));
            };
            let mut a = s.auth.lock().unwrap();
            if a.sessions
                .get(&hash(session))
                .map(|v| v.grant_id == grant.grant_id)
                .unwrap_or(false)
            {
                a.sessions.remove(&hash(session));
                no_content(204)
            } else {
                no_content(404)
            }
        }
        (Method::Get, "/mcp") => {
            if phase!("auth_recheck",authenticated(s, req)).is_none() {
                return auth_required(s);
            }
            no_content(405).with_header(h("Allow", "POST, DELETE"))
        }
        _ => oauth_error(404, "not_found"),
    }
}

#[derive(Deserialize)]
struct ClientRegistration {
    #[serde(default)]
    client_name: String,
    redirect_uris: Vec<String>,
    #[serde(default)]
    grant_types: Vec<String>,
    #[serde(default)]
    response_types: Vec<String>,
    token_endpoint_auth_method: Option<String>,
    application_type: Option<String>,
}
fn register(s: &ServerState, json: Value) -> Reply {
    let Ok(reg) = serde_json::from_value::<ClientRegistration>(json) else {
        return oauth_error(400, "invalid_client_metadata");
    };
    if reg.client_name.len() > 200
        || reg.client_name.chars().any(char::is_control)
        || reg.redirect_uris.is_empty()
        || reg.redirect_uris.len() > 8
        || reg
            .redirect_uris
            .iter()
            .any(|u| u.len() > 2048 || !redirect_valid(u))
        || reg
            .grant_types
            .iter()
            .any(|x| x != "authorization_code" && x != "refresh_token")
        || reg.response_types.iter().any(|x| x != "code")
        || reg.token_endpoint_auth_method.as_deref().unwrap_or("none") != "none"
        || reg.application_type.as_deref().unwrap_or("native") != "native"
    {
        return oauth_error(400, "invalid_client_metadata");
    }
    let mut a = s.auth.lock().unwrap();
    a.prune();
    if !a.verify_library() || s.stopping.load(Ordering::Acquire) {
        return oauth_error(503, "temporarily_unavailable");
    }
    if a.clients.len() >= MAX_CLIENTS {
        return oauth_error(429, "temporarily_unavailable");
    }
    let id = secret();
    let name = if reg.client_name.is_empty() {
        "Unverified local client".to_owned()
    } else {
        reg.client_name
    };
    a.clients.insert(
        id.clone(),
        Client {
            name: name.clone(),
            redirects: reg.redirect_uris.clone(),
            refresh: reg.grant_types.iter().any(|x| x == "refresh_token"),
        },
    );
    if a.save_audit(&id, "register", "ok", "")
        .is_err()
    {
        return oauth_error(503, "temporarily_unavailable");
    }
    let grants = if a.clients[&id].refresh {
        vec!["authorization_code", "refresh_token"]
    } else {
        vec!["authorization_code"]
    };
    js(
        201,
        json!({"client_id":id,"client_name":name,"redirect_uris":reg.redirect_uris,"grant_types":grants,"response_types":["code"],"token_endpoint_auth_method":"none","application_type":"native"}),
    )
}
fn authorize(s: &Arc<ServerState>, fields: BTreeMap<String, String>) -> Reply {
    let client_id = getp(&fields, "client_id");
    let redirect_uri = getp(&fields, "redirect_uri");
    let state = getp(&fields, "state");
    let resource = getp(&fields, "resource");
    let pkce = getp(&fields, "code_challenge");
    let scope = getp(&fields, "scope");
    if getp(&fields, "response_type") != "code"
        || getp(&fields, "code_challenge_method") != "S256"
        || !challenge_valid(pkce)
        || state.is_empty()
        || state.len() > 1024
        || resource != s.resource
    {
        return oauth_error(400, "invalid_request");
    }
    // Validate registry, exact redirect and scope syntax without touching
    // native content; reserve bounded pending + preparation slots before
    // launching any expensive scope discovery. Respond immediately with a
    // generic local waiting redirect, not a membership/count oracle.
    let (c,epoch,cap,request_id,scoped)={
        let mut a=s.auth.lock().unwrap();
        a.prune();
        if !a.verify_library()||s.stopping.load(Ordering::Acquire){return oauth_error(503,"temporarily_unavailable");}
        let Some(c)=a.clients.get(client_id).cloned() else{return oauth_error(400,"invalid_client");};
        if !c.redirects.iter().any(|u|u==redirect_uri){return oauth_error(400,"invalid_redirect_uri");}
        let cap=match parse_capability_spec(scope){
            Ok(c) if c.writes.is_empty()||s.mutator.is_some()=>c,
            _=>return oauth_error(400,"invalid_scope"),
        };
        if cap.offline&&!c.refresh{return oauth_error(400,"invalid_scope");}
        let scoped=!cap.library;
        if a.pending.len()>=MAX_PENDING||s.active_approvals.load(Ordering::Acquire)>=MAX_PENDING
            ||scoped&&s.active_preparations.load(Ordering::Acquire)>=MAX_SCOPE_PREPARATIONS{
            return oauth_error(429,"temporarily_unavailable");
        }
        s.active_approvals.fetch_add(1,Ordering::AcqRel);
        if scoped{s.active_preparations.fetch_add(1,Ordering::AcqRel);}
        let request_id=secret();let epoch=a.consent_epoch;
        a.pending.insert(request_id.clone(),Pending{
            client_id:client_id.to_owned(),redirect_uri:redirect_uri.to_owned(),state:state.to_owned(),
            challenge:pkce.to_owned(),resource:resource.to_owned(),
            expires:Instant::now()+PREPARATION_TTL,decision:Decision::Preparing,progress:None,cap:cap.clone(),
        });
        (c,epoch,cap,request_id,scoped)
    };
    struct ApprovalSlot{state:Arc<ServerState>,preparing:bool}
    impl ApprovalSlot{
        fn prepared(&mut self){
            if self.preparing{self.state.active_preparations.fetch_sub(1,Ordering::AcqRel);self.preparing=false;}
        }
    }
    impl Drop for ApprovalSlot{
        fn drop(&mut self){self.prepared();self.state.active_approvals.fetch_sub(1,Ordering::AcqRel);}
    }
    let mut slot=ApprovalSlot{state:s.clone(),preparing:scoped};
    let inner=Arc::clone(s);let id=request_id.clone();
    let client_id=client_id.to_owned();let redirect_uri=redirect_uri.to_owned();let resource=resource.to_owned();
    let spawn=thread::Builder::new().name("lit-mcp-approval".into()).spawn(move||{
        // Each verified candidate batch observes current pending consent,
        // client registration, epoch, timeout, stop and physical root. No
        // auth lock is held during SQLite or manifest IO.
        let gate=|progress:Option<(usize,usize)>|->Result<()>{
            let mut a=inner.auth.lock().unwrap();a.prune();
            anyhow::ensure!(!inner.stopping.load(Ordering::Acquire)&&a.verify_library()
                &&a.consent_epoch==epoch&&a.clients.contains_key(&client_id),"scope preparation cancelled");
            let p=a.pending.get_mut(&id).context("scope preparation expired or revoked")?;
            anyhow::ensure!(p.decision==Decision::Preparing&&p.client_id==client_id,"scope preparation no longer current");
            if let Some((done,total))=progress{
                anyhow::ensure!(done<=total&&total<=100_000,"scope preparation progress bounds");
                p.progress=Some((done,total));
            }
            Ok(())
        };
        let prepared=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<_>{
            gate(None)?;
            #[cfg(test)] if let Some(hook)=&inner.preparation_hook{hook();}
            gate(None)?;
            prepare_capability(&inner.root,cap,|done,total|gate(Some((done,total))))
        })).unwrap_or_else(|_|Err(anyhow::anyhow!("scope preparation failed")));
        let (cap,details)=match prepared{
            Ok(v)=>v,
            Err(_)=>{
                let mut a=inner.auth.lock().unwrap();a.prune();
                if inner.stopping.load(Ordering::Acquire)||!a.verify_library()||a.consent_epoch!=epoch{return;}
                let scope=a.pending.get(&id).filter(|p|p.decision==Decision::Preparing&&p.client_id==client_id).map(|p|p.cap.scope());
                if let Some(scope)=scope{
                    let _=a.audit(&client_id,"scope_prepare","unavailable",&scope);
                    if let Some(p)=a.pending.get_mut(&id){p.decision=Decision::Unavailable;p.progress=None;}
                }
                return;
            }
        };
        // Recheck actual root and exact native collection definitions before
        // publishing the prepared snapshot to the native approval surface.
        if gate(None).is_err(){return;}
        if !cap.library&&collection_scope_details(&inner.root,&cap.collections)!=details{
            let mut a=inner.auth.lock().unwrap();a.prune();
            if inner.stopping.load(Ordering::Acquire)||!a.verify_library()||a.consent_epoch!=epoch{return;}
            if a.pending.get(&id).is_some_and(|p|p.decision==Decision::Preparing&&p.client_id==client_id){
                let _=a.audit(&client_id,"scope_prepare","unavailable",&cap.scope());
                if let Some(p)=a.pending.get_mut(&id){p.decision=Decision::Unavailable;p.progress=None;}
            }
            return;
        }
        let approval_request=ApprovalRequest{
            request_id:id.clone(),client_id:client_id.clone(),client_name:c.name,
            redirect_uri,scope:cap.scope(),resource,library_root:inner.root.clone(),
            expires_in:PENDING_TTL.as_secs(),collections:cap.collections.clone(),collection_details:details,
            refresh_allowed:cap.offline,grant_expires_in:if cap.offline{REFRESH_TTL}else{TOKEN_TTL.as_secs()},
            approved_items:cap.approved_ids.len(),write_scopes:cap.writes.iter().cloned().collect(),attachment_read_allowed:cap.attachment_read,
        };
        {
            let mut a=inner.auth.lock().unwrap();a.prune();
            if inner.stopping.load(Ordering::Acquire)||!a.verify_library()||a.consent_epoch!=epoch||!a.clients.contains_key(&client_id){return;}
            let Some(p)=a.pending.get_mut(&id)else{return;};
            if p.decision!=Decision::Preparing||p.client_id!=client_id{return;}
            p.cap=cap;p.decision=Decision::Waiting;p.progress=None;p.expires=Instant::now()+PENDING_TTL;
        }
        // Human confirmation does not occupy an expensive preparation slot.
        slot.prepared();
        let approved=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||(inner.approval)(approval_request))).unwrap_or(false);
        let mut a=inner.auth.lock().unwrap();a.prune();
        if inner.stopping.load(Ordering::Acquire)||!a.verify_library()||a.consent_epoch!=epoch||!a.clients.contains_key(&client_id){return;}
        let audit=a.pending.get(&id).filter(|p|p.decision==Decision::Waiting&&p.client_id==client_id).map(|p|p.cap.scope());
        if let Some(scope)=audit{
            let approved=a.audit(&client_id,"native_consent",if approved{"allow"}else{"deny"},&scope).is_ok()&&approved;
            if let Some(p)=a.pending.get_mut(&id){p.decision=if approved{Decision::Approved}else{Decision::Denied};}
        }
    });
    if spawn.is_err(){
        if let Ok(mut a)=s.auth.lock(){a.pending.remove(&request_id);}
        return oauth_error(503,"temporarily_unavailable");
    }
    redirect(&format!(
        "{}/oauth/pending?request_id={request_id}",
        s.origin
    ))
}
fn pending_status(s: &ServerState, id: &str) -> Reply {
    let mut a = s.auth.lock().unwrap();
    a.prune();
    if !a.verify_library() || s.stopping.load(Ordering::Acquire) {
        return oauth_error(503, "temporarily_unavailable");
    }
    let Some(p) = a.pending.get(id) else {
        return oauth_error(400, "expired_or_invalid_request");
    };
    if matches!(p.decision,Decision::Preparing|Decision::Waiting) {
        // id is an internally generated base64url token, not HTML from client.
        if !id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || x == b'_' || x == b'-')
        {
            return oauth_error(400, "invalid_request");
        }
        let body=format!("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta http-equiv=\"refresh\" content=\"2;url=/oauth/pending?request_id={id}\"><title>Waiting for Lit approval</title></head><body><h1>Waiting for approval in the application</h1><p>Lit is preparing or awaiting native review of this request. This page cannot grant access.</p></body></html>");
        return reply(200, body, "text/html; charset=utf-8").with_header(h(
            "Content-Security-Policy",
            "default-src 'none'; frame-ancestors 'none'; form-action 'none'; base-uri 'none'",
        ));
    }
    let p = a.pending.remove(id).unwrap();
    let mut callback = Url::parse(&p.redirect_uri).expect("registered redirect");
    if p.decision != Decision::Approved || a.codes.len() >= MAX_CODES {
        callback
            .query_pairs_mut()
            .append_pair(
                "error",
                if p.decision == Decision::Denied {
                    "access_denied"
                } else {
                    "temporarily_unavailable"
                },
            )
            .append_pair("state", &p.state);
    } else {
        let code = secret();
        a.codes.insert(
            hash(&code),
            CodeGrant {
                cap: p.cap,
                client_id: p.client_id,
                redirect_uri: p.redirect_uri,
                challenge: p.challenge,
                resource: p.resource,
                expires: Instant::now() + CODE_TTL,
            },
        );
        callback
            .query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &p.state);
    }
    callback.query_pairs_mut().append_pair("iss", &s.origin);
    redirect(callback.as_str())
}
fn issue_access(
    a: &mut AuthState,
    client: String,
    resource: String,
    cap: Capability,
    family: Option<String>,
    refresh: Option<String>,
) -> Reply {
    let access = secret();
    let scope = cap.scope();
    let ttl = family
        .as_ref()
        .and_then(|id| a.families.get(id))
        .map(|f| f.expires.saturating_sub(now()).min(TOKEN_TTL.as_secs()))
        .unwrap_or(TOKEN_TTL.as_secs());
    a.tokens.insert(
        hash(&access),
        AccessGrant {
            grant_id: family.clone().unwrap_or_else(secret),
            cap:Arc::new(cap),
            family,
            client_id: client,
            resource,
            expires: Instant::now() + Duration::from_secs(ttl),
        },
    );
    let mut result =
        json!({"access_token":access,"token_type":"Bearer","expires_in":ttl,"scope":scope});
    if let Some(refresh) = refresh {
        result["refresh_token"] = json!(refresh);
    }
    js(200, result)
}
fn token(s: &ServerState, f: BTreeMap<String, String>) -> Reply {
    match getp(&f, "grant_type") {
        "refresh_token" => return refresh_token(s, f),
        "authorization_code" => {}
        _ => return oauth_error(400, "unsupported_grant_type"),
    }
    let verifier = getp(&f, "code_verifier");
    if !verifier_valid(verifier) {
        return oauth_error(400, "invalid_grant");
    }
    let mut a = s.auth.lock().unwrap();
    a.prune();
    if !a.verify_library() || s.stopping.load(Ordering::Acquire) || a.tokens.len() >= MAX_TOKENS {
        return oauth_error(503, "temporarily_unavailable");
    }
    let Some(grant) = a.codes.remove(&hash(getp(&f, "code"))) else {
        return oauth_error(400, "invalid_grant");
    };
    let valid = a.clients.contains_key(&grant.client_id)
        && grant.client_id == getp(&f, "client_id")
        && grant.redirect_uri == getp(&f, "redirect_uri")
        && grant.resource == getp(&f, "resource")
        && grant.resource == s.resource
        && bool::from(
            grant
                .challenge
                .as_bytes()
                .ct_eq(challenge(verifier).as_bytes()),
        );
    if !valid {
        return oauth_error(400, "invalid_grant");
    }
    let mut family = None;
    let mut refresh = None;
    if grant.cap.offline {
        if a.families.len() >= MAX_FAMILIES || a.refresh.len() >= MAX_REFRESH_HISTORY {
            return oauth_error(429, "temporarily_unavailable");
        }
        let family_id = secret();
        let token = secret();
        a.families.insert(
            family_id.clone(),
            Family {
                client_id: grant.client_id.clone(),
                resource: grant.resource.clone(),
                cap: grant.cap.clone(),
                expires: now() + REFRESH_TTL,
                revoked: false,
                rotations: 0,
            },
        );
        a.refresh.insert(
            hex(&hash(&token)),
            RefreshEntry {
                family: family_id.clone(),
                used: false,
            },
        );
        family = Some(family_id);
        refresh = Some(token);
    }
    let committed = if family.is_some() {
        a.save_audit(&grant.client_id, "token", "issued", &grant.cap.scope())
    } else {
        a.audit(&grant.client_id, "token", "issued", &grant.cap.scope())
    };
    if committed.is_err() {
        return oauth_error(503, "temporarily_unavailable");
    }
    issue_access(
        &mut a,
        grant.client_id,
        grant.resource,
        grant.cap,
        family,
        refresh,
    )
}
fn refresh_token(s: &ServerState, f: BTreeMap<String, String>) -> Reply {
    let mut a = s.auth.lock().unwrap();
    a.prune();
    if !a.verify_library() || s.stopping.load(Ordering::Acquire) {
        return oauth_error(503, "temporarily_unavailable");
    }
    let key = hex(&hash(getp(&f, "refresh_token")));
    let Some(r) = a.refresh.get(&key).cloned() else {
        return oauth_error(400, "invalid_grant");
    };
    let Some(family) = a.families.get(&r.family).cloned() else {
        return oauth_error(400, "invalid_grant");
    };
    if !a.clients.contains_key(&family.client_id)
        || family.revoked
        || (!family.cap.writes.is_empty() && s.mutator.is_none())
        || family.client_id != getp(&f, "client_id")
        || family.resource != s.resource
        || family.resource != getp(&f, "resource")
    {
        return oauth_error(400, "invalid_grant");
    }
    if r.used {
        a.revoke_family(&r.family);
        if a.save_audit(&family.client_id,"refresh_replay","family_revoked",&family.cap.scope()).is_err()
        {
            return oauth_error(503, "temporarily_unavailable");
        }
        return oauth_error(400, "invalid_grant");
    }
    let requested = getp(&f, "scope");
    if !requested.is_empty() && requested != family.cap.scope() {
        return oauth_error(400, "invalid_scope");
    }
    if family.rotations >= 255
        || a.refresh.len() >= MAX_REFRESH_HISTORY
        || a.tokens.len() >= MAX_TOKENS
    {
        return oauth_error(429, "temporarily_unavailable");
    }
    let new_refresh = secret();
    a.refresh.get_mut(&key).unwrap().used = true;
    a.families.get_mut(&r.family).unwrap().rotations += 1;
    a.refresh.insert(
        hex(&hash(&new_refresh)),
        RefreshEntry {
            family: r.family.clone(),
            used: false,
        },
    );
    if a.save_audit(&family.client_id, "refresh", "rotated", &family.cap.scope())
        .is_err()
    {
        return oauth_error(503, "temporarily_unavailable");
    }
    issue_access(
        &mut a,
        family.client_id,
        family.resource,
        family.cap,
        Some(r.family),
        Some(new_refresh),
    )
}
fn revoke(s: &ServerState, f: BTreeMap<String, String>) -> Reply {
    let mut a = s.auth.lock().unwrap();
    a.prune();
    if a.is_faulted() || s.stopping.load(Ordering::Acquire) {
        return oauth_error(503, "temporarily_unavailable");
    }
    let client = getp(&f, "client_id");
    let key = hash(getp(&f, "token"));
    let access = a
        .tokens
        .get(&key)
        .filter(|t| t.client_id == client)
        .cloned();
    let refresh = a.refresh.get(&hex(&key)).and_then(|r| {
        a.families
            .get(&r.family)
            .filter(|f| f.client_id == client)
            .map(|_| r.family.clone())
    });
    let family = access.as_ref().and_then(|t| t.family.clone()).or(refresh);
    if let Some(id) = &family {
        a.revoke_family(id);
    }
    if let Some(access) = access {
        a.tokens.remove(&key);
        if access.family.is_none() {
            a.sessions.retain(|_, s| s.grant_id != access.grant_id);
        }
    }
    let committed=if family.is_some(){a.save_audit(client,"revoke","ok","")}else{a.audit(client,"revoke","ok","")};
    if committed.is_err(){return oauth_error(503,"temporarily_unavailable");}
    no_content(200)
}
/// Retain only the validated digest for this request, never a decision that
/// would outlive a concurrent revocation. Raw bearer bytes aren't retained.
fn bearer_digest(req:&Request)->Option<[u8;32]>{
    let auth=header(req,"Authorization")?;
    let (scheme,bearer)=auth.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Bearer")||bearer.len()!=43||
       !bearer.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){
        return None;
    }
    Some(phase!("auth_digest",hash(bearer)))
}
fn live_grant<'a>(s:&ServerState,a:&'a AuthState,digest:&[u8;32])->Option<&'a AccessGrant>{
    if a.is_faulted() || s.stopping.load(Ordering::Acquire){return None;}
    let t=a.tokens.get(digest)?;
    if t.resource!=s.resource||t.expires<=Instant::now(){return None;}
    if let Some(id)=&t.family{
        let f=a.families.get(id)?;
        if f.revoked||f.expires<=auth_store::now(){return None;}
    }
    Some(t)
}
fn authenticated_digest(s:&ServerState,digest:&[u8;32],prune:bool)->Option<AccessGrant>{
    let mut a=phase!("auth_mutex_wait",s.auth.lock().unwrap());
    // Initial admission retains comprehensive cleanup and caps. The later
    // checkpoints only need the exact live credential/family checks, not a
    // repeated global sweep of unrelated authorization state.
    if prune{
        phase!("auth_prune",a.prune());
        if !phase!("library_identity_admission",a.verify_library()){return None;}
    }
    phase!("auth_lookup",live_grant(s,&a,digest).cloned())
}
fn authenticated(s:&ServerState,req:&Request)->Option<AccessGrant>{
    authenticated_digest(s,&bearer_digest(req)?,true)
}
fn grant_matches(s:&ServerState,a:&AuthState,digest:&[u8;32],expected:&AccessGrant)->bool{
    live_grant(s,a,digest).is_some_and(|current|current.grant_id==expected.grant_id&&
        current.client_id==expected.client_id&&Arc::ptr_eq(&current.cap,&expected.cap))
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn rpc_result(id: Value, value: Value) -> Reply {
    js(200, json!({"jsonrpc":"2.0","id":id,"result":value}))
}
fn rpc_result_modern(id: Value, mut value: Value, modern: bool) -> Reply {
    if modern {
        value["resultType"] = json!("complete");
        value["_meta"] = json!({"io.modelcontextprotocol/serverInfo":{"name":"Lit Research Workbench","version":env!("CARGO_PKG_VERSION")}});
    }
    rpc_result(id, value)
}
fn read_audit_record(s:&ServerState,client:&str,event:&str,outcome:&str,scope:&str)->Result<()>{
    let concurrent=s.active_read_tools.load(Ordering::Acquire)>1;
    #[cfg(test)] let concurrent=concurrent||s.force_read_group;
    if let Some(group)=s.read_audit.get(){
        if group.is_faulted(){bail!("read audit writer unavailable");}
        if concurrent{
            // No authorization mutex held across independent FULL receipt.
            return group.append(client,event,outcome,scope);
        }
    }
    // With one logical read there is no batch to share. Preserve the exact
    // serial PRIMARY FULL path and its latency, but never bypass a faulted
    // writer even if current concurrency has fallen back to one.
    let mut a=phase!("audit_mutex_wait",s.auth.lock().unwrap());
    if a.is_faulted(){bail!("authorization audit unavailable");}
    a.audit(client,event,outcome,scope)
}
fn mcp_dispatch(s: &Arc<ServerState>, req: &Request, grant: AccessGrant, digest:[u8;32], v: Value) -> Reply {
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    #[cfg(test)] if let Some(n)=id.as_u64(){phase_profile::set_id(n);}
    let header_version = header(req, "MCP-Protocol-Version");
    let body_version = v
        .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str);
    let modern =
        body_version.is_some() || header_version.map(|v| v >= MODERN_VERSION).unwrap_or(false);
    if modern {
        let accept = header(req, "Accept").unwrap_or("");
        if !accept.contains("application/json") || !accept.contains("text/event-stream") {
            return js(
                400,
                rpc_error(id, -32020, "Missing Streamable HTTP Accept types"),
            );
        }
        if let Some(version) = body_version.or(header_version) {
            if !VERSIONS.contains(&version) {
                return js(
                    400,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32022,"message":"Unsupported protocol version","data":{"supported":VERSIONS,"requested":version}}}),
                );
            }
        }
        let method = v.get("method").and_then(Value::as_str);
        let name = if method == Some("tools/call") {
            v.pointer("/params/name").and_then(Value::as_str)
        } else if method == Some("resources/read") {
            v.pointer("/params/uri").and_then(Value::as_str)
        } else if method == Some("prompts/get") {
            v.pointer("/params/name").and_then(Value::as_str)
        } else {
            None
        };
        let decoded_name = header(req, "Mcp-Name").and_then(|n| {
            if let Some(encoded) = n
                .strip_prefix("=?base64?")
                .and_then(|n| n.strip_suffix("?="))
            {
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .ok()
                    .and_then(|b| String::from_utf8(b).ok())
            } else {
                Some(n.to_owned())
            }
        });
        if body_version != Some(MODERN_VERSION)
            || header_version != body_version
            || method.is_none()
            || header(req, "Mcp-Method") != method
            || (name.is_some() && decoded_name.as_deref() != name)
            || v.pointer("/params/_meta/io.modelcontextprotocol~1clientCapabilities")
                .and_then(Value::as_object)
                .is_none()
        {
            return js(
                400,
                rpc_error(id, -32020, "HeaderMismatch or missing request metadata"),
            );
        }
    } else if let Some(version) = header_version {
        if !VERSIONS.contains(&version) {
            return js(
                400,
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32022,"message":"Unsupported protocol version","data":{"supported":VERSIONS,"requested":version}}}),
            );
        }
    }
    if modern && header(req, "Mcp-Session-Id").is_some() {
        return js(
            400,
            rpc_error(id, -32020, "Modern MCP has no transport session"),
        );
    }
    let initializing = !modern && v.get("method").and_then(Value::as_str) == Some("initialize");
    if !modern && !initializing {
        let a = s.auth.lock().unwrap();
        let session = header(req, "Mcp-Session-Id");
        if let Some(session) = session {
            let valid = a
                .sessions
                .get(&hash(session))
                .map(|session| {
                    session.grant_id == grant.grant_id
                        && session.expires>Instant::now()
                        && header_version.map(|v| v == session.version).unwrap_or(true)
                })
                .unwrap_or(false);
            if !valid {
                return no_content(404);
            }
        } else if a
            .sessions
            .values()
            .any(|session| session.grant_id == grant.grant_id)
        {
            return js(
                400,
                rpc_error(
                    id,
                    -32600,
                    "Mcp-Session-Id required after legacy initialize",
                ),
            );
        }
    }
    let method = v.get("method").and_then(Value::as_str).unwrap_or("invalid");
    let event = if method == "tools/call" {
        v.pointer("/params/name")
            .and_then(Value::as_str)
            .filter(|n| {
                matches!(
                    *n,
                    "search_library"
                        | "get_item" | "get_items" | "get_item_details" | "get_item_text"
                        | "list_collections"
                        | "get_verified_excerpt" | "verify_evidence_note"
                        | "add_note" | "add_evidence_note"
                        | "update_tags"
                        | "update_item"
                        | "add_item"
                        | "trash_item"
                        | "add_attachment"
                        | "attachment_stage_begin" | "attachment_stage_chunk" | "attachment_stage_status" | "attachment_stage_commit" | "attachment_stage_abort"
                        | "metadata_batch_apply" | "metadata_batch_status" | "metadata_batch_resume" | "metadata_batch_abort"
                )
            })
            .unwrap_or("unknown_tool")
    } else if matches!(
        method,
        "ping" | "initialize" | "server/discover" | "tools/list" | "prompts/list" | "prompts/get" | "resources/list" | "resources/templates/list" | "resources/read"
    ) {
        method
    } else {
        "unknown_method"
    };
    let event=event.to_owned();
    // Only these typed read tools are eligible for grouped read audit.
    // All other requests retain the existing serial security/state path.
    let grouped_read=matches!(event.as_str(),"search_library"|"get_item"|"get_items"|"get_item_details"|item_text::TOOL|"list_collections"|evidence_excerpt::TOOL|evidence_note_read::TOOL);
    struct ActiveRead<'a>(&'a AtomicUsize);
    impl Drop for ActiveRead<'_>{fn drop(&mut self){self.0.fetch_sub(1,Ordering::AcqRel);}}
    let _read=if grouped_read{
        s.active_read_tools.fetch_add(1,Ordering::AcqRel);
        Some(ActiveRead(&s.active_read_tools))
    }else{None};

    // Log only fixed action identifiers and granted scope, not prompts or raw tokens.
    if phase!("audit_before",if grouped_read{
        read_audit_record(s,&grant.client_id,&event,"request",&grant.cap.scope())
    }else{phase!("audit_mutex_wait",s.auth.lock().unwrap()).audit(&grant.client_id,&event,"request",&grant.cap.scope())}).is_err()
    {
        return oauth_error(503, "temporarily_unavailable");
    }
    // Token may have been revoked during another concurrent request. The
    // test-only comparator redoes digest and global cleanup as in Wave 7,
    // retaining the same final release check and all audit/security semantics.
    #[cfg(test)] let recomputed=if s.profile_baseline.load(Ordering::Relaxed){bearer_digest(req)}else{None};
    let still_authorized=phase!("auth_recheck",{
        #[allow(unused_mut)] let mut a=phase!("auth_mutex_wait",s.auth.lock().unwrap());
        #[cfg(test)] if let Some(recomputed)=recomputed{
            assert_eq!(recomputed,digest);
            phase!("auth_prune",a.prune());
        }
        phase!("library_identity_pre_read",a.verify_library())&&grant_matches(s,&a,&digest,&grant)
    });
    if !still_authorized {return auth_required(s);}
    // Exact attachment excerpts hash the entire original once at capture
    // and once at the release gate. Share the existing two-read resource
    // budget across both stages, preventing a flood of expensive hashes.
    let _excerpt_attachment=if grant.cap.attachment_read
        &&v.pointer("/params/arguments").is_some_and(|args|(event==evidence_excerpt::TOOL&&evidence_excerpt::attachment_request(args))||(event==evidence_note_read::TOOL&&evidence_note_read::attachment_request(args))){
        let count=s.active_attachment_reads.fetch_add(1,Ordering::AcqRel);
        if count>=2{
            s.active_attachment_reads.fetch_sub(1,Ordering::AcqRel);
            if read_audit_record(s,&grant.client_id,&event,"rate_limited",&grant.cap.scope()).is_err(){return oauth_error(503,"temporarily_unavailable");}
            return oauth_error(429,"temporarily_unavailable");
        }
        Some(ActiveRead(&s.active_attachment_reads))
    }else{None};
    if method == "tools/call" {
        if let Some(tool) = v.pointer("/params/name").and_then(Value::as_str) {
            if let Some(scope) = mutation::tool_scope(tool) {
                if !grant.cap.writes.contains(scope) || s.mutator.is_none() {
                    return oauth_error(403, "insufficient_scope").with_header(h(
                        "WWW-Authenticate",
                        &format!(
                            "Bearer error=\"insufficient_scope\", scope=\"{} {}\"",
                            READ_SCOPE, scope
                        ),
                    ));
                }
                if v.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
                    || v.get("id").is_none()
                    || !(id.is_string() || id.is_number())
                {
                    return js(
                        400,
                        rpc_error(id, -32600, "Mutation requires a valid RPC request ID"),
                    );
                }
                let arguments = v
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or(Value::Null);
                return match mutation::authorize_and_apply(s, &grant, digest, tool, &arguments) {
                    Ok(result) => rpc_result_modern(
                        id,
                        json!({"content":[{"type":"text","text":result.to_string()}],"isError":false}),
                        modern,
                    ),
                    Err(_) => rpc_result_modern(
                        id,
                        json!({"content":[{"type":"text","text":"Mutation denied, unavailable, expired, stale, or outcome uncertain. Inspect current state before retrying; no new authorization inferred."}],"isError":true}),
                        modern,
                    ),
                };
            }
        }
    }
    let requested = v
        .pointer("/params/protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(MCP_VERSION);
    let version = if matches!(requested, "2025-03-26" | "2025-06-18" | MCP_VERSION) {
        requested.to_owned()
    } else {
        MCP_VERSION.into()
    };
    let mut scope_release=ScopeRelease::default();
    let response = rpc_authorized(s, &grant.cap, v, modern, Some(&grant.client_id),Some(&grant.grant_id),&mut scope_release);
    // Data has not been written to the socket. Revalidate once more after the
    // durable outcome and serialization; the successful check is the release
    // linearization point (already released socket bytes cannot be recalled).
    #[cfg(test)] if let Some(hook)=&s.release_hook{hook();}
    // Native metadata/organization writes can occur independently of OAuth.
    // Validate the exact bounded scoped projection again after the durable
    // outcome, then check the credential as the final authorization gate.
    let scope_current=if scope_release.has_witness(){
        // Do not even reload witness manifests from a replacement root.
        // The final gate repeats identity validation after the scoped reload.
        {
            let mut a=phase!("auth_mutex_wait",s.auth.lock().unwrap());
            if a.is_faulted(){return oauth_error(503,"temporarily_unavailable");}
            if !phase!("library_identity_before_scope_release",a.verify_library()){return auth_required(s);}
        }
        phase!("scope_release_validation",scope_release.current(s,&grant.cap))
    }else{true};
    let mut a=phase!("auth_mutex_wait",s.auth.lock().unwrap());
    if a.is_faulted(){return oauth_error(503,"temporarily_unavailable");}
    if !phase!("library_identity_release",a.verify_library()){return auth_required(s);}
    if !phase!("auth_release_check",grant_matches(s,&a,&digest,&grant)){
        if a.audit(&grant.client_id,&event,"release_denied",&grant.cap.scope()).is_err(){
            return oauth_error(503,"temporarily_unavailable");
        }
        return auth_required(s);
    }
    if !scope_current{
        if a.audit(&grant.client_id,&event,"release_scope_denied",&grant.cap.scope()).is_err(){return oauth_error(503,"temporarily_unavailable");}
        return oauth_error(403,"insufficient_scope");
    }
    if initializing && response.status_code().0 == 200 {
        a.prune();
        if a.sessions.len() >= 128 {
            return oauth_error(429, "temporarily_unavailable");
        }
        let session = secret();
        a.sessions.insert(
            hash(&session),
            LegacySession {
                grant_id: grant.grant_id,
                version,
                expires: grant.expires,
            },
        );
        return response.with_header(h("Mcp-Session-Id", &session));
    }
    response
}
#[cfg(test)]
fn rpc(s: &ServerState, v: Value) -> Reply {
    rpc_authorized(s, &Capability::library(), v, false, None,None,&mut ScopeRelease::default())
}
fn rpc_authorized(
    s: &ServerState,
    cap: &Capability,
    v: Value,
    modern: bool,
    audit_client: Option<&str>,
    grant_id: Option<&str>,
    scope_release:&mut ScopeRelease,
) -> Reply {
    let id = v.get("id").cloned().unwrap_or(Value::Null);
    if !v.is_object()
        || v.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || !(id.is_null() || id.is_string() || id.is_number())
    {
        return js(400, rpc_error(id, -32600, "Invalid Request"));
    }
    let Some(method) = v.get("method").and_then(Value::as_str) else {
        return js(400, rpc_error(id, -32600, "Invalid Request"));
    };
    if v.get("id").is_none() {
        return no_content(202);
    }
    match method {
        "server/discover" if modern => rpc_result_modern(
            id,
            json!({"supportedVersions":VERSIONS,"capabilities":{"tools":{},"prompts":{"listChanged":false},"resources":{"subscribe":false,"listChanged":false}},"instructions":"Local literature access and research prompts within the explicitly authorized scope.","ttlMs":0,"cacheScope":"private"}),
            true,
        ),
        "initialize" if !modern => {
            let requested = v
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_VERSION);
            let version = if matches!(requested, "2025-03-26" | "2025-06-18" | MCP_VERSION) {
                requested
            } else {
                MCP_VERSION
            };
            rpc_result(
                id,
                json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false},"prompts":{"listChanged":false},"resources":{"subscribe":false,"listChanged":false}},"serverInfo":{"name":"Lit Research Workbench","version":env!("CARGO_PKG_VERSION")}}),
            )
        }
        "ping" => rpc_result_modern(id, json!({}), modern),
        "resources/list" | "resources/templates/list" | "resources/read" => {
            let mut witness=ScopeRelease::default();
            let result:Result<Value>=(||{
                let empty=serde_json::Map::new();
                let p=match v.get("params"){None=>&empty,Some(Value::Object(p))=>p,_=>bail!("invalid params")};
                let mut data=match method {
                    "resources/list"|"resources/templates/list"=>{
                        anyhow::ensure!(p.keys().all(|k|k=="_meta"),"invalid resource cursor or params");
                        // Dynamic individual item resources are discoverable via
                        // templates; do not enumerate the user's library in a list.
                        if method=="resources/list"{json!({"resources":[]})}else{resources::templates(cap)}
                    }
                    _=>{
                        anyhow::ensure!(p.keys().all(|k|matches!(k.as_str(),"_meta"|"uri")),"invalid params");
                        let uri=p.get("uri").and_then(Value::as_str).context("missing resource URI")?;
                        resources::read(s,cap,uri,&mut witness)?
                    }
                };
                if modern{data["ttlMs"]=json!(0);data["cacheScope"]=json!("private");}
                Ok(data)
            })();
            if let Some(client)=audit_client{
                if phase!("audit_outcome",s.auth.lock().unwrap().audit(client,method,if result.is_ok(){"success"}else{"denied_or_error"},&cap.scope())).is_err(){
                    return oauth_error(503,"temporarily_unavailable");
                }
            }
            match result{
                Ok(data)=>{*scope_release=witness;rpc_result_modern(id,data,modern)}
                Err(_) if method=="resources/read"&&!cap.attachment_read=>oauth_error(403,"insufficient_scope").with_header(h("WWW-Authenticate",&format!("Bearer error=\"insufficient_scope\", scope=\"{} {}\"",cap.scope(),ATTACHMENT_SCOPE))),
                Err(_)=>js(if modern{400}else{200},rpc_error(id,if method=="resources/read"&&!modern{-32002}else{-32602},"Resource unavailable or invalid arguments")),
            }
        }
        "prompts/list" | "prompts/get" => {
            let result: Result<Value> = (|| {
                let empty = serde_json::Map::new();
                let p = match v.get("params") {
                    None => &empty,
                    Some(Value::Object(p)) => p,
                    _ => bail!("invalid params"),
                };
                if method == "prompts/list" {
                    anyhow::ensure!(p.keys().all(|k| k == "_meta"), "invalid prompt cursor or params");
                    let mut data = research_prompts::list();
                    if modern {
                        data["ttlMs"] = json!(0);
                        data["cacheScope"] = json!("private");
                    }
                    return Ok(data);
                }
                anyhow::ensure!(p.keys().all(|k| matches!(k.as_str(), "_meta" | "name" | "arguments")), "invalid params");
                let name = p.get("name").and_then(Value::as_str)
                    .filter(|n| !n.is_empty() && n.len() <= 128 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
                    .context("invalid prompt name")?;
                let args = match p.get("arguments") {
                    None => &empty,
                    Some(Value::Object(a)) => a,
                    _ => bail!("invalid prompt arguments"),
                };
                anyhow::ensure!(args.len() <= 16
                    && args.iter().all(|(k, v)| !k.is_empty() && k.len() <= 128 && v.as_str().is_some_and(|s| s.len() <= 16384))
                    && args.iter().map(|(k, v)| k.len() + v.as_str().unwrap_or("").len()).sum::<usize>() <= 32768,
                    "invalid prompt arguments");
                research_prompts::get(name, args)
            })();
            // Static prompts do not read the library or expand permission; log
            // the fixed method and durable outcome, never the prompt's values.
            if let Some(client) = audit_client {
                if phase!("audit_outcome", s.auth.lock().unwrap().audit(client, method,
                    if result.is_ok() {"success"} else {"denied_or_error"}, &cap.scope())).is_err() {
                    return oauth_error(503, "temporarily_unavailable");
                }
            }
            match result {
                Ok(data) => rpc_result_modern(id, data, modern),
                Err(_) => js(if modern {400} else {200}, rpc_error(id, -32602, "Invalid prompt name or arguments")),
            }
        }
        "tools/list" => {
            let mut tools = vec![
                json!({"name":"search_library","description":"Read-only search in visible bibliographic fields and indexed authorized note, annotation and attachment sources; opaque/credential metadata excluded. At most 100 results." ,"inputSchema":{"type":"object","properties":{"query":{"type":"string","maxLength":1024}},"required":["query"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                json!({"name":"list_collections","description":"List authorized collections only.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
                json!({"name":"get_item","description":"Read a scoped literature item's metadata, notes, annotations and available attachment index coverage summary by stable ID; no file paths or raw attachments. Expected extractable source coverage is not a claim of complete media transcription.","inputSchema":{"type":"object","properties":{"id":{"type":"string","maxLength":128}},"required":["id"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}),
            ];
            tools.push(json!({"name":"get_items","description":"Read 1–16 exact scoped items by stable ID and expected current revision, in request order. All-or-nothing; no paths or raw attachments, no partial result on missing/stale/denied items.","inputSchema":{"type":"object","properties":{"items":{"type":"array","minItems":1,"maxItems":16,"items":{"type":"object","properties":{"id":{"type":"string","maxLength":128},"revision":{"type":"integer","minimum":1}},"required":["id","revision"],"additionalProperties":false}}},"required":["items"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
            tools.push(json!({"name":"get_item_details","description":"Page through notes, annotations or attachment descriptors of an exact current item revision, in native order. Cursor is opaque, revision- and scope-bound; restart without a cursor after changes. No raw attachment bytes or private paths.","inputSchema":{"type":"object","properties":{"id":{"type":"string","maxLength":128},"revision":{"type":"integer","minimum":1},"kind":{"type":"string","enum":["notes","annotations","attachments"]},"limit":{"type":"integer","minimum":1,"maximum":32,"default":16},"cursor":{"type":"string","maxLength":54}},"required":["id","revision","kind"],"additionalProperties":false},"annotations":{"readOnlyHint":true}}));
            tools.push(item_text::definition());
            tools.push(evidence_excerpt::definition());
            tools.push(evidence_note_read::definition());
            tools.extend(mutation::tool_definitions(cap));
            // Modern complete tool catalogs are CacheableResult and MUST
            // include both hints. Catalog varies with the presented grant:
            // immediately stale, never share across authorization contexts.
            let mut data=json!({"tools":tools});
            if modern{data["ttlMs"]=json!(0);data["cacheScope"]=json!("private");}
            rpc_result_modern(id,data,modern)
        }
        "tools/call" => {
            let name = v
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let arg = v.pointer("/params/arguments").unwrap_or(&Value::Null);
            let mut witness=ScopeRelease::default();
            let result = match name {
                "search_library" => match arg.get("query").and_then(Value::as_str) {
                    Some(q) if q.len() <= 1024 => search_with_witness(s, cap, q,&mut witness),
                    _ => Err(anyhow::anyhow!("invalid query")),
                },
                "get_item" => match arg.get("id").and_then(Value::as_str) {
                    Some(id) if valid_item_id(id) => item_with_witness(s, cap, id,&mut witness),
                    _ => Err(anyhow::anyhow!("invalid item id")),
                },
                "get_items" => items_with_witness(s,cap,arg,&mut witness),
                "get_item_details" => item_details_with_witness(s,cap,grant_id,arg,&mut witness),
                item_text::TOOL=>item_text::read(s,cap,grant_id,arg,&mut witness),
                "list_collections" => list_collections_with_witness(s, cap,&mut witness),
                evidence_excerpt::TOOL=>evidence_excerpt::capture(s,cap,arg,&mut witness),
                evidence_note_read::TOOL=>evidence_note_read::verify(s,cap,arg,&mut witness),
                _ => return js(200, rpc_error(id, -32602, "Unknown tool")),
            };
            if let Some(client) = audit_client {
                if phase!("audit_outcome",read_audit_record(s,client,name,if result.is_ok(){"success"}else{"denied_or_error"},&cap.scope())).is_err()
                {
                    return oauth_error(503, "temporarily_unavailable");
                }
            }
            // Failed/partial reads project no private data.
            if result.is_ok(){*scope_release=witness;}
            // Details of local filesystem errors are not exposed to remote clients.
            match result {
                Ok(data) => rpc_result_modern(
                    id,
                    json!({"content":[{"type":"text","text":phase!("json_nested_serialization",data.to_string())}],"isError":false}),
                    modern,
                ),
                Err(_) if !cap.attachment_read&&((name==evidence_excerpt::TOOL&&evidence_excerpt::attachment_request(arg))||(name==evidence_note_read::TOOL&&evidence_note_read::attachment_request(arg)))=>
                    oauth_error(403,"insufficient_scope").with_header(h("WWW-Authenticate",&format!("Bearer error=\"insufficient_scope\", scope=\"{} {}\"",cap.scope(),ATTACHMENT_SCOPE))),
                Err(_) => rpc_result_modern(
                    id,
                    json!({"content":[{"type":"text","text":"Unable to read the requested item or query."}],"isError":true}),
                    modern,
                ),
            }
        }
        _ => js(
            if modern { 404 } else { 200 },
            rpc_error(id, -32601, "Method not found"),
        ),
    }
}
fn valid_item_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
/// At most 100 scoped search results or one get_item. The late recheck
/// fails closed on changed/deleted data or collection definition changes,
/// rather than trying to redact an already serialized stale response.
#[derive(Default)]
struct ScopeRelease {
    keys:Option<BTreeSet<String>>,
    definitions:Option<Vec<CollectionScopeDetail>>,
    items:Vec<(String,u64)>,
    batch_items:Vec<(String,u64,[u8;32])>,
    metadata_proofs:Vec<litshop_core::CurrentManifestWitness>,
    excerpt:Option<litshop_core::AgentSourceSnapshot>,
    evidence_note:Option<evidence_note_read::EvidenceReportWitness>,
}
impl ScopeRelease {
    fn has_witness(&self)->bool{self.keys.is_some()||self.definitions.is_some()||!self.items.is_empty()||!self.batch_items.is_empty()||!self.metadata_proofs.is_empty()||self.excerpt.is_some()||self.evidence_note.is_some()}
    fn current(&self,s:&ServerState,cap:&Capability)->bool{
        if !self.has_witness(){return true;}
        let live=phase!("scope_live_collection_keys",cap.live_collection_keys(&s.root));
        if self.keys.as_ref().is_some_and(|keys|keys!=&live){return false;}
        if self.definitions.as_ref().is_some_and(|defs|{
            let actual=collection_scope_details(&s.root,&cap.collections).into_iter().filter(|d|d.status=="active"||d.status=="legacy_literal").collect::<Vec<_>>();
            defs!=&actual
        }){return false;}
        if self.items.is_empty()&&self.batch_items.is_empty()&&self.metadata_proofs.is_empty()&&self.excerpt.is_none()&&self.evidence_note.is_none(){return true;}
        let Ok(reader)=phase!("scope_release_reader_open",LibraryReader::open(&s.root))else{return false;};
        let (approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
        if !self.batch_items.is_empty(){
            if !self.items.is_empty()||!self.metadata_proofs.is_empty()||self.excerpt.is_some()||self.evidence_note.is_some(){return false;}
            let requested=self.batch_items.iter().map(|(id,rev,_)|(id.clone(),*rev)).collect::<Vec<_>>();
            return phase!("scope_release_exact_authority",reader.load_many_exact(&requested,approved,keys)).is_ok_and(|actual|
                actual.len()==self.batch_items.len()&&actual.iter().zip(&self.batch_items).all(|(m,(id,rev,digest))|
                    &m.id==id&&m.revision==*rev&&item_manifest_digest(m).is_ok_and(|d|&d==digest)));
        }
        if let Some(report)=&self.evidence_note{
            if !self.items.is_empty()||!self.metadata_proofs.is_empty()||self.excerpt.is_some(){return false;}
            return report.current(&reader,approved,keys,cap.attachment_read);
        }
        if let Some(excerpt)=&self.excerpt{
            if !self.items.is_empty()||!self.metadata_proofs.is_empty()||evidence_excerpt::is_attachment(excerpt)&&!cap.attachment_read{return false;}
            return reader.revalidate_agent_source_exact(excerpt,approved,keys).is_ok();
        }
        // A proof is created only by the authoritative visible metadata
        // query and belongs to this response; the late check freshly reads
        // the native pack. No proof survives across requests.
        if self.items.len()+self.metadata_proofs.len()>100{return false;}
        phase!("scope_release_exact_authority",reader.revalidate_current_manifest_witnesses_and_fallback(&self.metadata_proofs,&self.items,approved,keys)).is_ok()
    }
}
#[cfg(test)]
fn search(s:&ServerState,cap:&Capability,query:&str)->Result<Value>{search_with_witness(s,cap,query,&mut ScopeRelease::default())}
/// Search only a public metadata projection, not the Core's complete
/// serialized metadata. A query over raw metadata could disclose even an
/// omitted field through result membership (e.g. guessed credentials).
fn visible_metadata_match(m:&UnitManifest,cap:&Capability,live:&BTreeSet<String>,terms:&[String])->bool{
    let meta=&m.metadata;
    let mut fields=vec![m.title.as_str()];
    fields.extend(meta.creators.iter().map(String::as_str));
    fields.extend(meta.tags.iter().map(String::as_str));
    fields.extend(meta.collections.iter().filter(|c|cap.library||live.contains(*c)).map(String::as_str));
    fields.extend([meta.doi.as_deref(),meta.date.as_deref(),meta.publication.as_deref(),meta.item_type.as_deref(),
        meta.url.as_deref().filter(|u|public_item_url(u)),meta.abstract_text.as_deref()].into_iter().flatten());
    let folded=fields.into_iter().map(str::to_lowercase).collect::<Vec<_>>();
    terms.iter().all(|t|folded.iter().any(|f|f.contains(t)))
}
/// Ordered source-only match stream. It never uses the raw metadata index
/// as a candidate selector, even as a "rechecked" candidate: hidden fields
/// could otherwise influence which visible substrings are selected by FTS.
/// SQLite NOCASE compares ASCII case-insensitively up to an embedded NUL,
/// then uses the byte length to break equal prefixes. Keep the merge cursor
/// order identical to the native database even for unusual imported titles.
fn sqlite_title_key(title:&str)->(String,usize){
    (title.split('\0').next().unwrap_or("").to_ascii_lowercase(),title.len())
}
struct SourceMatches<'a>{
    library:&'a LibraryReader,
    query:&'a str,
    approved_ids:Option<&'a [String]>,
    live_collection_keys:Option<&'a [String]>,
    pending:VecDeque<litshop_core::ItemSummary>,
    after:Option<litshop_core::ListCursor>,
    exhausted:bool,
}
impl<'a> SourceMatches<'a>{
    fn new(library:&'a LibraryReader,query:&'a str,approved_ids:Option<&'a [String]>,live_collection_keys:Option<&'a [String]>)->Self{Self{library,query,approved_ids,live_collection_keys,pending:VecDeque::new(),after:None,exhausted:false}}
    fn matches(&mut self,item:&litshop_core::ItemSummary)->Result<bool>{
        loop{
            if let Some(next)=self.pending.front(){
                // Core keyset uses SQLite NOCASE (ASCII folding) + stable ID.
                let order=sqlite_title_key(&next.title).cmp(&sqlite_title_key(&item.title)).then(next.id.cmp(&item.id));
                match order{
                    std::cmp::Ordering::Less=>{self.pending.pop_front();continue;},
                    std::cmp::Ordering::Greater=>return Ok(false),
                    std::cmp::Ordering::Equal=>{
                        let hit=self.pending.pop_front().unwrap();
                        return Ok(hit.id==item.id&&hit.revision==item.revision);
                    }
                }
            }
            if self.exhausted{return Ok(false);}
            // Existing read-only authoritative projection only. No raw
            // metadata query or transient whole-library reconstruction.
            let page=phase!("sqlite_source_query",self.library.search_page_non_metadata_scoped(self.query,self.after.as_ref(),256,self.approved_ids,self.live_collection_keys))?;
            self.exhausted=page.next.is_none();
            self.after=page.next;
            self.pending=VecDeque::from(page.items);
        }
    }
}
/// Merge two independent restricted keyset streams. Public metadata
/// candidates are selected only from Core's authenticated visible-field
/// projection; source candidates only from source document kinds.
fn indexed_visible_search(
    s:&ServerState,library:&LibraryReader,cap:&Capability,query:&str,_terms:&[String],
    witness:&mut ScopeRelease,
)->Result<Option<Value>>{
    indexed_visible_search_page_size(s,library,cap,query,witness,100)
}
fn indexed_visible_search_page_size(
    s:&ServerState,library:&LibraryReader,cap:&Capability,query:&str,witness:&mut ScopeRelease,page_size:usize,
)->Result<Option<Value>>{
    anyhow::ensure!((1..=100).contains(&page_size),"visible page size");
    const LIMIT:usize=100;
    const MAX_SCAN:usize=100_000;
    let live=phase!("search_live_collection_keys",cap.live_collection_keys(&s.root));
    if !cap.library{witness.keys=Some(live.clone());}
    if !cap.library&&(cap.approved_ids.is_empty()||live.is_empty()){return Ok(Some(json!({"items":[]})));}
    // Exact approval snapshot AND current committed membership apply in
    // Core before candidate revalidation, including each source mode probe.
    // Recheck current authoritative manifests and live scope here and again
    // after durable audit: never trust disposable membership alone.
    let approved=(!cap.library).then(||cap.approved_ids.iter().cloned().collect::<Vec<_>>());
    let visible_keys=(!cap.library).then(||live.iter().cloned().collect::<Vec<_>>());
    // Independent request-local keyset buffers. Each stream owns its
    // cursor and an exact exhausted marker from its own committed scoped
    // query. Do not rerun source mode probes or visible candidate authority
    // validation for overlapping pages, and never share this state across
    // requests, grants, or the late post-audit witness.
    struct Stream{
        pending:VecDeque<litshop_core::ItemSummary>,
        after:Option<litshop_core::ListCursor>,
        exhausted:bool,
    }
    impl Stream{
        fn new()->Self{Self{pending:VecDeque::new(),after:None,exhausted:false}}
        fn needs_page(&self)->bool{self.pending.is_empty()&&!self.exhausted}
        fn put(&mut self,page:litshop_core::ItemPage)->Result<()>{
            anyhow::ensure!(!page.items.is_empty()||page.next.is_none(),"invalid empty continuation page");
            if let (Some(old),Some(next))=(&self.after,&page.next){
                anyhow::ensure!(sqlite_title_key(&next.title).cmp(&sqlite_title_key(&old.title)).then(next.id.cmp(&old.id)).is_gt(),"search cursor did not advance");
            }
            self.exhausted=page.next.is_none();self.after=page.next;self.pending=VecDeque::from(page.items);Ok(())
        }
    }
    let mut metadata=Stream::new();let mut sources=Stream::new();
    let mut metadata_proofs=BTreeMap::new();
    let mut results=Vec::new();let mut returned=BTreeSet::new();let mut scanned=0usize;
    loop{
        if metadata.needs_page(){
            #[cfg(test)] phase_profile::fetch(false);
            anyhow::ensure!(metadata_proofs.is_empty(),"unconsumed metadata proofs");
            // Both independent streams can share exactly one request-local
            // read-only SQLite snapshot when they simultaneously need a page.
            // No cross-request handle or proof cache. Keep the separate route
            // for independent continuation pages and a measured rollback flag.
            let paired=if sources.needs_page() &&
                std::env::var_os("LIT_SCOPE_PAIRED_SEARCH").as_deref()
                    .is_none_or(|v|v==std::ffi::OsStr::new("1")) {
                #[cfg(test)] phase_profile::fetch(true);
                let (metadata_page,source_page)=match phase!("sqlite_paired_metadata_source_query",library.search_paired_metadata_source_pages_with_witness(query,metadata.after.as_ref(),sources.after.as_ref(),page_size,visible_keys.as_deref(),approved.as_deref())){
                    Ok(page)=>page,Err(_)=>return Ok(None),
                };
                Some((metadata_page,source_page))
            }else{None};
            let ((page,proofs),paired_source)=match paired{
                Some((metadata_page,source_page))=>(metadata_page,Some(source_page)),
                None=>{
                    let page=match phase!("sqlite_visible_metadata_query",library.search_page_visible_metadata_scoped_with_witness(query,metadata.after.as_ref(),page_size,visible_keys.as_deref(),approved.as_deref())){
                        Ok(page)=>page,
                        // No partly prepared results escape an invalid projection.
                        Err(_)=>return Ok(None),
                    };
                    (page,None)
                }
            };
            // Keep tiny/empty result sets on the allocation-free check,
            // but index the page once for larger proof sets. Both paths
            // enforce precisely the same key membership predicate.
            if proofs.len()>=16{
                let page_ids=page.items.iter().map(|item|item.id.as_str()).collect::<BTreeSet<_>>();
                anyhow::ensure!(proofs.keys().all(|id|page_ids.contains(id.as_str())),"unbound metadata proof");
            }else{
                anyhow::ensure!(proofs.keys().all(|id|page.items.iter().any(|item|item.id==*id)),"unbound metadata proof");
            }
            metadata_proofs=proofs;
            metadata.put(page)?;
            if let Some(source)=paired_source{sources.put(source?)?;}
        }
        if sources.needs_page(){
            #[cfg(test)] phase_profile::fetch(true);
            let page=phase!("sqlite_source_query",library.search_page_non_metadata_scoped(query,sources.after.as_ref(),page_size,approved.as_deref(),visible_keys.as_deref()))?;
            sources.put(page)?;
        }
        let (i,metadata_hit,source_hit)=match (metadata.pending.front(),sources.pending.front()){
            (None,None)=>{
                if metadata.exhausted&&sources.exhausted{return Ok(Some(json!({"items":results})));}
                continue;
            }
            (Some(_),None) => (metadata.pending.pop_front().unwrap(),true,false),
            (None,Some(_)) => (sources.pending.pop_front().unwrap(),false,true),
            (Some(m),Some(x))=>{
                let order=sqlite_title_key(&m.title).cmp(&sqlite_title_key(&x.title)).then(m.id.cmp(&x.id));
                match order{
                    std::cmp::Ordering::Less=>(metadata.pending.pop_front().unwrap(),true,false),
                    std::cmp::Ordering::Greater=>(sources.pending.pop_front().unwrap(),false,true),
                    std::cmp::Ordering::Equal=>{
                        // Concurrent snapshots with different revision or
                        // title bytes cannot form one claimed exact hit.
                        anyhow::ensure!(m.revision==x.revision&&m.title==x.title,"search projection changed during merge");
                        sources.pending.pop_front();(metadata.pending.pop_front().unwrap(),true,true)
                    }
                }
            }
        };
        let proof=if metadata_hit{metadata_proofs.remove(&i.id)}else{None};
        scanned+=1;anyhow::ensure!(scanned<=MAX_SCAN,"visible search scan limit");
        if returned.contains(&i.id)||(!cap.library&&!cap.approved_ids.contains(&i.id)){continue;}
        // Core public candidate already proves native digest/fields/live
        // scope. Pure source hit still needs its current native permission
        // check; every result has the mandatory late batched witness.
        if !metadata_hit{
            if !source_hit{continue;}
            let m=phase!("visible_result_manifest_recheck",library.load(&i.id))?;
            if m.revision!=i.revision||m.title!=i.title||!cap.permits_with_keys(&m,&live){continue;}
        }
        returned.insert(i.id.clone());
        if let Some(proof)=proof{
            anyhow::ensure!(proof.id()==i.id&&proof.revision()==i.revision&&proof.title()==i.title,"metadata proof/result mismatch");
            witness.metadata_proofs.push(proof);
        }else{
            witness.items.push((i.id.clone(),i.revision));
        }
        results.push(json!({"id":i.id,"title":i.title}));
        if results.len()>=LIMIT||(!cap.library&&results.len()>=cap.approved_ids.len()){
            return Ok(Some(json!({"items":results})));
        }
    }
}
fn search_with_witness(s:&ServerState,cap:&Capability,query:&str,witness:&mut ScopeRelease)->Result<Value>{
    let terms=query.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    anyhow::ensure!(terms.len()<=32,"search term limit");
    if terms.is_empty(){
        return search_scan_with_witness(s,cap,query,witness);
    }
    let library=phase!("reader_open",LibraryReader::open(&s.root))?;
    let mut indexed_witness=ScopeRelease::default();
    if let Some(result)=indexed_visible_search(s,&library,cap,query,&terms,&mut indexed_witness)?{
        *witness=indexed_witness;
        return Ok(result);
    }
    search_scan_with_witness(s,cap,query,witness)
}
fn search_scan_with_witness(s: &ServerState, cap: &Capability, query: &str,witness:&mut ScopeRelease) -> Result<Value> {
    let library=phase!("reader_open",LibraryReader::open(&s.root))?;
    const LIMIT:usize=100;
    const MAX_SCAN:usize=100_000;
    let terms=query.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    anyhow::ensure!(terms.len()<=32,"search term limit");
    // Empty whole-library list has no content-dependent membership oracle.
    // Preserve the fast path rather than repeating a content search.
    if cap.library&&terms.is_empty(){
        let page=phase!("sqlite_open_and_query",library.list_page(None,LIMIT))?;
        return Ok(phase!("result_projection",json!({"items":page.items.into_iter().map(|i|json!({"id":i.id,"title":i.title})).collect::<Vec<_>>()})));
    }
    let live=cap.live_collection_keys(&s.root);
    if !cap.library{witness.keys=Some(live.clone());}
    if !cap.library&&(cap.approved_ids.is_empty()||live.is_empty()){return Ok(json!({"items":[]}));}
    let approved=(!cap.library).then(||cap.approved_ids.iter().cloned().collect::<Vec<_>>());
    let visible_keys=(!cap.library).then(||live.iter().cloned().collect::<Vec<_>>());
    let mut source=SourceMatches::new(&library,query,approved.as_deref(),visible_keys.as_deref());
    let mut results=Vec::new();let mut returned=BTreeSet::new();let mut cursor=None;let mut scanned=0usize;
    loop{
        // Enumerate metadata independently of the raw content index; hidden
        // fields cannot alter visible metadata candidate membership.
        let page=phase!("sqlite_open_and_query",if cap.library{library.list_page(cursor.as_ref(),256)}else{library.list_page_indexed_only(cursor.as_ref(),256)})?;
        for item in page.items{
            scanned+=1;
            anyhow::ensure!(scanned<=MAX_SCAN,"visible search scan limit");
            if returned.contains(&item.id)||(!cap.library&&!cap.approved_ids.contains(&item.id)){continue;}
            let manifest=phase!("visible_scan_manifest_read",library.load(&item.id))?;
            if manifest.revision!=item.revision||!cap.permits_with_keys(&manifest,&live){continue;}
            let matched=terms.is_empty()||visible_metadata_match(&manifest,cap,&live,&terms)
                ||source.matches(&item)?;
            if !matched{continue;}
            returned.insert(item.id.clone());
            witness.items.push((manifest.id.clone(),manifest.revision));
            results.push(json!({"id":manifest.id,"title":manifest.title}));
            if results.len()>=LIMIT||(!cap.library&&results.len()>=cap.approved_ids.len()){
                return Ok(json!({"items":results}));
            }
        }
        cursor=match page.next{Some(next)=>Some(next),None=>break};
    }
    Ok(json!({"items":results}))
}
#[cfg(test)]
fn list_collections(s:&ServerState,cap:&Capability)->Result<Value>{list_collections_with_witness(s,cap,&mut ScopeRelease::default())}
fn list_collections_with_witness(s:&ServerState,cap:&Capability,witness:&mut ScopeRelease)->Result<Value>{
    if !cap.library{
        let details=collection_scope_details(&s.root,&cap.collections).into_iter()
            .filter(|d|d.status=="active"||d.status=="legacy_literal").collect::<Vec<_>>();
        let keys=details.iter().map(|d|d.membership_key.clone()).collect::<Vec<_>>();
        witness.definitions=Some(details.clone());
        return Ok(json!({"collections":keys,"collection_details":details,"snapshot_item_count":cap.approved_ids.len()}));
    }
    let reader=LibraryReader::open(&s.root)?;
    // Stable empty native definitions are discoverable for already-authorized
    // full-library clients; missing/deleted markers aren't advertised as active.
    let native=reader.organization()?.collections.into_iter().filter(|d|!d.deleted)
        .filter_map(|d|litshop_core::collection_membership_key(&d.id).ok()).collect::<BTreeSet<_>>();
    let mut names=native.iter().take(1000).cloned().collect::<BTreeSet<_>>();
    let mut cursor=None;
    loop{
        let page=reader.list_page(cursor.as_ref(),256)?;
        for i in page.items{
            for key in reader.load(&i.id)?.metadata.collections{
                if !key.starts_with("lit-collection:")||native.contains(&key){
                    names.insert(key);
                    if names.len()>1000{names.pop_last();}
                }
            }
        }
        cursor=match page.next{Some(next)=>Some(next),None=>break};
    }
    let keys=names.into_iter().collect::<Vec<_>>();
    Ok(json!({"collections":keys,"collection_details":collection_scope_details(&s.root,&keys)}))
}
// Metadata URLs can contain transient credentials. Match the explicit
// known-name boundary used by the offline capture/host; ordinary references
// and noncredential query names remain visible. This is not redaction of
// arbitrary note/fulltext contents.
fn public_item_url(raw:&str)->bool{litshop_core::public_item_url(raw)}
struct ItemCoverageProjection{
    attachments:BTreeMap<String,Value>,
    expected_sources:usize,
    expected_incomplete:usize,
}
/// No paths, fragments, raw anchors, hashes, diagnostic detail, global counts
/// or arbitrary continuation payload leave the authorized item response.
fn exact_item_coverage(m:&UnitManifest,rows:Vec<litshop_core::SourceCoverage>)->Option<ItemCoverageProjection>{
    if rows.len()!=m.attachments.len(){return None;}
    let expected=m.attachments.iter().map(|a|(a.id.as_str(),a)).collect::<BTreeMap<_,_>>();
    if expected.len()!=m.attachments.len(){return None;}
    let mut out=ItemCoverageProjection{attachments:BTreeMap::new(),expected_sources:0,expected_incomplete:0};
    for row in rows{
        let a=expected.get(row.attachment_id.as_str())?;
        if row.unit_id!=m.id||row.unit_revision!=m.revision||row.attachment_version!=a.version||
           row.attachment_sha256!=a.sha256||row.source_bytes!=a.size{return None;}
        if row.expected_fulltext{
            out.expected_sources+=1;
            if row.state!=litshop_core::SourceCoverageState::Complete||!row.verified_source{out.expected_incomplete+=1;}
        }
        // Only a verified, well-formed contiguous plaintext prefix gets a
        // numeric progress count. Other formats retain the coarse summary.
        let plaintext_progress=if row.kind==litshop_core::SourceCoverageKind::PlainText&&row.verified_source{
            let mut end=0;
            let mut valid=true;
            for range in &row.ranges {
                match range {
                    litshop_core::SourceCoverageRange::Bytes{start_byte,end_byte}
                        if *start_byte==end&&*end_byte>=end&&*end_byte<=row.source_bytes=>end=*end_byte,
                    _=>{valid=false;break;}
                }
            }
            if valid&&(row.state!=litshop_core::SourceCoverageState::Complete||end==row.source_bytes){
                Some(json!({"indexed_bytes":end,"total_bytes":row.source_bytes}))
            }else{None}
        }else{None};
        let summary=json!({"kind":row.kind,"state":row.state,"expected_fulltext":row.expected_fulltext,
            "verified_source":row.verified_source,"indexed_ranges":row.ranges.len(),
            "total_segments":row.total_segments,"has_continuation":row.continuation.is_some(),"plaintext_progress":plaintext_progress});
        if out.attachments.insert(row.attachment_id,summary).is_some(){return None;}
    }
    Some(out)
}
#[cfg(test)]
fn item(s:&ServerState,cap:&Capability,id:&str)->Result<Value>{item_with_witness(s,cap,id,&mut ScopeRelease::default())}
fn item_with_witness(s: &ServerState, cap: &Capability, id: &str,witness:&mut ScopeRelease) -> Result<Value> {
    let library = LibraryReader::open(&s.root)?;
    let m = library.load(id)?;
    let live=cap.live_collection_keys(&s.root);
    if !cap.permits_with_keys(&m,&live) {
        bail!("item not available within scope");
    }
    if !cap.library{witness.keys=Some(live.clone());}
    witness.batch_items.push((m.id.clone(),m.revision,item_manifest_digest(&m)?));
    project_item(&library,cap,&live,&m)
}

/// SHA is derived from the entire freshly verified manifest, not a projected
/// title/revision. Keep only the digest through release, never cross-request.
fn item_manifest_digest(m:&UnitManifest)->Result<[u8;32]>{
    Ok(Sha256::digest(serde_json::to_vec(m)?).into())
}
fn items_with_witness(s:&ServerState,cap:&Capability,arg:&Value,witness:&mut ScopeRelease)->Result<Value>{
    const MAX_ITEMS:usize=16;
    const MAX_PROJECTED_BYTES:usize=4*1024*1024;
    let object=arg.as_object().context("invalid items request")?;
    anyhow::ensure!(object.len()==1,"invalid items request");
    let rows=object.get("items").and_then(Value::as_array).context("invalid items request")?;
    anyhow::ensure!(!rows.is_empty()&&rows.len()<=MAX_ITEMS,"item count exceeds budget");
    let mut seen=BTreeSet::new();
    let mut expected=Vec::with_capacity(rows.len());
    for row in rows{
        let row=row.as_object().context("invalid item request")?;
        anyhow::ensure!(row.len()==2,"invalid item request");
        let id=row.get("id").and_then(Value::as_str).filter(|id|valid_item_id(id)).context("invalid item ID")?;
        let revision=row.get("revision").and_then(Value::as_u64).filter(|rev|*rev>0).context("invalid item revision")?;
        anyhow::ensure!(seen.insert(id),"duplicate item");
        expected.push((id.to_owned(),revision));
    }
    let library=LibraryReader::open(&s.root)?;
    let live=cap.live_collection_keys(&s.root);
    let (approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
    // Core preflights every requested ID/scope and enforces aggregate
    // authoritative raw manifest budget (64 MiB) in one exact snapshot.
    let actual=library.load_many_exact(&expected,approved,keys)?;
    anyhow::ensure!(actual.len()==expected.len(),"incomplete item batch");
    let mut fingerprints=Vec::with_capacity(rows.len());
    let mut projected=Vec::with_capacity(rows.len());
    let mut bytes=0usize;
    for (m,(id,rev)) in actual.iter().zip(&expected){
        anyhow::ensure!(&m.id==id&&m.revision==*rev&&cap.permits_with_keys(m,&live),"item unavailable");
        fingerprints.push((id.clone(),*rev,item_manifest_digest(m)?));
        let item=project_item(&library,cap,&live,m)?;
        bytes=bytes.checked_add(serde_json::to_vec(&item)?.len()).context("item response overflow")?;
        anyhow::ensure!(bytes<=MAX_PROJECTED_BYTES,"item response exceeds batch budget");
        projected.push(item);
    }
    // Nothing is released unless the complete exact receipt is bound.
    if !cap.library{witness.keys=Some(live);}
    witness.batch_items=fingerprints;
    Ok(json!({"items":projected}))
}
/// HMAC-SHA256 over canonical tuple framing. The server key is ephemeral; a
/// process restart invalidates outstanding cursors, not durable item data.
fn detail_cursor_mac(key:&[u8;32],data:&[u8])->[u8;32]{
    let mut inner=[0x36u8;64];let mut outer=[0x5cu8;64];
    for i in 0..32{inner[i]^=key[i];outer[i]^=key[i];}
    let mut h=Sha256::new();h.update(inner);h.update(data);
    let mut h2=Sha256::new();h2.update(outer);h2.update(h.finalize());
    h2.finalize().into()
}
fn item_details_with_witness(s:&ServerState,cap:&Capability,grant_id:Option<&str>,arg:&Value,witness:&mut ScopeRelease)->Result<Value>{
    let o=arg.as_object().context("invalid detail request")?;
    anyhow::ensure!(o.keys().all(|k|matches!(k.as_str(),"id"|"revision"|"kind"|"limit"|"cursor")),"invalid detail request");
    let id=o.get("id").and_then(Value::as_str).filter(|v|valid_item_id(v)).context("invalid item ID")?;
    let revision=o.get("revision").and_then(Value::as_u64).filter(|v|*v>0).context("invalid revision")?;
    let kind=o.get("kind").and_then(Value::as_str).filter(|v|matches!(*v,"notes"|"annotations"|"attachments")).context("invalid kind")?;
    let limit=match o.get("limit"){None=>16,Some(v)=>v.as_u64().filter(|v|(1..=32).contains(v)).context("invalid limit")?};
    let library=LibraryReader::open(&s.root)?;
    let live=cap.live_collection_keys(&s.root);
    let (approved,keys)=if cap.library{(None,None)}else{(Some(&cap.approved_ids),Some(&live))};
    let result=library.load_many_exact(&[(id.to_owned(),revision)],approved,keys)?;
    let m=result.first().context("item unavailable")?;
    anyhow::ensure!(result.len()==1&&m.id==id&&m.revision==revision&&cap.permits_with_keys(m,&live),"item unavailable");
    let digest=item_manifest_digest(m)?;
    let scope=cap.scope();
    let grant_id=grant_id.context("grant required")?;
    let sign=|offset:u64|->Result<[u8;32]>{
        let message=serde_json::to_vec(&("lit-detail-v1",id,revision,kind,limit,offset,digest,&scope,grant_id))?;
        Ok(detail_cursor_mac(&s.cursor_key,&message))
    };
    let offset=match o.get("cursor"){
        None=>0,
        Some(c)=>{
            let token=c.as_str().filter(|s|s.len()==54).context("invalid cursor")?;
            let raw=URL_SAFE_NO_PAD.decode(token)?;
            anyhow::ensure!(raw.len()==40&&URL_SAFE_NO_PAD.encode(&raw)==token,"invalid cursor");
            let offset=u64::from_be_bytes(raw[..8].try_into()?);
            anyhow::ensure!(bool::from(sign(offset)?.as_slice().ct_eq(&raw[8..])),"invalid cursor");
            offset
        }
    };
    let offset=usize::try_from(offset)?;
    let total=match kind{"notes"=>m.notes.len(),"annotations"=>m.annotations.len(),_=>m.attachments.len()};
    anyhow::ensure!(offset<=total&&(offset==0||offset<total),"invalid cursor offset");
    let end=offset.saturating_add(limit as usize).min(total);
    let items:Vec<Value>=match kind{
        "notes"=>m.notes[offset..end].iter().map(|n|json!({"id":n.id,"has_evidence_receipt":n.evidence.is_some(),"text":n.text.chars().take(8192).collect::<String>(),"truncated":n.text.chars().nth(8192).is_some()})).collect(),
        "annotations"=>m.annotations[offset..end].iter().map(|a|json!({"id":a.id,"attachment_id":a.attachment_id,"attachment_version":a.attachment_version,"kind":a.kind,"text":a.text.chars().take(4096).collect::<String>(),"text_truncated":a.text.chars().nth(4096).is_some(),"comment":a.comment.chars().take(4096).collect::<String>(),"comment_truncated":a.comment.chars().nth(4096).is_some(),"page":a.page,"timestamp_ms":a.timestamp_ms,"color":a.color})).collect(),
        _=>m.attachments[offset..end].iter().map(|a|json!({"id":a.id,"file_name":a.file_name,"media_type":a.media_type,"version":a.version})).collect(),
    };
    let next_cursor=if end<total{
        let n=u64::try_from(end)?;let mut raw=[0u8;40];
        raw[..8].copy_from_slice(&n.to_be_bytes());raw[8..].copy_from_slice(&sign(n)?);
        Some(URL_SAFE_NO_PAD.encode(raw))
    }else{None};
    let data=json!({"id":id,"revision":revision,"kind":kind,"total":total,"items":items,"next_cursor":next_cursor});
    anyhow::ensure!(serde_json::to_vec(&data)?.len()<=2*1024*1024,"detail response exceeds budget");
    if !cap.library{witness.keys=Some(live);}
    witness.batch_items.push((m.id.clone(),m.revision,digest));
    Ok(data)
}
fn project_item(library:&LibraryReader,cap:&Capability,live:&BTreeSet<String>,m:&UnitManifest)->Result<Value>{
    // Explicitly choose public fields; never expose attachment paths, arbitrary
    // importer metadata, device configuration, or local authorization state.
    let meta = &m.metadata;
    let url=meta.url.as_ref().filter(|u|public_item_url(u));
    // Only after native live scope succeeds. Do not rebuild/search private
    // sources if the disposable coverage projection is unavailable.
    let coverage=if m.attachments.is_empty(){exact_item_coverage(&m,vec![])}else if m.attachments.len()>200{None}else{
        library.indexed_source_coverage(&m.id).ok().and_then(|rows|exact_item_coverage(m,rows))
    };
    let coverage_summary=match &coverage{
        Some(c)=>json!({"status":if m.attachments.is_empty(){"not_applicable"}else{"available"},
            "expected_sources":c.expected_sources,"expected_incomplete":c.expected_incomplete,
            "expected_source_coverage_complete":if c.expected_sources>0{Some(c.expected_incomplete==0)}else{None}}),
        None=>json!({"status":"unavailable","expected_source_coverage_complete":Value::Null}),
    };
    let notes = m.notes.iter().take(100).map(|n|json!({"id":n.id,"has_evidence_receipt":n.evidence.is_some(),"text":n.text.chars().take(8192).collect::<String>(),"truncated":n.text.chars().nth(8192).is_some()})).collect::<Vec<_>>();
    let annotations = m.annotations.iter().take(200).map(|a|json!({"id":a.id,"attachment_id":a.attachment_id,"attachment_version":a.attachment_version,"kind":a.kind,"text":a.text.chars().take(4096).collect::<String>(),"comment":a.comment.chars().take(4096).collect::<String>(),"page":a.page,"timestamp_ms":a.timestamp_ms,"color":a.color})).collect::<Vec<_>>();
    let data = json!({
        "id":m.id,"title":m.title,"revision":m.revision,
        "metadata":{"creators":meta.creators,"tags":meta.tags,"collections":meta.collections.iter().filter(|c|cap.library||live.contains(*c)).collect::<Vec<_>>(),"doi":meta.doi,"date":meta.date,"publication":meta.publication,"item_type":meta.item_type,"url":url,"abstract_text":meta.abstract_text},
        "notes":notes,"notes_count":m.notes.len(),
        "annotations":annotations,"annotations_count":m.annotations.len(),
        "attachments":m.attachments.iter().take(200).map(|a|json!({"id":a.id,"file_name":a.file_name,"media_type":a.media_type,"version":a.version,
            "source_coverage":coverage.as_ref().and_then(|c|c.attachments.get(&a.id))})).collect::<Vec<_>>(),"attachments_count":m.attachments.len(),
        "source_coverage":coverage_summary
    });
    if data.to_string().len() > 2 * 1024 * 1024 {
        bail!("item response exceeds the service response budget");
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_http::Response;

    fn status(r: &Reply) -> u16 {
        r.status_code().0
    }
    fn data(r: Reply) -> Value {
        let mut reader = r.into_reader();
        let mut buf = String::new();
        reader.read_to_string(&mut buf).unwrap();
        serde_json::from_str(&buf).unwrap()
    }
    fn location(r: &Response<std::io::Cursor<Vec<u8>>>) -> Url {
        let h = r
            .headers()
            .iter()
            .find(|x| x.field.equiv("Location"))
            .unwrap();
        Url::parse(h.value.as_str()).unwrap()
    }
    fn setup(approve: bool) -> Arc<ServerState> {
        make_state(
            Path::new("."),
            "127.0.0.1:34534".parse().unwrap(),
            Arc::new(move |_| approve),
        )
        .unwrap()
    }
    fn reg(s: &ServerState) -> String {
        data(register(s,json!({"client_name":"Test","redirect_uris":["http://127.0.0.1:34535/callback"],"token_endpoint_auth_method":"none"})))["client_id"].as_str().unwrap().to_owned()
    }
    fn auth(s: &Arc<ServerState>, client: &str, verifier: &str) -> String {
        let r = authorize(
            s,
            BTreeMap::from([
                ("client_id".into(), client.into()),
                (
                    "redirect_uri".into(),
                    "http://127.0.0.1:34535/callback".into(),
                ),
                ("response_type".into(), "code".into()),
                ("state".into(), "opaque-state".into()),
                ("code_challenge_method".into(), "S256".into()),
                ("code_challenge".into(), challenge(verifier)),
                ("resource".into(), s.resource.clone()),
                ("scope".into(), READ_SCOPE.into()),
            ]),
        );
        assert_eq!(status(&r), 302);
        location(&r)
            .query_pairs()
            .find(|(k, _)| k == "request_id")
            .unwrap()
            .1
            .into_owned()
    }
    fn wait_decision(s: &ServerState, id: &str) -> Url {
        for _ in 0..100 {
            let r = pending_status(s, id);
            if status(&r) == 302 {
                return location(&r);
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("approval callback did not finish")
    }
    fn exchange(s: &ServerState, client: &str, code: &str, verifier: &str) -> Reply {
        token(
            s,
            BTreeMap::from([
                ("grant_type".into(), "authorization_code".into()),
                ("client_id".into(), client.into()),
                (
                    "redirect_uri".into(),
                    "http://127.0.0.1:34535/callback".into(),
                ),
                ("resource".into(), s.resource.clone()),
                ("code".into(), code.into()),
                ("code_verifier".into(), verifier.into()),
            ]),
        )
    }
    #[test]
    fn loopback_redirect_policy() {
        assert!(redirect_valid("http://127.0.0.1:34535/callback"));
        assert!(redirect_valid("http://[::1]:34535/callback"));
        assert!(!redirect_valid("http://example.org:34535/callback"));
        assert!(!redirect_valid("http://attacker@127.0.0.1:34535/callback"));
        assert!(!redirect_valid("http://127.0.0.1:34535/callback#frag"));
        assert!(make_state(
            Path::new("."),
            "0.0.0.0:34534".parse().unwrap(),
            Arc::new(|_| true)
        )
        .is_err());
    }
    #[test]
    fn pkce_issue_consume_and_revoke() {
        let s = setup(true);
        let c = reg(&s);
        let verifier = secret();
        let pending = auth(&s, &c, &verifier);
        let callback = wait_decision(&s, &pending);
        let q: HashMap<_, _> = callback.query_pairs().into_owned().collect();
        assert_eq!(q["state"], "opaque-state");
        assert_eq!(status(&pending_status(&s, &pending)), 400);
        let first = exchange(&s, &c, &q["code"], &verifier);
        assert_eq!(status(&first), 200);
        let first = data(first);
        let access = first["access_token"].as_str().unwrap();
        assert!(s.auth.lock().unwrap().tokens.contains_key(&hash(access)));
        assert_eq!(status(&exchange(&s, &c, &q["code"], &verifier)), 400);
        revoke(
            &s,
            BTreeMap::from([("client_id".into(), c), ("token".into(), access.into())]),
        );
        assert!(!s.auth.lock().unwrap().tokens.contains_key(&hash(access)));
    }
    #[test]
    fn actual_long_callback_and_exact_scope_native_approval_or_denial(){
        use litshop_core::{Library,Metadata};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();let root=td.path().join("library");
        let mut lib=Library::open(&root).unwrap();
        let key=format!("{}scope-tail","k".repeat(700));
        let allowed=lib.create_with_metadata("Owned allowed long scope",Metadata{collections:vec![key.clone()],..Default::default()}).unwrap();
        let private=lib.create("Owned private").unwrap();
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (request_tx,request_rx)=mpsc::sync_channel(1);
        let (decision_tx,decision_rx)=mpsc::sync_channel(1);
        let decision_rx=Mutex::new(decision_rx);
        let state=make_state(&root,addr,Arc::new(move |request|{
            if request_tx.send(request).is_err(){return false;}
            decision_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap_or(false)
        })).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),&root,&state.origin).unwrap()).unwrap();
        let server=tiny_http::Server::http(addr).unwrap();
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let stop_server=stop.clone();let inner=state.clone();let runner=thread::spawn(move||run_server(inner,server,stop_server));
        let resource=format!("http://{addr}/mcp");
        let callback=format!("http://127.0.0.1:38444/{}exact-tail","x".repeat(1800));
        let wrong=callback.replace("exact-tail","other-tail");
        let client_name=format!("{}name-tail","n".repeat(150));
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode(key.as_bytes()));
        let reg_json=json!({"client_name":client_name,"redirect_uris":[callback],"application_type":"native","grant_types":["authorization_code"]}).to_string();
        let (status,_,body,_)=bench_http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&reg_json);
        assert_eq!(status,201);
        let client=serde_json::from_slice::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_owned();
        let authorize_for=|redirect:&str,verifier:&str|{
            let ch=challenge(verifier);
            let query=bench_encode(&[("client_id",&client),("redirect_uri",redirect),("response_type","code"),("state","owned-long"),("resource",&resource),("scope",&scope),("code_challenge_method","S256"),("code_challenge",&ch)]);
            bench_http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"")
        };
        assert_eq!(authorize_for(&wrong,&secret()).0,400);
        for allow in [false,true]{
            let verifier=secret();
            let (status,headers,_,_)=authorize_for(&callback,&verifier);assert_eq!(status,302);
            let waiting=Url::parse(&headers["location"]).unwrap();
            let path=format!("{}?{}",waiting.path(),waiting.query().unwrap());
            let req=request_rx.recv_timeout(Duration::from_secs(4)).unwrap();
            assert_eq!(req.client_name,client_name);assert_eq!(req.redirect_uri,callback);assert_eq!(req.scope,scope);
            assert_eq!(req.collections,vec![key.clone()]);assert_eq!(req.collection_details[0].membership_key,key);
            assert_eq!(req.approved_items,1);
            decision_tx.send(allow).unwrap();
            let limit=Instant::now()+Duration::from_secs(5);
            let redirected=loop{
                let (status,h,_,_)=bench_http(addr,"GET",&path,&[],"");
                if status==302{break Url::parse(&h["location"]).unwrap();}
                assert_eq!(status,200);assert!(Instant::now()<limit);thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(redirected.path(),Url::parse(&callback).unwrap().path());
            let q=redirected.query_pairs().into_owned().collect::<HashMap<_,_>>();
            assert_eq!(q["state"],"owned-long");
            if !allow{
                assert_eq!(q["error"],"access_denied");assert!(!q.contains_key("code"));
                assert!(state.auth.lock().unwrap().codes.is_empty());continue;
            }
            let code=&q["code"];
            let form=bench_encode(&[("grant_type","authorization_code"),("client_id",&client),("redirect_uri",&callback),("code",code),("code_verifier",&verifier),("resource",&resource)]);
            let (status,_,body,_)=bench_http(addr,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&form);
            assert_eq!(status,200);
            let value=serde_json::from_slice::<Value>(&body).unwrap();
            let token=value["access_token"].as_str().unwrap();
            let store=state.auth.lock().unwrap();
            let grant=store.tokens.get(&hash(token)).unwrap();
            assert!(grant.cap.approved_ids.contains(&allowed));
            assert!(!grant.cap.approved_ids.contains(&private));
        }
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }
    #[test]
    fn native_revoke_all_invalidates_pending_consent_and_unexchanged_code() {
        let (request_tx,request_rx)=std::sync::mpsc::sync_channel::<ApprovalRequest>(1);
        let (decision_tx,decision_rx)=std::sync::mpsc::sync_channel::<bool>(1);
        let decision_rx=Mutex::new(decision_rx);
        let s=make_state(Path::new("."),"127.0.0.1:34534".parse().unwrap(),Arc::new(move |request|{
            if request_tx.send(request).is_err(){return false;}
            decision_rx.lock().unwrap().recv_timeout(Duration::from_secs(3)).unwrap_or(false)
        })).unwrap();
        let control=McpControl{state:s.clone()};
        let client=reg(&s);
        let verifier=secret();
        let pending=auth(&s,&client,&verifier);
        let request=request_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(request.request_id,pending);
        assert_eq!(status(&pending_status(&s,&pending)),200);
        control.revoke_all().unwrap();
        decision_tx.send(true).unwrap(); // stale GUI Allow must not recreate pending consent
        let limit=Instant::now()+Duration::from_secs(2);
        while s.active_approvals.load(Ordering::Acquire)>0 {
            assert!(Instant::now()<limit);thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(status(&pending_status(&s,&pending)),400);
        assert!(s.auth.lock().unwrap().codes.is_empty());
        let pending=auth(&s,&client,&verifier);
        let request=request_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(request.request_id,pending);
        decision_tx.send(true).unwrap();
        let callback=wait_decision(&s,&pending);
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        control.revoke_all().unwrap();
        assert_eq!(status(&exchange(&s,&client,&code,&verifier)),400);
        assert!(s.auth.lock().unwrap().tokens.is_empty());
        assert!(control.authorizations().is_empty());
    }
    #[test]
    fn actual_http_async_scope_preparation_bounded_revocable_and_no_private_hydration(){
        use litshop_core::{Library,Metadata};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();let root=td.path().join("library");
        let mut library=Library::open(&root).unwrap();
        let allowed=library.create_with_metadata("Allowed actual scope",Metadata{collections:vec!["Allowed native".into()],..Default::default()}).unwrap();
        let private=library.create_with_metadata("Private actual scope",Metadata{collections:vec!["Private native".into()],..Default::default()}).unwrap();
        // Corrupt only unrelated owned fixture pack, not the units directory
        // generation marker. Exact new approval must never hydrate it.
        let private_path=root.join("units").join(&private).join("unit.meta");
        let old_private=std::fs::read(&private_path).unwrap();std::fs::write(&private_path,b"private fixture authority withheld").unwrap();
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (entered_tx,entered_rx)=mpsc::sync_channel(2);
        let (resume_tx,resume_rx)=mpsc::sync_channel(2);
        let resume_rx=Arc::new(Mutex::new(resume_rx));
        let hook_calls=Arc::new(AtomicUsize::new(0));let calls=hook_calls.clone();
        let approvals=Arc::new(AtomicUsize::new(0));let approved_calls=approvals.clone();
        let mut state=make_state(&root,addr,Arc::new(move|req|{
            assert_eq!(req.approved_items,1);assert_eq!(req.collections,vec!["Allowed native"]);
            assert_eq!(req.expires_in,PENDING_TTL.as_secs());
            approved_calls.fetch_add(1,Ordering::AcqRel);true
        })).unwrap();
        let hook=Arc::new(move||{
            if calls.fetch_add(1,Ordering::AcqRel)<2{
                entered_tx.send(()).unwrap();
                resume_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
            }
        });
        Arc::get_mut(&mut state).unwrap().preparation_hook=Some(hook);
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),&root,&state.origin).unwrap()).unwrap();
        let control=McpControl{state:state.clone()};
        let server=tiny_http::Server::http(addr).unwrap();let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let stop_server=stop.clone();let inner=state.clone();let runner=thread::spawn(move||run_server(inner,server,stop_server));
        let origin=format!("http://{addr}");let resource=format!("{origin}/mcp");let redirect_uri="http://127.0.0.1:38444/callback";
        let (status,_,reply,_)=bench_http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Owned scope preparation fixture","redirect_uris":[redirect_uri],"application_type":"native","token_endpoint_auth_method":"none","grant_types":["authorization_code"]}).to_string());
        assert_eq!(status,201);let reply:Value=serde_json::from_slice(&reply).unwrap();let client=reply["client_id"].as_str().unwrap();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed native"));
        let request=||{
            let verifier=secret();let ch=challenge(&verifier);
            let query=bench_encode(&[("client_id",client),("redirect_uri",redirect_uri),("response_type","code"),("state","owned-prepare"),("resource",&resource),("scope",&scope),("code_challenge_method","S256"),("code_challenge",&ch)]);
            bench_http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"")
        };
        let mut paths=Vec::new();
        for _ in 0..2{
            // Hook is still blocked after actual HTTP response. If scope IO
            // were synchronous, this request could not complete.
            let (status,headers,_,_)=request();assert_eq!(status,302);
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let pending=Url::parse(&headers["location"]).unwrap();
            let path=format!("{}?{}",pending.path(),pending.query().unwrap());
            let (status,_,body,_)=bench_http(addr,"GET",&path,&[],"");assert_eq!(status,200);
            let page=String::from_utf8(body).unwrap();assert!(!page.contains("Allowed native")&&!page.contains(&allowed)&&!page.contains(&private));
            paths.push(path);
        }
        let progress=control.scope_preparations();assert_eq!(progress.len(),2);
        assert!(progress.iter().all(|p|p.verified_candidates==0&&p.total_candidates.is_none()));
        assert_eq!(request().0,429,"third expensive preparation must deny bounded admission");
        // Exact native management cancel does not remove the client or
        // revoke unrelated preparing requests/grants.
        let first=state.auth.lock().unwrap().pending.iter().find(|(id,_)|paths[0].ends_with(id.as_str())).map(|(id,_)|hex(&hash(id))).unwrap();
        assert!(progress.iter().any(|p|p.preparation_id==first));
        control.cancel_scope_preparation(&first).unwrap();
        assert!(control.cancel_scope_preparation(&first).is_err());
        assert_eq!(control.scope_preparations().len(),1);
        assert!(control.registered_clients().iter().any(|c|c.client_id==client));
        let (status,h,_,_)=bench_http(addr,"GET",&paths[0],&[],"");assert_eq!(status,302);
        let callback=Url::parse(&h["location"]).unwrap();
        assert!(callback.query_pairs().any(|(k,v)|k=="error"&&v=="access_denied"));
        assert_eq!(bench_http(addr,"GET",&paths[1],&[],"").0,200);
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="native_cancel_scope_prepare"&&a.outcome=="deny"));
        control.revoke_all().unwrap();
        resume_tx.send(()).unwrap();resume_tx.send(()).unwrap();
        let until=Instant::now()+Duration::from_secs(3);
        while state.active_approvals.load(Ordering::Acquire)>0{assert!(Instant::now()<until);thread::sleep(Duration::from_millis(10));}
        assert_eq!(state.active_preparations.load(Ordering::Acquire),0);
        assert!(control.scope_preparations().is_empty());
        for path in paths{assert_eq!(bench_http(addr,"GET",&path,&[],"").0,400);}
        assert_eq!(approvals.load(Ordering::Acquire),0,"revoked preparation must not launch stale consent");
        assert!(state.auth.lock().unwrap().codes.is_empty());
        // A fresh actual DCR/PKCE grant uses the now-unblocked worker; the
        // unrelated pack remains unreadable through both scope preparation
        // and late result verification.
        let (bearer,session)=bench_http_oauth_scope(addr,&scope);
        assert_eq!(approvals.load(Ordering::Acquire),1);
        let (items,_)=bench_http_search(addr,&bearer,&session,"actual scope",401);
        assert_eq!(items,vec![(allowed.clone(),"Allowed actual scope".into())]);
        // Invalidate only the disposable projection: new scoped prep must
        // not reconstruct native manifests or show a misleading zero-count
        // success. Generic temporary-unavailable callback, no native prompt.
        let db=rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
        db.execute("UPDATE public_metadata_items SET collections_json='[]' WHERE unit_id=?",[&allowed]).unwrap();drop(db);
        let (status,headers,_,_)=request();assert_eq!(status,302);
        let pending=Url::parse(&headers["location"]).unwrap();let path=format!("{}?{}",pending.path(),pending.query().unwrap());
        let until=Instant::now()+Duration::from_secs(5);
        let denied=loop{
            assert!(Instant::now()<until);let (status,h,_,_)=bench_http(addr,"GET",&path,&[],"");
            if status==302{break Url::parse(&h["location"]).unwrap();}
            assert_eq!(status,200);thread::sleep(Duration::from_millis(20));
        };
        assert!(denied.query_pairs().any(|(k,v)|k=="error"&&v=="temporarily_unavailable"));
        assert!(denied.query_pairs().all(|(k,_)|k!="code"));
        assert_eq!(approvals.load(Ordering::Acquire),1);
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="scope_prepare"&&a.outcome=="unavailable"));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
        std::fs::write(private_path,old_private).unwrap();
    }

    #[test]
    fn denial_and_bad_verifier_never_issue_token() {
        let s = setup(false);
        let c = reg(&s);
        let p = auth(&s, &c, &secret());
        let callback = wait_decision(&s, &p);
        assert!(callback
            .query_pairs()
            .any(|(k, v)| k == "error" && v == "access_denied"));
        assert!(s.auth.lock().unwrap().codes.is_empty());
        let s = setup(true);
        let c = reg(&s);
        let v = secret();
        let p = auth(&s, &c, &v);
        let code = wait_decision(&s, &p)
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();
        assert_eq!(status(&exchange(&s, &c, &code, &secret())), 400);
        assert!(s.auth.lock().unwrap().tokens.is_empty());
    }
    #[test]
    fn native_scope_details_stable_rename_empty_and_deleted_fail_closed(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();let mut lib=Library::open(td.path()).unwrap();
        let parent=lib.create_collection(lib.organization().unwrap().revision,"Parent",None).unwrap();
        let child=lib.create_collection(lib.organization().unwrap().revision,"Before",Some(&parent)).unwrap();
        let empty=lib.create_collection(lib.organization().unwrap().revision,"Empty",None).unwrap();
        let key=litshop_core::collection_membership_key(&child).unwrap();
        let id=lib.create("Approved native item").unwrap();
        let private=lib.create("Private native item").unwrap();
        lib.set_collection_membership(&id,lib.load(&id).unwrap().revision,&child,true).unwrap();
        let(request_tx,request_rx)=std::sync::mpsc::sync_channel(1);
        let state=make_state(lib.root(),"127.0.0.1:34534".parse().unwrap(),Arc::new(move |r|{request_tx.send(r).is_ok()})).unwrap();
        let client=reg(&state);let verifier=secret();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode(key.as_bytes()));
        let r=authorize(&state,BTreeMap::from([
            ("client_id".into(),client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),
            ("response_type".into(),"code".into()),("state".into(),"opaque-state".into()),
            ("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),
            ("resource".into(),state.resource.clone()),("scope".into(),scope.clone()),
        ]));
        assert_eq!(status(&r),302);
        let pending=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let approval=request_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(approval.scope,scope);assert_eq!(approval.approved_items,1);
        assert_eq!(approval.collections,vec![key.clone()]);
        assert_eq!(approval.collection_details[0].native_id.as_deref(),Some(child.as_str()));
        assert_eq!(approval.collection_details[0].display_path.as_deref(),Some("Parent/Before"));
        assert_eq!(approval.collection_details[0].status,"active");
        let callback=wait_decision(&state,&pending);let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));let bearer=token["access_token"].as_str().unwrap();
        let grant=state.auth.lock().unwrap().tokens[&hash(bearer)].clone();
        let copied=grant.clone();assert!(Arc::ptr_eq(&grant.cap,&copied.cap),"immutable snapshot must share, not deep copy");
        assert!(item(&state,&grant.cap,&id).is_ok());assert!(item(&state,&grant.cap,&private).is_err());
        let all=list_collections(&state,&Capability::library()).unwrap();
        assert!(all["collection_details"].as_array().unwrap().iter().any(|d|d["native_id"]==empty&&d["display_path"]=="Empty"));
        lib.rename_collection(lib.organization().unwrap().revision,&child,"After").unwrap();
        let control=McpControl{state:state.clone()};
        let summary=control.authorizations();
        assert_eq!(summary[0].scope,scope);
        assert_eq!(summary[0].collection_details[0].display_path.as_deref(),Some("Parent/After"));
        let newcomer=lib.create("After consent").unwrap();
        lib.set_collection_membership(&newcomer,lib.load(&newcomer).unwrap().revision,&child,true).unwrap();
        let results=search(&state,&grant.cap,"").unwrap();
        assert_eq!(results["items"].as_array().unwrap().len(),1);
        assert_eq!(results["items"][0]["id"],id);
        assert!(item(&state,&grant.cap,&newcomer).is_err());
        lib.delete_collection(lib.organization().unwrap().revision,&child).unwrap();
        // Core preserves portable membership/history when a definition is deleted.
        assert!(lib.load(&id).unwrap().metadata.collections.contains(&key));
        assert!(item(&state,&grant.cap,&id).is_err());
        assert!(search(&state,&grant.cap,"").unwrap()["items"].as_array().unwrap().is_empty());
        assert!(list_collections(&state,&grant.cap).unwrap()["collections"].as_array().unwrap().is_empty());
        assert_eq!(control.authorizations()[0].collection_details[0].status,"missing_or_deleted");
        control.revoke_family(&grant.grant_id).unwrap();
        assert!(!state.auth.lock().unwrap().tokens.contains_key(&hash(bearer)));
    }

    // Component benchmark only: do not present immutable snapshot clone
    // speed as end-to-end HTTP/Zotero performance.
    #[test]
    #[ignore]
    fn profile_immutable_scope_snapshot_clone_100k(){
        use std::hint::black_box;
        let cap=Capability{library:false,collections:vec!["Synthetic".into()],approved_ids:(0..100000).map(|n|format!("synthetic-unit-{n:06}")).collect(),offline:false,attachment_read:false,writes:BTreeSet::new()};
        let shared=Arc::new(cap.clone());
        let mut old=Vec::new();let mut new=Vec::new();
        for _ in 0..30 {
            let t=Instant::now();let copy=black_box(cap.clone());old.push(t.elapsed().as_nanos());
            assert!(copy.approved_ids.contains("synthetic-unit-099999"));drop(copy);
            let t=Instant::now();let copy=black_box(shared.clone());new.push(t.elapsed().as_nanos());
            assert!(Arc::ptr_eq(&copy,&shared)&&copy.approved_ids.contains("synthetic-unit-099999"));drop(copy);
        }
        let median=|v:&Vec<u128>|{let mut s=v.clone();s.sort_unstable();s[s.len()/2]};
        println!("MCP_SCOPE_CLONE_PROFILE {}",json!({"approved_ids":100000,"iterations":30,"boundary":"clone component only; legacy owned BTreeSet vs immutable Arc, no HTTP or scope widening","legacy_ns":old,"shared_ns":new,"legacy_median_ns":median(&old),"shared_median_ns":median(&new)}));
    }

    #[test]
    fn bounded_search_over_multiple_pages_preserves_scope_and_order() {
        use litshop_core::{Library, Metadata};
        let td = tempfile::tempdir().unwrap();
        let mut lib = Library::open(td.path()).unwrap();
        for n in 0..105 {
            lib.create(&format!("Broad research A {n:03}")).unwrap();
        }
        let mut approved_ids = BTreeSet::new();
        let mut allowed = Vec::new();
        for n in 0..104 {
            let id = lib.create(&format!("Broad research Z {n:03}")).unwrap();
            let mut metadata = Metadata::default();
            metadata.collections = vec!["Approved".into()];
            lib.set_metadata(&id, metadata).unwrap();
            approved_ids.insert(id.clone());
            allowed.push(id);
        }
        // A once-approved item left the collection; a new item moved in.
        let mut outside = Metadata::default();
        outside.collections = vec!["Outside".into()];
        lib.set_metadata(&allowed[0], outside).unwrap();
        let newcomer = lib.create("Broad research B newcomer").unwrap();
        let mut inside = Metadata::default();
        inside.collections = vec!["Approved".into()];
        lib.set_metadata(&newcomer, inside).unwrap();
        let server = make_state(td.path(), "127.0.0.1:34534".parse().unwrap(), Arc::new(|_| false)).unwrap();
        let scope = Capability {
            library: false,
            collections: vec!["Approved".into()],
            approved_ids,
            offline: false,
            attachment_read: false,
            writes: BTreeSet::new(),
        };
        for query in ["", "Broad research"] {
            let expected = lib.search(query).unwrap().into_iter().take(100)
                .map(|i| i.id).collect::<Vec<_>>();
            let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"search_library","arguments":{"query":query}}});
            let ids = |cap: &Capability| -> Vec<String> {
                let response = data(rpc_authorized(&server, cap, call.clone(), false, None,None,&mut ScopeRelease::default()));
                assert_eq!(response["result"]["isError"], false);
                let payload: Value = serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
                payload["items"].as_array().unwrap().iter().map(|i| i["id"].as_str().unwrap().to_owned()).collect()
            };
            assert_eq!(ids(&Capability::library()), expected);
            assert_eq!(ids(&scope), allowed[1..101]);
            let mut small_scope = scope.clone();
            small_scope.approved_ids = BTreeSet::from([allowed[0].clone(), allowed[103].clone()]);
            assert_eq!(ids(&small_scope), vec![allowed[103].clone()]);
        }
    }
    #[test]
    fn read_only_tools_while_library_writer_is_open() {
        use litshop_core::Library;
        let td = tempfile::tempdir().unwrap();
        let mut lib = Library::open(td.path()).unwrap();
        let id = lib.create("A searchable title").unwrap();
        lib.add_note(&id, "special evidence phrase").unwrap();
        let server = make_state(
            td.path(),
            "127.0.0.1:34534".parse().unwrap(),
            Arc::new(|_| false),
        )
        .unwrap();
        let search_result = data(rpc(
            &server,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"special evidence"}}}),
        ));
        assert_eq!(search_result["result"]["isError"], false);
        let payload: Value = serde_json::from_str(
            search_result["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(payload["items"][0]["id"], id);
        let get_result = data(rpc(
            &server,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_item","arguments":{"id":id}}}),
        ));
        let payload: Value =
            serde_json::from_str(get_result["result"]["content"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(payload["notes"][0]["text"], "special evidence phrase");
        assert!(payload["notes"][0].get("relative_path").is_none());
        assert_eq!(
            data(rpc(
                &server,
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"delete_item","arguments":{"id":id}}})
            ))["error"]["code"],
            -32602
        );
    }
    #[test]
    fn actual_http_whole_library_get_denies_dirty_remote_release_but_native_read_survives(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();let root=td.path().join("library");
        let mut library=Library::open(&root).unwrap();
        let id=library.create("Owned native recovery remains readable").unwrap();
        let (state,addr,stop,runner)=bench_group_server(&root,&td.path().join("auth"),false,false,false);
        let _guard=BenchStop(stop.clone());let (bearer,session)=bench_http_oauth(addr);
        let auth=format!("Bearer {bearer}");
        let call=||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("Mcp-Session-Id",&session),("MCP-Protocol-Version",MCP_VERSION)],&json!({"jsonrpc":"2.0","id":800,"method":"tools/call","params":{"name":"get_item","arguments":{"id":id}}}).to_string());
        let (status,_,body,_)=call();assert_eq!(status,200);assert!(String::from_utf8_lossy(&body).contains("Owned native recovery remains readable"));
        let db=rusqlite::Connection::open(root.join("library.sqlite")).unwrap();
        db.execute("UPDATE public_metadata_items SET fields_json='[]' WHERE unit_id=?",[&id]).unwrap();drop(db);
        // Local direct authority is still readable independently; remote
        // release requires the committed scope witness and exposes no data.
        assert_eq!(LibraryReader::open(&root).unwrap().load(&id).unwrap().title,"Owned native recovery remains readable");
        let (status,_,body,_)=call();assert_eq!(status,403);
        assert!(!String::from_utf8_lossy(&body).contains("Owned native recovery remains readable"));
        let control=McpControl{state};assert!(control.audit(100).unwrap().iter().any(|a|a.event=="get_item"&&a.outcome=="release_scope_denied"));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn missing_coverage_projection_does_not_rebuild_library_or_hide_metadata(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();
        let root=td.path().join("library");
        let mut library=Library::open(&root).unwrap();
        let mut meta=litshop_core::Metadata::default();meta.collections=vec!["Allowed scope".into()];
        let id=library.create_with_metadata("Portable metadata still readable",meta).unwrap();
        let file=td.path().join("portable-source.txt");std::fs::write(&file,"native private source bytes").unwrap();
        library.add_attachment(&id,&file).unwrap();drop(library);
        let db=root.join("library.sqlite");
        assert!(db.is_file());std::fs::remove_file(&db).unwrap();
        let state=make_state(&root,"127.0.0.1:34534".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let data=item(&state,&Capability::library(),&id).unwrap();
        assert_eq!(data["title"],"Portable metadata still readable");
        assert_eq!(data["source_coverage"]["status"],"unavailable");
        assert!(data["source_coverage"]["expected_source_coverage_complete"].is_null());
        assert!(data["attachments"][0]["source_coverage"].is_null());
        assert!(!db.exists(),"MCP item read unexpectedly rebuilt derived projection");
        assert!(!data.to_string().contains("native private source bytes"));
        let cap=Capability{library:false,collections:vec!["Allowed scope".into()],approved_ids:BTreeSet::from([id]),offline:false,attachment_read:false,writes:BTreeSet::new()};
        assert!(search(&state,&cap,"Portable").is_err());
        assert!(!db.exists(),"scoped search rebuilt a missing private-library projection");
    }
    // Exercise the actual HTTP server/redirect/PKCE/tool endpoint, not merely
    // the internal functions. No remote network is involved.
    #[test]
    fn http_loopback_oauth_mcp_roundtrip() {
        use litshop_core::Library;
        use std::net::{TcpListener, TcpStream};
        use std::sync::mpsc;
        let td = tempfile::tempdir().unwrap();
        let mut library = Library::open(td.path().join("library")).unwrap();
        let id = library.create("Round-trip research").unwrap();
        let mut metadata = litshop_core::Metadata::default();
        metadata.collections = vec!["Approved papers".into(), "Other private collection".into()];
        metadata.url=Some("https://example.invalid/article?%64ata-X-Amz-Signature=synthetic-secret#ref".into());
        library.set_metadata(&id, metadata).unwrap();
        let private = library.create("Unapproved private research").unwrap();
        let owned_path=td.path().join("owned-source.txt");
        let private_path=td.path().join("hidden-private-source.txt");
        let media_path=td.path().join("owned-video.mp4");
        std::fs::write(&owned_path,"Exact owned source text").unwrap();
        std::fs::write(&private_path,"Hidden private source text").unwrap();
        std::fs::write(&media_path,b"synthetic media bytes without transcript").unwrap();
        library.add_attachment(&id,&owned_path).unwrap();
        library.add_attachment(&id,&media_path).unwrap();
        library.add_attachment(&private,&private_path).unwrap();
        let indexed=library.source_coverage(&id).unwrap();
        let current=library.load(&id).unwrap();
        assert!(exact_item_coverage(&current,indexed.clone()).is_some());
        let mut stale=indexed;stale[0].unit_revision=0;
        assert!(exact_item_coverage(&current,stale).is_none());
        assert!(public_item_url("https://example.invalid/article?q=paper&key=ordinary#ref"));
        assert!(!public_item_url("https://example.invalid/article#%61ccess_token=synthetic-secret"));

        let scope = format!(
            "{COLLECTION_PREFIX}{} offline_access",
            URL_SAFE_NO_PAD.encode("Approved papers")
        );
        library
            .add_note(&id, "Native approval integration")
            .unwrap();
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap();
        drop(probe);
        let origin = format!("http://{addr}");
        let resource = format!("{origin}/mcp");
        let (request_tx, request_rx) = mpsc::sync_channel::<ApprovalRequest>(1);
        let (approve_tx, approve_rx) = mpsc::sync_channel::<bool>(1);
        let approve_rx = Arc::new(Mutex::new(approve_rx));
        let stop = Arc::new(AtomicBool::new(false));
        struct Stop(Arc<AtomicBool>);
        impl Drop for Stop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let guard = Stop(stop.clone());
        let path = library.root().to_owned();
        let store = td.path().join("auth");
        let store_for_verify = store.clone();
        let runner = thread::spawn(move || {
            serve_with_store(&path, addr, stop, &store, move |r| {
                if request_tx.send(r).is_err() {
                    return false;
                }
                approve_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap_or(false)
            })
        });
        fn http(
            addr: SocketAddr,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &str,
        ) -> (u16, HashMap<String, String>, String) {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut conn = loop {
                match TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
                    Ok(c) => break c,
                    Err(e) if Instant::now() < deadline => {
                        let _ = e;
                        thread::sleep(Duration::from_millis(20))
                    }
                    Err(e) => panic!("HTTP loopback connection: {e}"),
                }
            };
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            conn.set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            write!(conn,"{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",body.len()).unwrap();
            for (k, v) in headers {
                write!(conn, "{k}: {v}\r\n").unwrap();
            }
            write!(conn, "\r\n{body}").unwrap();
            conn.flush().unwrap();
            let mut text = String::new();
            conn.read_to_string(&mut text).unwrap();
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            let mut lines = head.lines();
            let status = lines
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            let headers = lines
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                .collect();
            (status, headers, body.to_owned())
        }
        fn encode(pairs: &[(&str, &str)]) -> String {
            let mut enc = url::form_urlencoded::Serializer::new(String::new());
            enc.extend_pairs(pairs.iter().copied());
            enc.finish()
        }
        let rpc = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let (status, headers, _) = http(
            addr,
            "POST",
            "/mcp",
            &[("Content-Type", "application/json")],
            rpc,
        );
        assert_eq!(status, 401);
        assert!(headers["www-authenticate"].contains("resource_metadata"));
        assert_eq!(
            http(
                addr,
                "GET",
                "/.well-known/oauth-authorization-server",
                &[("Origin", "https://untrusted.example")],
                ""
            )
            .0,
            403
        );
        let redirect_uri = "http://127.0.0.1:38444/callback";
        let (status,_,response)=http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Native roundtrip","redirect_uris":[redirect_uri],"token_endpoint_auth_method":"none","application_type":"native","grant_types":["authorization_code","refresh_token"]}).to_string());
        assert_eq!(status, 201);
        let registration: Value = serde_json::from_str(&response).unwrap();
        let client = registration["client_id"].as_str().unwrap();
        let verifier = secret();
        let pkce = challenge(&verifier);
        let query = encode(&[
            ("client_id", client),
            ("redirect_uri", redirect_uri),
            ("response_type", "code"),
            ("state", "state-test"),
            ("resource", &resource),
            ("scope", &scope),
            ("code_challenge_method", "S256"),
            ("code_challenge", &pkce),
        ]);
        let (status, headers, _) = http(addr, "GET", &format!("/oauth/authorize?{query}"), &[], "");
        assert_eq!(status, 302);
        let pending = Url::parse(&headers["location"]).unwrap();
        let pending_path = format!("{}?{}", pending.path(), pending.query().unwrap());
        let approval = request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(approval.client_id, client);
        assert_eq!(approval.scope, scope);
        assert_eq!(approval.collections, ["Approved papers"]);
        assert_eq!(approval.approved_items, 1);
        assert!(approval.refresh_allowed);
        assert_eq!(http(addr, "GET", &pending_path, &[], "").0, 200);
        approve_tx.send(true).unwrap();
        let approval_deadline = Instant::now() + Duration::from_secs(3);
        let callback = loop {
            assert!(
                Instant::now() < approval_deadline,
                "timed out waiting for native confirmation"
            );
            let (status, headers, _) = http(addr, "GET", &pending_path, &[], "");
            if status == 302 {
                break Url::parse(&headers["location"]).unwrap();
            }
            assert_eq!(status, 200);
            thread::sleep(Duration::from_millis(20));
        };
        assert!(callback
            .query_pairs()
            .any(|(k, v)| k == "iss" && v == origin));
        let code = callback
            .query_pairs()
            .find(|(k, _)| k == "code")
            .unwrap()
            .1
            .into_owned();
        let form = encode(&[
            ("client_id", client),
            ("redirect_uri", redirect_uri),
            ("resource", &resource),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &verifier),
        ]);
        let (status, _, response) = http(
            addr,
            "POST",
            "/oauth/token",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &form,
        );
        assert_eq!(status, 200);
        let first: Value = serde_json::from_str(&response).unwrap();
        let bearer = first["access_token"].as_str().unwrap().to_owned();
        let refresh = first["refresh_token"].as_str().unwrap().to_owned();
        let auth = format!("Bearer {bearer}");
        let (status,_,response)=http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_item","arguments":{"id":id}}}).to_string());
        assert_eq!(status, 200);
        assert!(response.contains("Native approval integration"));
        assert!(!response.contains("Other private collection"));
        let wire:Value=serde_json::from_str(&response).unwrap();
        let payload:Value=serde_json::from_str(wire["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(payload["metadata"]["url"].is_null());
        assert_eq!(payload["source_coverage"]["status"],"available");
        assert_eq!(payload["source_coverage"]["expected_sources"],1);
        assert_eq!(payload["source_coverage"]["expected_source_coverage_complete"],true);
        let attachments=payload["attachments"].as_array().unwrap();assert_eq!(attachments.len(),2);
        let text=attachments.iter().find(|a|a["file_name"]=="owned-source.txt").unwrap();
        assert_eq!(text["source_coverage"]["kind"],"plain_text");
        assert_eq!(text["source_coverage"]["state"],"complete");
        assert_eq!(text["source_coverage"]["verified_source"],true);
        assert_eq!(text["source_coverage"]["plaintext_progress"],json!({"indexed_bytes":"Exact owned source text".len(),"total_bytes":"Exact owned source text".len()}));
        assert!(text["source_coverage"].get("ranges").is_none());
        assert!(text["source_coverage"].get("detail").is_none());
        assert!(text["source_coverage"].get("attachment_sha256").is_none());
        let media=attachments.iter().find(|a|a["file_name"]=="owned-video.mp4").unwrap();
        assert_eq!(media["source_coverage"]["expected_fulltext"],false);
        assert_ne!(media["source_coverage"]["state"],"complete");
        assert!(!response.contains("synthetic-secret")&&!response.contains("hidden-private-source")&&!response.contains("Exact owned source text"));

        let (_,_,denied)=http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_item","arguments":{"id":private}}}).to_string());
        assert_eq!(
            serde_json::from_str::<Value>(&denied).unwrap()["result"]["isError"],
            true
        );
        assert!(!denied.contains("hidden-private-source")&&!denied.contains("Hidden private source text"));
        // Adding another item to an approved path after consent cannot silently
        // widen a grant when the native data model lacks stable collection IDs.
        let new_id = library.create("Added after consent").unwrap();
        let mut metadata = litshop_core::Metadata::default();
        metadata.collections = vec!["Approved papers".into()];
        library.set_metadata(&new_id, metadata).unwrap();
        let (_,_,search)=http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_library","arguments":{"query":""}}}).to_string());
        assert!(search.contains("Round-trip research"));
        assert!(!search.contains("Unapproved private research"));
        assert!(!search.contains("Added after consent"));
        let discovery=json!({"jsonrpc":"2.0","id":4,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}}}}).to_string();
        let modern_headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
            ("MCP-Protocol-Version", MODERN_VERSION),
            ("Mcp-Method", "server/discover"),
        ];
        let (status, _, discover) = http(addr, "POST", "/mcp", &modern_headers, &discovery);
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&discover).unwrap()["result"]["resultType"],
            "complete"
        );
        let discovery_reply:Value=serde_json::from_str(&discover).unwrap();
        assert_eq!(discovery_reply["result"]["capabilities"]["prompts"]["listChanged"],false);
        let modern_prompt = |method:&str, name:Option<&str>, params:Value| {
            let mut params=params.as_object().unwrap().clone();
            params.insert("_meta".into(),json!({"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}}));
            let mut headers=vec![("Authorization",auth.as_str()),("Content-Type","application/json"),
                ("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MODERN_VERSION),("Mcp-Method",method)];
            if let Some(name)=name {headers.push(("Mcp-Name",name));}
            let wire=json!({"jsonrpc":"2.0","id":401,"method":method,"params":params}).to_string();
            let (status,_,response)=http(addr,"POST","/mcp",&headers,&wire);
            (status,serde_json::from_str::<Value>(&response).unwrap())
        };
        let unauth_prompt=json!({"jsonrpc":"2.0","id":400,"method":"prompts/list"}).to_string();
        assert_eq!(http(addr,"POST","/mcp",&[("Content-Type","application/json")],&unauth_prompt).0,401);
        let (status,modern_tools)=modern_prompt("tools/list",None,json!({}));
        assert_eq!(status,200);
        assert_eq!(modern_tools["result"]["resultType"],"complete");
        assert_eq!(modern_tools["result"]["ttlMs"],0);
        assert_eq!(modern_tools["result"]["cacheScope"],"private");
        assert!(modern_tools["result"]["tools"].as_array().unwrap().iter().any(|t|t["name"]=="search_library"));
        let (status,modern_catalog)=modern_prompt("prompts/list",None,json!({}));
        assert_eq!(status,200);
        assert_eq!(modern_catalog["result"]["resultType"],"complete");
        assert_eq!(modern_catalog["result"]["ttlMs"],0);
        assert_eq!(modern_catalog["result"]["cacheScope"],"private");
        assert!(modern_catalog["result"].get("nextCursor").is_none());
        let prompts=modern_catalog["result"]["prompts"].as_array().unwrap();
        assert!(prompts.len()>=11);
        assert!(prompts.iter().any(|p|p["name"]=="research_question"));
        assert!(prompts.iter().any(|p|p["name"]=="research_reproduction_plan"&&p["title"]=="Reproduce / 复现"));
        let prompt_name="research_reproduction_plan";
        let prompt_args=json!({"topic":"OWNED-PROMPT-SENTINEL","language":"zh-CN"});
        let (status,prompt_reply)=modern_prompt("prompts/get",Some(prompt_name),json!({"name":prompt_name,"arguments":prompt_args}));
        assert_eq!(status,200);
        assert_eq!(prompt_reply["result"]["resultType"],"complete");
        assert_eq!(prompt_reply["result"]["messages"][0]["role"],"user");
        assert_eq!(prompt_reply["result"]["messages"][0]["content"]["type"],"text");
        let rendered=prompt_reply["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(rendered.contains("OWNED-PROMPT-SENTINEL"));
        assert!(rendered.contains("仅拟定复现计划") && rendered.contains("MXC 沙箱不可用") && rendered.contains("草案不是创建或更新调度任务"));
        assert!(!rendered.contains("hidden-private-source") && !rendered.contains("Unapproved private research"));
        assert_eq!(modern_prompt("prompts/get",Some("wrong"),json!({"name":prompt_name,"arguments":prompt_args})).1["error"]["code"],-32020);
        for (method,name,payload) in [
            ("prompts/list",None,json!({"cursor":"unknown"})),
            ("prompts/get",Some("unknown"),json!({"name":"unknown","arguments":prompt_args})),
            ("prompts/get",Some(prompt_name),json!({"name":prompt_name})),
            ("prompts/get",Some(prompt_name),json!({"name":prompt_name,"arguments":{"topic":123}})),
            ("prompts/get",Some(prompt_name),json!({"name":prompt_name,"arguments":{"topic":"OWNED-PROMPT-SENTINEL","extra":"NEVER-ECHO-SECRET"}})),
        ] {
            let (status,value)=modern_prompt(method,name,payload);
            assert_eq!(status,400);
            assert_eq!(value["error"]["code"],-32602);
            assert!(!value.to_string().contains("NEVER-ECHO-SECRET"));
        }
        let wrong_headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
            ("MCP-Protocol-Version", MODERN_VERSION),
            ("Mcp-Method", "tools/list"),
        ];
        let (status, _, error) = http(addr, "POST", "/mcp", &wrong_headers, &discovery);
        assert_eq!(status, 400);
        assert_eq!(
            serde_json::from_str::<Value>(&error).unwrap()["error"]["code"],
            -32020
        );
        let legacy_init=json!({"jsonrpc":"2.0","id":5,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Test","version":"1"}}}).to_string();
        let legacy_headers = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2025-11-25"),
        ];
        let (status, session_headers, _) =
            http(addr, "POST", "/mcp", &legacy_headers, &legacy_init);
        assert_eq!(status, 200);
        let session_id = &session_headers["mcp-session-id"];
        assert_eq!(http(addr, "POST", "/mcp", &legacy_headers, rpc).0, 400);
        let bound = [
            ("Authorization", auth.as_str()),
            ("Content-Type", "application/json"),
            ("MCP-Protocol-Version", "2025-11-25"),
            ("Mcp-Session-Id", session_id.as_str()),
        ];
        assert_eq!(http(addr, "POST", "/mcp", &bound, rpc).0, 200);
        let (status,_,legacy_catalog)=http(addr,"POST","/mcp",&bound,&unauth_prompt);
        assert_eq!(status,200);
        let legacy_catalog:Value=serde_json::from_str(&legacy_catalog).unwrap();
        assert_eq!(legacy_catalog["result"]["prompts"],modern_catalog["result"]["prompts"]);
        assert!(legacy_catalog["result"].get("resultType").is_none());
        let legacy_get=json!({"jsonrpc":"2.0","id":402,"method":"prompts/get","params":{"name":prompt_name,"arguments":prompt_args}}).to_string();
        let (status,_,legacy_reply)=http(addr,"POST","/mcp",&bound,&legacy_get);
        assert_eq!(status,200);
        let legacy_reply:Value=serde_json::from_str(&legacy_reply).unwrap();
        assert_eq!(legacy_reply["result"]["messages"],prompt_reply["result"]["messages"]);
        // The new explicit choice does not change an existing prompt or its
        // legacy/modern wire result.
        let old_name="research_question";
        let old_args=json!({"topic":"OWNED-OLD-PROMPT-SENTINEL","language":"en"});
        let (old_status,old_modern)=modern_prompt("prompts/get",Some(old_name),json!({"name":old_name,"arguments":old_args}));
        assert_eq!(old_status,200);
        let old_wire=json!({"jsonrpc":"2.0","id":404,"method":"prompts/get","params":{"name":old_name,"arguments":old_args}}).to_string();
        let (status,_,old_legacy)=http(addr,"POST","/mcp",&bound,&old_wire);
        assert_eq!(status,200);
        let old_legacy:Value=serde_json::from_str(&old_legacy).unwrap();
        assert_eq!(old_legacy["result"]["messages"],old_modern["result"]["messages"]);
        let old_text=old_legacy["result"]["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(old_text.contains("OWNED-OLD-PROMPT-SENTINEL") && old_text.contains("PICO/PECO"));
        assert!(!old_text.contains("Prepare a reproduction plan only"));
        let invalid_get=json!({"jsonrpc":"2.0","id":403,"method":"prompts/get","params":{"name":"unknown","arguments":prompt_args}}).to_string();
        let (status,_,invalid_reply)=http(addr,"POST","/mcp",&bound,&invalid_get);
        assert_eq!(status,200);
        assert_eq!(serde_json::from_str::<Value>(&invalid_reply).unwrap()["error"]["code"],-32602);
        assert_eq!(http(addr, "DELETE", "/mcp", &bound, "").0, 204);
        assert_eq!(http(addr, "POST", "/mcp", &bound, rpc).0, 404);
        let refresh_form = encode(&[
            ("client_id", client),
            ("resource", &resource),
            ("grant_type", "refresh_token"),
            ("refresh_token", &refresh),
        ]);
        let (status, _, rotated) = http(
            addr,
            "POST",
            "/oauth/token",
            &[("Content-Type", "application/x-www-form-urlencoded")],
            &refresh_form,
        );
        assert_eq!(status, 200);
        let rotated: Value = serde_json::from_str(&rotated).unwrap();
        let new_refresh = rotated["refresh_token"].as_str().unwrap();
        assert_ne!(refresh, new_refresh);
        let new_access = rotated["access_token"].as_str().unwrap();
        let new_auth = format!("Bearer {new_access}");
        // Reusing the spent refresh token revokes all access tokens in the family.
        assert_eq!(
            http(
                addr,
                "POST",
                "/oauth/token",
                &[("Content-Type", "application/x-www-form-urlencoded")],
                &refresh_form
            )
            .0,
            400
        );
        assert_eq!(
            http(
                addr,
                "POST",
                "/mcp",
                &[
                    ("Authorization", &new_auth),
                    ("Content-Type", "application/json")
                ],
                rpc
            )
            .0,
            401
        );
        let revoke = encode(&[("client_id", client), ("token", new_refresh)]);
        assert_eq!(
            http(
                addr,
                "POST",
                "/oauth/revoke",
                &[("Content-Type", "application/x-www-form-urlencoded")],
                &revoke
            )
            .0,
            200
        );
        assert_eq!(
            http(
                addr,
                "POST",
                "/mcp",
                &[
                    ("Authorization", &auth),
                    ("Content-Type", "application/json")
                ],
                rpc
            )
            .0,
            401
        );
        assert_eq!(http(addr,"POST","/mcp",&[("Authorization",&auth),("Content-Type","application/json")],&unauth_prompt).0,401);
        drop(guard);
        runner.join().unwrap().unwrap();
        let disk_store = Store::open(&store_for_verify, library.root(), &origin).unwrap();
        let disk = disk_store.load().unwrap();
        assert!(disk.families.values().all(|f| f.revoked));
        assert!(disk.refresh.contains_key(&hex(&hash(&refresh))));
        assert!(!serde_json::to_string(&disk).unwrap().contains(&refresh));
        assert!(!serde_json::to_string(&disk).unwrap().contains(new_refresh));
        let prompt_audit=disk_store.audits(100).unwrap();
        for method in ["prompts/list","prompts/get"] {
            for outcome in ["request","success","denied_or_error"] {
                assert!(prompt_audit.iter().any(|e|e.event==method&&e.outcome==outcome),"{method} {outcome}");
            }
        }
        let audit_json=serde_json::to_string(&prompt_audit).unwrap();
        assert!(!audit_json.contains("OWNED-PROMPT-SENTINEL")&&!audit_json.contains("NEVER-ECHO-SECRET"));

        assert!(disk_store
            .audits(100)
            .unwrap()
            .iter()
            .any(|a| a.event == "refresh_replay"));
    }
    #[test]
    fn scoped_plaintext_resume_reports_verified_progress_without_continuation_secret(){
        use litshop_core::{Library,Metadata};
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let mut meta=Metadata::default();meta.collections=vec!["Permitted".into()];
        let id=library.create_with_metadata("Plaintext coverage fixture",meta).unwrap();
        let file=td.path().join("resumable.txt");
        let mut bytes=vec![b' ';4*1024*1024+512];bytes[0..5].copy_from_slice(b"start");bytes[4*1024*1024..4*1024*1024+4].copy_from_slice(b"tail");
        std::fs::write(&file,&bytes).unwrap();
        library.add_attachment(&id,&file).unwrap();
        let state=make_state(library.root(),"127.0.0.1:34534".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let cap=parse_capability(library.root(),&format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Permitted"))).unwrap();
        let pending=library.pending_plaintext_indexes().unwrap();assert_eq!(pending.len(),1);
        let p0=item(&state,&cap,&id).unwrap();let initial=&p0["attachments"][0]["source_coverage"];
        assert_eq!(initial["state"],"partial");assert_eq!(initial["has_continuation"],true);
        assert_eq!(initial["plaintext_progress"]["indexed_bytes"],pending[0].next_byte);
        assert_eq!(initial["plaintext_progress"]["total_bytes"],bytes.len());
        assert_eq!(p0["source_coverage"]["expected_source_coverage_complete"],false);
        assert!(initial.get("continuation").is_none()&&initial.get("attachment_sha256").is_none());
        assert!(!p0.to_string().contains(&pending[0].attachment_sha256));
        let progress=library.advance_plaintext_index(&pending[0],1024).unwrap();
        assert!(progress.next.is_none());
        let p1=item(&state,&cap,&id).unwrap();let final_cov=&p1["attachments"][0]["source_coverage"];
        assert_eq!(final_cov["state"],"complete");
        assert_eq!(final_cov["has_continuation"],false);
        assert_eq!(final_cov["plaintext_progress"]["indexed_bytes"],bytes.len());
        assert_eq!(p1["source_coverage"]["expected_source_coverage_complete"],true);
        assert!(final_cov.get("continuation").is_none());
    }

    #[test]
    fn actual_loopback_client_removal_revokes_every_credential_and_frees_registration() {
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let library=litshop_core::Library::open(td.path().join("lib")).unwrap();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let origin=format!("http://{addr}");
        let resource=format!("{origin}/mcp");
        let root=library.root().to_owned();
        let base=td.path().join("auth");
        let base_thread=base.clone();
        let stop=Arc::new(AtomicBool::new(false));
        struct Stop(Arc<AtomicBool>);impl Drop for Stop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let guard=Stop(stop.clone());
        let (control_tx,control_rx)=mpsc::sync_channel(1);
        let (request_tx,request_rx)=mpsc::sync_channel(1);
        let (decide_tx,decide_rx)=mpsc::sync_channel(1);
        let decide_rx=Mutex::new(decide_rx);
        let worker=thread::spawn(move||serve_controlled_with_store(&root,addr,stop,&base_thread,move|request|{
            request_tx.send(request).unwrap();
            decide_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap_or(false)
        },move|control|control_tx.send(control).unwrap()));
        let control=control_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let hjson=[("Content-Type","application/json")];
        let hform=[("Content-Type","application/x-www-form-urlencoded")];
        let redirect_uri="http://127.0.0.1:38444/callback";
        let register_client=|name:&str|{
            let (status,_,body,_)=bench_http(addr,"POST","/oauth/register",&hjson,&json!({"client_name":name,"redirect_uris":[redirect_uri],"grant_types":["authorization_code","refresh_token"]}).to_string());
            assert_eq!(status,201);
            serde_json::from_slice::<Value>(&body).unwrap()["client_id"].as_str().unwrap().to_owned()
        };
        let client=register_client("Owned removable client");
        let other=register_client("Independent client");
        let verifier=secret();let pkce=challenge(&verifier);
        let encode=|pairs:&[(&str,&str)]|{let mut enc=url::form_urlencoded::Serializer::new(String::new());enc.extend_pairs(pairs.iter().copied());enc.finish()};
        let authorize_client=|client:&str|{
            let query=encode(&[("client_id",client),("redirect_uri",redirect_uri),("response_type","code"),("state","owned"),("resource",&resource),("scope","library:read offline_access"),("code_challenge_method","S256"),("code_challenge",&pkce)]);
            bench_http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"")
        };
        let pending=||{
            let (status,headers,_,_)=authorize_client(&client);
            assert_eq!(status,302);
            let url=Url::parse(&headers["location"]).unwrap();
            let approval=request_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            assert_eq!(approval.client_id,client);
            format!("{}?{}",url.path(),url.query().unwrap())
        };
        let approved_code=|path:&str|{
            decide_tx.send(true).unwrap();
            let limit=Instant::now()+Duration::from_secs(5);
            loop{
                let (status,h,_,_)=bench_http(addr,"GET",path,&[],"");
                if status==302{
                    let u=Url::parse(&h["location"]).unwrap();
                    break u.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
                }
                assert_eq!(status,200);assert!(Instant::now()<limit);thread::sleep(Duration::from_millis(10));
            }
        };
        let exchange=|code:&str|{
            let form=encode(&[("grant_type","authorization_code"),("client_id",&client),("resource",&resource),("redirect_uri",redirect_uri),("code",code),("code_verifier",&verifier)]);
            bench_http(addr,"POST","/oauth/token",&hform,&form)
        };
        let code=approved_code(&pending());let (status,_,body,_)=exchange(&code);assert_eq!(status,200);
        let tokens:Value=serde_json::from_slice(&body).unwrap();
        let access=tokens["access_token"].as_str().unwrap();
        let refresh=tokens["refresh_token"].as_str().unwrap();
        let auth=format!("Bearer {access}");
        let headers=[("Authorization",auth.as_str()),("Content-Type","application/json")];
        let rpc=json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string();
        assert_eq!(bench_http(addr,"POST","/mcp",&headers,&rpc).0,200);
        let unexchanged=approved_code(&pending());
        let waiting=pending();
        let rows=control.registered_clients();assert_eq!(rows.len(),2);
        let row=rows.iter().find(|r|r.client_id==client).unwrap();assert_eq!(row.active_authorizations,1);
        assert_eq!(row.redirect_uris,[redirect_uri]);
        let serialized=serde_json::to_string(&rows).unwrap();assert!(!serialized.contains(access)&&!serialized.contains(refresh));
        control.remove_client(&client).unwrap();
        assert!(control.remove_client(&client).is_err());
        decide_tx.send(true).unwrap(); // stale GUI approval cannot restore deleted client
        assert_eq!(bench_http(addr,"GET",&waiting,&[],"").0,400);
        assert_eq!(exchange(&unexchanged).0,400);
        assert_eq!(bench_http(addr,"POST","/mcp",&headers,&rpc).0,401);
        let refresh_form=encode(&[("grant_type","refresh_token"),("client_id",&client),("resource",&resource),("refresh_token",refresh)]);
        assert_eq!(bench_http(addr,"POST","/oauth/token",&hform,&refresh_form).0,400);
        assert_eq!(authorize_client(&client).0,400);
        assert_eq!(control.registered_clients()[0].client_id,other);
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="native_remove_client"&&a.client_id==client));
        drop(guard);worker.join().unwrap().unwrap();drop(control);
        let store=Store::open(&base,library.root(),&origin).unwrap();
        let disk=store.load().unwrap();
        assert!(!disk.clients.contains_key(&client)&&disk.clients.contains_key(&other));
        assert!(disk.families.values().all(|f|f.client_id!=client));
        assert!(!disk.refresh.contains_key(&hex(&hash(refresh))));
        // Independent identity remains; replacement needs new native consent.
    }
    #[test]
    fn actual_http_read_revoked_after_durable_outcome_before_release() {
        use litshop_core::Library;
        use std::io::{Read,Write};
        use std::net::{TcpListener,TcpStream};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        library.create("PRIVATE RELEASE GATE EVIDENCE").unwrap();
        let socket=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=socket.local_addr().unwrap();drop(socket);
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();
            go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();let pending=auth(&state,&client,&verifier);
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)| k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();let state_server=state.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let runner=thread::spawn(move||run_server(state_server,server,stop_server));
        let requester=thread::spawn(move||{
            let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"RELEASE GATE"}}}).to_string();
            let mut socket=TcpStream::connect(addr).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
            write!(socket,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            socket.flush().unwrap();let mut r=String::new();socket.read_to_string(&mut r).unwrap();r
        });
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(control.audit(100).unwrap().iter().any(|e|e.event=="search_library"&&e.outcome=="success"));
        control.revoke_all().unwrap();
        go_tx.send(()).unwrap();
        let response=requester.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 401")||response.starts_with("HTTP/1.0 401"),"{response}");
        assert!(!response.contains("PRIVATE RELEASE GATE EVIDENCE"));
        let events=control.audit(100).unwrap();
        let events=events.iter().filter(|e|e.event=="search_library").map(|e|e.outcome.as_str()).collect::<Vec<_>>();
        assert_eq!(events,vec!["release_denied","success","request"]);
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    /// A successful read may already be serialized and durably audited while
    /// its reviewed device authorization directory is replaced. Exercise the
    /// worker's independent check specifically (listener-side polling is
    /// deliberately not the test's detector).
    #[cfg(unix)]
    #[test]
    fn native_owner_worker_rejects_replaced_store_before_release() {
        use litshop_core::Library;
        use std::net::TcpListener;
        use std::os::unix::fs::{DirBuilderExt,MetadataExt};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        library.create("PRIVATE NATIVE OWNER RELEASE EVIDENCE").unwrap();
        let base=td.path().join("auth");
        let socket=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=socket.local_addr().unwrap();drop(socket);
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&base,library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let identity=std::fs::metadata(&base).unwrap();let expected=(identity.dev(),identity.ino());
        let reviewed_path=base.clone();
        let guard:OwnerServeGuard=Arc::new(move||{
            // Only in this test suppress the listener check, so an accepted
            // request cannot pass because the listener had already stopped.
            // Production supplies the same physical guard to both actors.
            if thread::current().name()==Some("lit-mcp-request"){
                let m=std::fs::symlink_metadata(&reviewed_path)?;
                anyhow::ensure!(m.is_dir()&&(m.dev(),m.ino())==expected,"reviewed auth directory replaced");
            }
            Ok(())
        });
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();
            go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();let pending=auth(&state,&client,&verifier);
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)| k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();let state_server=state.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let runner=thread::spawn(move||run_server_checked(state_server,server,stop_server,Some(guard)));
        let requester=thread::spawn(move||{
            let body=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"NATIVE OWNER RELEASE"}}}).to_string();
            let mut socket=std::net::TcpStream::connect(addr).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
            write!(socket,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            socket.flush().unwrap();let mut r=String::new();let _=socket.read_to_string(&mut r);r
        });
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(control.audit(100).unwrap().iter().any(|e|e.event=="search_library"&&e.outcome=="success"));
        // Replace the actual reviewed directory while its original database
        // connection and the completed response are still held in memory.
        let preserved=td.path().join("preserved-auth");
        std::fs::rename(&base,&preserved).unwrap();
        std::fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        assert!(!state.stopping.load(Ordering::Acquire),"listener did not detect the fault");
        go_tx.send(()).unwrap();
        let response=requester.join().unwrap();
        assert!(!response.contains("PRIVATE NATIVE OWNER RELEASE EVIDENCE"));
        assert!(response.is_empty()||response.starts_with("HTTP/1.1 503")||response.starts_with("HTTP/1.0 503"),"{response}");
        assert!(!control.owner_available());
        assert!(runner.join().unwrap().is_err(),"worker binding loss must stop the listener");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(),0);
        assert!(std::fs::read_dir(&preserved).unwrap().count()>0);
    }

    #[test]
    fn actual_http_prompt_revoked_after_durable_outcome_before_release() {
        use litshop_core::Library;
        use std::io::{Read,Write};
        use std::net::{TcpListener,TcpStream};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        library.create("PRIVATE RELEASE GATE EVIDENCE").unwrap();
        let socket=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=socket.local_addr().unwrap();drop(socket);
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);
        let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();
            go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();let pending=auth(&state,&client,&verifier);
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)| k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();let state_server=state.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let runner=thread::spawn(move||run_server(state_server,server,stop_server));
        let requester=thread::spawn(move||{
            let body=json!({"jsonrpc":"2.0","id":1,"method":"prompts/get","params":{"name":"research_question","arguments":{"topic":"OWNED PROMPT RELEASE SENTINEL"}}}).to_string();
            let mut socket=TcpStream::connect(addr).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
            write!(socket,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            socket.flush().unwrap();let mut r=String::new();socket.read_to_string(&mut r).unwrap();r
        });
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(control.audit(100).unwrap().iter().any(|e|e.event=="prompts/get"&&e.outcome=="success"));
        control.revoke_all().unwrap();
        go_tx.send(()).unwrap();
        let response=requester.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 401")||response.starts_with("HTTP/1.0 401"),"{response}");
        assert!(!response.contains("OWNED PROMPT RELEASE SENTINEL") && !response.contains("Task arguments (JSON data only"));
        let events=control.audit(100).unwrap();
        let events=events.iter().filter(|e|e.event=="prompts/get").map(|e|e.outcome.as_str()).collect::<Vec<_>>();
        assert_eq!(events,vec!["release_denied","success","request"]);
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_prompt_audit_outcome_fault_returns_no_prompt_content(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        library.create("Owned fault test fixture").unwrap();
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        let conn=store.group_connection().unwrap();
        conn.execute_batch("CREATE TRIGGER deny_prompt_outcome BEFORE INSERT ON audit WHEN NEW.event='prompts/get' AND NEW.outcome='success' BEGIN SELECT RAISE(ABORT,'synthetic outcome fault'); END;").unwrap();
        drop(conn);
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));
        let _guard=BenchStop(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let stop_server=stop.clone();
        let runner=thread::spawn(move||run_server(state,server,stop_server));
        let (bearer,session)=bench_http_oauth(addr);
        let authorization=format!("Bearer {bearer}");
        let request=json!({"jsonrpc":"2.0","id":1,"method":"prompts/get","params":{"name":"research_question","arguments":{"topic":"OWNED AUDIT FAULT SENTINEL"}}}).to_string();
        let (status,_,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&authorization),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",&session)],&request);
        assert_eq!(status,503);
        let body=String::from_utf8(body).unwrap();
        assert!(!body.contains("OWNED AUDIT FAULT SENTINEL")&&!body.contains("Task arguments (JSON data only"));
        let events=control.audit(100).unwrap().into_iter().filter(|e|e.event=="prompts/get").map(|e|e.outcome).collect::<Vec<_>>();
        assert_eq!(events,vec!["request"]);
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_evidence_note_historical_receipts_and_late_attachment_check(){
        use litshop_core::{Library,Metadata,AgentSourceSelection,AgentSourceLocator};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();let mut library=Library::open(td.path().join("owned-lib")).unwrap();
        let collection="Owned evidence verify";
        let id=library.create_with_metadata("Owned verification",Metadata{collections:vec![collection.into()],abstract_text:Some("甲乙 hidden historical abstract".into()),..Default::default()}).unwrap();
        let outside=library.create("Private unit").unwrap();
        let external=library.create_with_metadata("Separately reviewed source",Metadata{collections:vec![collection.into()],..Default::default()}).unwrap();
        let source=b"original evidence bytes";let file=td.path().join("original.txt");std::fs::write(&file,source).unwrap();library.add_attachment(&id,&file).unwrap();
        let m=library.load(&id).unwrap();let a=m.attachments[0].clone();let rev=m.revision;
        let reader=LibraryReader::open(library.root()).unwrap();
        let capture=|locator,length|reader.capture_agent_source_exact(&AgentSourceSelection{unit_id:id.clone(),revision:rev,locator,offset:0,length},None,None).unwrap();
        let abs=capture(AgentSourceLocator::Abstract,6);let att=capture(AgentSourceLocator::AttachmentUtf8{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone()},8);
        let foreign=reader.capture_agent_source_exact(&AgentSourceSelection{unit_id:external.clone(),revision:1,locator:AgentSourceLocator::Title,offset:0,length:10},None,None).unwrap();
        let note_id=library.add_reviewed_evidence_note(&id,rev,&abs.manifest_fingerprint,"Reviewed inference",&[abs.clone(),att,foreign],"Uncertain sample",None,None,true).unwrap();
        let current=library.load(&id).unwrap();let revision=current.revision;
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();*state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let(go_tx,go_rx)=mpsc::sync_channel(1);let go_rx=Mutex::new(go_rx);
        let armed=Arc::new(AtomicBool::new(false));let hook=armed.clone();
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{if hook.swap(false,Ordering::AcqRel){ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();}}));
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());let server=tiny_http::Server::http(addr).unwrap();let stop_server=stop.clone();let runner=thread::spawn(move||run_server(state,server,stop_server));
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode(collection));
        let (old,old_session)=bench_http_oauth_scope(addr,&scope);
        let (token,session)=bench_http_oauth_scope(addr,&format!("{scope} {ATTACHMENT_SCOPE}"));
        let call=move|bearer:&str,session:&str,args:Value|{
            let auth=format!("Bearer {bearer}");let body=json!({"jsonrpc":"2.0","id":88,"method":"tools/call","params":{"name":"verify_evidence_note","arguments":args}}).to_string();
            let (status,_,bytes,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",session)],&body);
            (status,serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null))
        };
        let args=json!({"id":id,"revision":revision,"note_id":note_id});let mut with=args.clone();with["include_attachments"]=json!(true);
        let decode=|p:(u16,Value)|{assert_eq!(p.0,200);assert_eq!(p.1["result"]["isError"],false,"{}",p.1);serde_json::from_str::<Value>(p.1["result"]["content"][0]["text"].as_str().unwrap()).unwrap()};
        let redacted=decode(call(&old,&old_session,args.clone()));assert_eq!(redacted["sources"][0]["status"],"verified");assert_eq!(redacted["sources"][1]["status"],"attachment_not_requested");assert!(redacted["sources"][1].get("receipt").is_none());
        assert_eq!(call(&old,&old_session,with.clone()).0,403);
        let verified=decode(call(&token,&session,with.clone()));assert_eq!(verified["sources"][1]["status"],"verified");assert_eq!(verified["sources"][1]["receipt"]["selection"]["revision"],rev);
        assert_eq!(verified["sources"][2]["status"],"verified");assert_eq!(verified["sources"][2]["receipt"]["selection"]["unit_id"],external);
        let serial=verified.to_string();assert!(!serial.contains("original evidence bytes")&&!serial.contains("甲乙")&&!serial.contains("relative_path")&&!serial.contains("Reviewed inference"));
        let mut wrong=args.clone();wrong["revision"]=json!(rev);assert_eq!(call(&old,&old_session,wrong).1["result"]["isError"],true);
        let mut wrong=args.clone();wrong["id"]=json!(outside);assert_eq!(call(&old,&old_session,wrong).1["result"]["isError"],true);
        let path=library.root().join("units").join(&id).join(&a.relative_path);
        armed.store(true,Ordering::Release);
        let t=token.clone();let ss=session.clone();let pending_args=with.clone();let worker=thread::spawn(move||call(&t,&ss,pending_args));
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut corrupt=source.to_vec();*corrupt.last_mut().unwrap()^=1;std::fs::write(&path,&corrupt).unwrap();
        go_tx.send(()).unwrap();assert_eq!(worker.join().unwrap().0,403);
        // Same corrupted original now reports unverified (not source truth).
        let bad=decode(call(&token,&session,with));assert_eq!(bad["sources"][1]["status"],"unverified");
        std::fs::write(&path,source).unwrap();
        // Foreign source authorization changes after durable response outcome.
        // The release witness recomputes the report, so the old descriptor
        // must not escape; fresh response redacts it without a path or ID.
        armed.store(true,Ordering::Release);
        let t=token.clone();let ss=session.clone();let pending_args=args.clone();let worker=thread::spawn(move||call(&t,&ss,pending_args));
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let mut source_meta=library.load(&external).unwrap().metadata;source_meta.collections.clear();
        library.set_item_fields(&external,1,None,source_meta).unwrap();
        go_tx.send(()).unwrap();let denied=worker.join().unwrap();assert_eq!(denied.0,403);assert!(!denied.1.to_string().contains(&external));
        let redacted=decode(call(&token,&session,args));assert_eq!(redacted["sources"][2]["status"],"source_unavailable");assert!(redacted["sources"][2].get("receipt").is_none());assert!(!redacted.to_string().contains(&external));
        let update=library.load(&id).unwrap();assert_eq!(update,current);
        let audit=serde_json::to_string(&control.audit(200).unwrap()).unwrap();assert!(!audit.contains("甲乙")&&!audit.contains("Reviewed inference")&&!audit.contains("original evidence bytes"));
        drop(_guard);runner.join().unwrap().unwrap();
    }
    #[test]
    fn actual_http_verified_excerpt_scoped_unicode_exact_and_late_release(){
        use litshop_core::{Library,Metadata,AnnotationInput};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("owned-library")).unwrap();
        let collection="Allowed excerpt fixture";
        let title="OWNED-EXCERPT-TITLE 文献";
        let abstract_text="前甲🔬乙后 OWNED-ABSTRACT-SENTINEL";
        let note_text="引文前来源📚后 OWNED-NOTE-SENTINEL";
        let annotation_text="批注甲雪🔬后 OWNED-ANNOTATION-SENTINEL";
        let annotation_comment="评论前证据💡后 OWNED-COMMENT-SENTINEL";
        let source_text="首段前文字🔬后末 OWNED-ORIGINAL-SENTINEL";
        let mut metadata=Metadata{collections:vec![collection.into()],abstract_text:Some(abstract_text.into()),..Default::default()};
        metadata.extra.insert("private-native-field".into(),"OWNED-HIDDEN-NATIVE-PATH-SENTINEL".into());
        let id=library.create_with_metadata(title,metadata.clone()).unwrap();
        let outside=library.create("DENIED-EXCERPT-OTHER-DOC").unwrap();
        library.add_note(&id,note_text).unwrap();
        let file=td.path().join("owned-plain.txt");std::fs::write(&file,source_text).unwrap();library.add_attachment(&id,&file).unwrap();
        let html=td.path().join("owned.html");std::fs::write(&html,b"<html><script>OWNED-HIDDEN-SCRIPT</script></html>").unwrap();library.add_attachment(&id,&html).unwrap();
        let binary=td.path().join("owned-invalid.txt");std::fs::write(&binary,[0xff,0x80,b'a']).unwrap();library.add_attachment(&id,&binary).unwrap();
        let a=library.load(&id).unwrap().attachments[0].clone();
        library.add_annotation(&id,AnnotationInput{attachment_id:a.id.clone(),kind:"highlight".into(),text:annotation_text.into(),comment:annotation_comment.into(),page:None,timestamp_ms:None,anchor:json!({"private":"OWNED-HIDDEN-ANCHOR-SENTINEL"}),color:Some("yellow".into())}).unwrap();
        let manifest=library.load(&id).unwrap();let rev=manifest.revision;
        let note=&manifest.notes[0].id;let annotation=&manifest.annotations[0].id;
        let plain=&manifest.attachments[0];let html=&manifest.attachments[1];let invalid=&manifest.attachments[2];
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let approvals=Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));let captured=approvals.clone();
        let mut state=make_state(library.root(),addr,Arc::new(move|r|{captured.lock().unwrap().push(r);true})).unwrap();
        let store=Store::open(&td.path().join("private-auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        let armed=Arc::new(AtomicUsize::new(0));let armed_hook=armed.clone();
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            let mut n=armed_hook.load(Ordering::Acquire);
            while n>0{
                match armed_hook.compare_exchange_weak(n,n-1,Ordering::AcqRel,Ordering::Acquire){
                    Ok(_)=>{ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();break;},
                    Err(actual)=>n=actual,
                }
            }
        }));
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let stop_server=stop.clone();
        let runner=thread::spawn(move||run_server(state,server,stop_server));
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode(collection));
        // The helper performs true local HTTP DCR, S256 PKCE, approval/poll,
        // token exchange and legacy initialize with exact issuer/state checks.
        let (old_bearer,old_session)=bench_http_oauth_scope(addr,&scope);
        let (bearer,session)=bench_http_oauth_scope(addr,&format!("{scope} {ATTACHMENT_SCOPE}"));
        {
            let a=approvals.lock().unwrap();assert_eq!(a.len(),2);assert_eq!(a[0].approved_items,1);assert_eq!(a[1].approved_items,1);
            assert!(!a[0].attachment_read_allowed&&a[1].attachment_read_allowed);
        }
        let build=|args:Value,modern:bool|{
            let mut p=json!({"name":"get_verified_excerpt","arguments":args});
            if modern{p["_meta"]=json!({"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}});}
            json!({"jsonrpc":"2.0","id":91,"method":"tools/call","params":p}).to_string()
        };
        let call=|bearer:&str,session:&str,args:Value,modern:bool|{
            let auth=format!("Bearer {bearer}");
            let mut h=vec![("Content-Type","application/json"),("Authorization",auth.as_str()),("Accept","application/json, text/event-stream")];
            if modern{h.push(("MCP-Protocol-Version",MODERN_VERSION));h.push(("Mcp-Method","tools/call"));h.push(("Mcp-Name","get_verified_excerpt"));}
            else{h.push(("MCP-Protocol-Version",MCP_VERSION));h.push(("Mcp-Session-Id",session));}
            let(status,h,bytes,_)=bench_http(addr,"POST","/mcp",&h,&build(args,modern));
            (status,h,serde_json::from_slice::<Value>(&bytes).unwrap())
        };
        let receipt=|response:(u16,HashMap<String,String>,Value),expected:&str|{
            assert_eq!(response.0,200,"{}",response.2);assert_eq!(response.2["result"]["isError"],false,"{}",response.2);
            let p:Value=serde_json::from_str(response.2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(p["text"],expected);assert_eq!(p["text_sha256"],hex(&Sha256::digest(expected.as_bytes())));
            assert_eq!(p["selection"]["unit_id"],id);assert_eq!(p["selection"]["revision"],rev);
            assert_eq!(p["offset_unit"],"utf8_bytes");assert_eq!(p["manifest_fingerprint_kind"],"canonical_manifest_sha256");
            let fp=p["manifest_fingerprint"].as_str().unwrap();assert_eq!(fp.len(),64);
            let serial=p.to_string();assert!(!serial.contains("relative_path")&&!serial.contains("OWNED-HIDDEN")&&!serial.contains(&td.path().display().to_string()));
            p
        };
        let reject=|response:(u16,HashMap<String,String>,Value)|{
            assert_eq!(response.0,200);assert_eq!(response.2["result"]["isError"],true,"{}",response.2);
            assert!(!response.2.to_string().contains("OWNED-EXCERPT")&&!response.2.to_string().contains("OWNED-HIDDEN")&&!response.2.to_string().contains("DENIED-EXCERPT"));
        };
        let args=|locator:Value,offset:usize,length:usize|json!({"id":id,"revision":rev,"locator":locator,"offset":offset,"length":length});
        assert_eq!(bench_http(addr,"POST","/mcp",&[("Content-Type","application/json")],&build(args(json!({"kind":"title"}),0,1),false)).0,401);
        let auth=format!("Bearer {old_bearer}");
        let catalog=json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}}}}).to_string();
        let(status,_,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MODERN_VERSION),("Mcp-Method","tools/list")],&catalog);
        assert_eq!(status,200);let list:Value=serde_json::from_slice(&body).unwrap();
        let tool=list["result"]["tools"].as_array().unwrap().iter().find(|v|v["name"]=="get_verified_excerpt").unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"],true);assert_eq!(tool["inputSchema"]["type"],"object");
        assert_eq!(tool["inputSchema"]["properties"]["locator"]["oneOf"].as_array().unwrap().len(),5);
        assert_eq!(tool["inputSchema"]["properties"]["length"]["maximum"],65536);
        let r1=receipt(call(&old_bearer,&old_session,args(json!({"kind":"title"}),0,title.len()),true),title);
        assert_eq!(r1["selection"]["locator"]["kind"],"title");
        let abs="甲🔬乙";let abs_p=args(json!({"kind":"abstract"}),"前".len(),abs.len());
        let r2=receipt(call(&old_bearer,&old_session,abs_p.clone(),false),abs);
        assert_eq!(r1["manifest_fingerprint"],r2["manifest_fingerprint"]);
        receipt(call(&bearer,&session,args(json!({"kind":"note","note_id":note}),"引文前".len(),"来源📚".len()),true),"来源📚");
        receipt(call(&bearer,&session,args(json!({"kind":"annotation","annotation_id":annotation,"comment":false}),"批注甲".len(),"雪🔬".len()),true),"雪🔬");
        receipt(call(&old_bearer,&old_session,args(json!({"kind":"annotation","annotation_id":annotation,"comment":true}),"评论前".len(),"证据💡".len()),false),"证据💡");
        let aloc=|a:&litshop_core::Attachment|json!({"kind":"attachment_utf8","attachment_id":a.id,"version":a.version,"sha256":a.sha256});
        let source_args=args(aloc(plain),"首段前".len(),"文字🔬".len());
        let denied=call(&old_bearer,&old_session,source_args.clone(),true);
        assert_eq!(denied.0,403);assert!(denied.1["www-authenticate"].contains(ATTACHMENT_SCOPE));assert!(!denied.2.to_string().contains("OWNED-ORIGINAL"));
        let actual=receipt(call(&bearer,&session,source_args.clone(),true),"文字🔬");
        assert_eq!(actual["selection"]["locator"]["sha256"],plain.sha256);
        // Exact Unicode byte boundaries, current revision, source version/digest
        // and strict schemas. Unknown fields cannot become paths or geometry.
        let mut outside_args=abs_p.clone();outside_args["id"]=json!(outside);reject(call(&bearer,&session,outside_args,true));
        let mut stale=abs_p.clone();stale["revision"]=json!(rev-1);reject(call(&bearer,&session,stale,true));
        for (o,n) in [(1,1),(0,0),(0,65537),(usize::MAX,1)]{reject(call(&bearer,&session,args(json!({"kind":"abstract"}),o,n),true));}
        reject(call(&bearer,&session,args(json!({"kind":"annotation","annotation_id":annotation}),0,1),true));
        reject(call(&bearer,&session,args(json!({"kind":"pdf","page":1}),0,1),true));
        reject(call(&bearer,&session,args(json!({"kind":"title","path":"../../private"}),0,1),true));
        reject(call(&bearer,&session,args(json!({"kind":"note","note_id":"../../private"}),0,1),true));
        reject(call(&bearer,&session,args(aloc(html),0,1),true));
        reject(call(&bearer,&session,args(aloc(invalid),0,1),true));
        reject(call(&bearer,&session,args(aloc(plain),1,1),true));
        let mut wrong=source_args.clone();wrong["locator"]["sha256"]=json!("0".repeat(64));reject(call(&bearer,&session,wrong,true));
        let mut wrong=source_args.clone();wrong["locator"]["version"]=json!(plain.version+1);reject(call(&bearer,&session,wrong,true));
        // Full-file tamper outside quoted range, preserving size and timestamp,
        // after initial capture but before release. Same manifest revision is
        // insufficient proof; second Core snapshot comparison must deny.
        let original_path=library.root().join("units").join(&id).join(&plain.relative_path);
        let original_mtime=std::fs::metadata(&original_path).unwrap().modified().unwrap();
        let mut changed=source_text.as_bytes().to_vec();let n=changed.len()-1;changed[n]^=1;
        let request_for=|token:&str,session:&str,args:Value|{
            let auth=format!("Bearer {token}");let session=session.to_owned();let body=build(args,false);
            thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",&session)],&body))
        };
        // Keep two real attachment excerpt requests parked at release. A
        // third request must not start another expensive full-file proof.
        armed.store(2,Ordering::Release);
        let one=request_for(&bearer,&session,source_args.clone());let two=request_for(&bearer,&session,source_args.clone());
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(call(&bearer,&session,source_args.clone(),true).0,429);
        go_tx.send(()).unwrap();go_tx.send(()).unwrap();
        for r in [one,two]{let(status,h,b,_)=r.join().unwrap();receipt((status,h,serde_json::from_slice(&b).unwrap()),"文字🔬");}
        armed.store(1,Ordering::Release);
        let tamper=request_for(&bearer,&session,source_args.clone());ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::write(&original_path,&changed).unwrap();std::fs::File::options().write(true).open(&original_path).unwrap().set_times(std::fs::FileTimes::new().set_modified(original_mtime)).unwrap();
        go_tx.send(()).unwrap();let(status,_,bytes,_)=tamper.join().unwrap();assert_eq!(status,403);
        assert!(!String::from_utf8_lossy(&bytes).contains("文字🔬"));
        std::fs::write(&original_path,source_text.as_bytes()).unwrap();std::fs::File::options().write(true).open(&original_path).unwrap().set_times(std::fs::FileTimes::new().set_modified(original_mtime)).unwrap();
        receipt(call(&bearer,&session,source_args,true),"文字🔬");
        // Native collection move while the bounded response is awaiting
        // release. Neither a stale revision nor current out-of-scope item
        // can leak stored evidence.
        armed.store(1,Ordering::Release);
        let move_req=request_for(&bearer,&session,abs_p.clone());ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut moved=metadata.clone();moved.collections=vec!["Other excerpt fixture".into()];library.set_metadata(&id,moved).unwrap();
        go_tx.send(()).unwrap();let(status,_,bytes,_)=move_req.join().unwrap();assert_eq!(status,403);
        assert!(!String::from_utf8_lossy(&bytes).contains(abs));reject(call(&bearer,&session,abs_p.clone(),true));
        let mut new=abs_p.clone();new["revision"]=json!(rev+1);reject(call(&bearer,&session,new,true));
        // Explicit revoke races with serialized excerpt release; check last
        // authorization gate independently from membership/fingerprint.
        library.set_metadata(&id,metadata).unwrap();let mut again=abs_p;again["revision"]=json!(rev+2);
        armed.store(1,Ordering::Release);
        let revoked=request_for(&bearer,&session,again);ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        control.revoke_all().unwrap();go_tx.send(()).unwrap();let(status,_,bytes,_)=revoked.join().unwrap();assert_eq!(status,401);
        assert!(!String::from_utf8_lossy(&bytes).contains(abs));
        let audit=control.audit(200).unwrap();assert!(audit.iter().any(|e|e.event=="get_verified_excerpt"&&e.outcome=="success"));
        assert_eq!(audit.iter().filter(|e|e.event=="get_verified_excerpt"&&e.outcome=="release_scope_denied").count(),2);
        assert!(audit.iter().any(|e|e.event=="get_verified_excerpt"&&e.outcome=="release_denied"));
        let serial=serde_json::to_string(&audit).unwrap();assert!(!serial.contains("OWNED-")&&!serial.contains(&plain.sha256)&&!serial.contains(r1["manifest_fingerprint"].as_str().unwrap())&&!serial.contains(&td.path().display().to_string()));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_attachment_resources_require_explicit_scope_and_exact_bytes(){
        use litshop_core::{Library,Metadata};
        use base64::engine::general_purpose::STANDARD;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let scope_key="Allowed resource collection";
        let id=library.create_with_metadata("Owned PDF resource",Metadata{collections:vec![scope_key.into()],..Default::default()}).unwrap();
        let other=library.create("UNAPPROVED-OWNED-ATTACHMENT").unwrap();
        // Construct a tiny, valid one-page PDF with exact byte offsets.
        let mut pdf=b"%PDF-1.4\n".to_vec();
        let objects=[
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R >>",
            "<< /Length 0 >>\nstream\nendstream",
        ];
        let mut offsets=Vec::new();
        for (i,obj) in objects.iter().enumerate(){
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,obj).as_bytes());
        }
        let xref=pdf.len();pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets{pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
        pdf.extend_from_slice(format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        let path=td.path().join("owned.pdf");std::fs::write(&path,&pdf).unwrap();
        library.add_attachment(&id,&path).unwrap();library.add_attachment(&other,&path).unwrap();
        let manifest=library.load(&id).unwrap();let a=&manifest.attachments[0];
        let revision=manifest.revision;
        let uri=format!("lit://library/{id}/{revision}/attachments");
        let range_base=format!("{uri}/{}/{}/{}/",a.id,a.version,a.sha256);
        let read_uri=format!("{range_base}0/{}",pdf.len());
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let approvals=Arc::new(Mutex::new(Vec::<ApprovalRequest>::new()));let captured=approvals.clone();
        let state=make_state(library.root(),addr,Arc::new(move|r|{captured.lock().unwrap().push(r);true})).unwrap();
        let store_path=td.path().join("auth");let origin=state.origin.clone();
        let store=Store::open(&store_path,library.root(),&origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let stop_server=stop.clone();
        let runner=thread::spawn(move||run_server(state,server,stop_server));
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode(scope_key));
        let (old_bearer,old_session)=bench_http_oauth_scope(addr,&scope);
        let (bearer,session)=bench_http_oauth_scope(addr,&format!("{scope} {ATTACHMENT_SCOPE}"));
        {
            let a=approvals.lock().unwrap();assert_eq!(a.len(),2);assert!(!a[0].attachment_read_allowed&&a[1].attachment_read_allowed);
            assert_eq!(a[1].approved_items,1);assert_eq!(a[1].scope,format!("{scope} {ATTACHMENT_SCOPE}"));
        }
        let call=|bearer:&str,session:&str,method:&str,params:Value,modern:bool|->(u16,HashMap<String,String>,Value){
            let auth=format!("Bearer {bearer}");
            let mut params=params.as_object().unwrap().clone();
            let uri=params.get("uri").and_then(Value::as_str).map(str::to_owned);
            let mut h=vec![("Content-Type","application/json"),("Authorization",auth.as_str()),("Accept","application/json, text/event-stream")];
            if modern{
                params.insert("_meta".into(),json!({"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}}));
                h.push(("MCP-Protocol-Version",MODERN_VERSION));h.push(("Mcp-Method",method));
                if let Some(u)=uri.as_deref(){h.push(("Mcp-Name",u));}
            }else{h.push(("MCP-Protocol-Version",MCP_VERSION));h.push(("Mcp-Session-Id",session));}
            let request=json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
            let (status,headers,body,_)=bench_http(addr,"POST","/mcp",&h,&request);
            (status,headers,serde_json::from_slice(&body).unwrap())
        };
        assert_eq!(call(&old_bearer,&old_session,"resources/templates/list",json!({}),false).2["result"]["resourceTemplates"],json!([]));
        let (status,header,body)=call(&old_bearer,&old_session,"resources/read",json!({"uri":uri}),false);
        assert_eq!(status,403);assert!(header["www-authenticate"].contains(&scope));assert!(!body.to_string().contains("owned.pdf"));
        assert_eq!(call(&bearer,&session,"resources/list",json!({}),false).2["result"]["resources"],json!([]));
        let legacy=call(&bearer,&session,"resources/templates/list",json!({}),false).2;
        let modern=call(&bearer,&session,"resources/templates/list",json!({}),true).2;
        assert_eq!(legacy["result"]["resourceTemplates"].as_array().unwrap().len(),2);
        assert_eq!(legacy["result"]["resourceTemplates"],modern["result"]["resourceTemplates"]);
        assert_eq!(modern["result"]["ttlMs"],0);assert_eq!(modern["result"]["cacheScope"],"private");
        let manifest_reply=call(&bearer,&session,"resources/read",json!({"uri":uri}),true).2;
        let source:Value=serde_json::from_str(manifest_reply["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(source["attachments"][0]["sha256"],a.sha256);
        assert_eq!(source["attachments"][0]["size"],pdf.len());
        assert!(!source.to_string().contains(&td.path().display().to_string()));assert!(!source.to_string().contains("relative_path"));
        let result=call(&bearer,&session,"resources/read",json!({"uri":read_uri}),false).2;
        assert_eq!(result["result"]["contents"][0]["mimeType"],"application/pdf");
        assert_eq!(STANDARD.decode(result["result"]["contents"][0]["blob"].as_str().unwrap()).unwrap(),pdf);
        let split=pdf.len()/2;let mut recovered=Vec::new();
        for (offset,n) in [(0,split),(split,pdf.len()-split)]{
            let r=call(&bearer,&session,"resources/read",json!({"uri":format!("{range_base}{offset}/{n}")}),true).2;
            assert_eq!(r["result"]["contents"][0]["mimeType"],"application/octet-stream");
            recovered.extend(STANDARD.decode(r["result"]["contents"][0]["blob"].as_str().unwrap()).unwrap());
        }
        assert_eq!(recovered,pdf);
        let other_rev=library.load(&other).unwrap().revision;
        let private=call(&bearer,&session,"resources/read",json!({"uri":format!("lit://library/{other}/{other_rev}/attachments")}),true);
        assert_eq!(private.0,400);assert_eq!(private.2["error"]["code"],-32602);assert!(!private.2.to_string().contains("UNAPPROVED-OWNED-ATTACHMENT"));
        for invalid in [format!("{range_base}0/1048577"),format!("{range_base}00/1"),format!("{range_base}0/1?path=/etc/passwd"),"file:///secret".into()]{
            let r=call(&bearer,&session,"resources/read",json!({"uri":invalid}),false);
            assert_eq!(r.2["error"]["code"],-32002);
        }
        // A later revision cannot be silently read through an older resource URI.
        library.add_note(&id,"owned revision advance").unwrap();
        assert_eq!(call(&bearer,&session,"resources/read",json!({"uri":read_uri}),false).2["error"]["code"],-32002);
        control.revoke_all().unwrap();
        assert_eq!(call(&bearer,&session,"resources/read",json!({"uri":uri}),true).0,401);
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();drop(control);
        let store=Store::open(&store_path,library.root(),&origin).unwrap();
        let audit=store.audits(100).unwrap();assert!(audit.iter().any(|r|r.event=="resources/read"&&r.outcome=="success"));
        assert!(audit.iter().any(|r|r.event=="resources/read"&&r.outcome=="denied_or_error"));
        assert!(!serde_json::to_string(&audit).unwrap().contains(&a.sha256));
        assert!(!serde_json::to_string(&audit).unwrap().contains("lit://library/"));
    }

    #[test]
    fn actual_http_scoped_projection_denied_after_membership_change_before_release(){
        use litshop_core::{Library,Metadata};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let mut meta=Metadata::default();meta.collections=vec!["Allowed".into()];
        let id=library.create_with_metadata("Private scope release witness",meta.clone()).unwrap();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"));
        let r=authorize(&state,BTreeMap::from([("client_id".into(),client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),("response_type".into(),"code".into()),("state".into(),"test".into()),("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),("resource".into(),state.resource.clone()),("scope".into(),scope)]));
        assert_eq!(status(&r),302);
        let pending=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let worker=thread::spawn(move||run_server(state,server,stop_server));
        for (name,args) in [("get_item",json!({"id":id})),("search_library",json!({"query":"scope release witness"}))]{
            library.set_metadata(&id,meta.clone()).unwrap();
            let auth=format!("Bearer {bearer}");
            let request=thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()));
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let mut moved=meta.clone();moved.collections=vec!["Private scope".into()];library.set_metadata(&id,moved).unwrap();
            go_tx.send(()).unwrap();
            let (status,_,body,_)=request.join().unwrap();
            assert_eq!(status,403);
            assert!(!String::from_utf8_lossy(&body).contains("Private scope release witness"));
            assert!(control.audit(100).unwrap().iter().any(|a|a.event==name&&a.outcome=="release_scope_denied"));
        }
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_visible_metadata_release_rejects_coherent_same_revision_replacement(){
        use litshop_core::{Library,Metadata};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let meta=Metadata{collections:vec!["Allowed".into()],..Default::default()};
        let title="Owned Original ReleaseNeedle";
        let id=library.create_with_metadata(title,meta.clone()).unwrap();
        // Build an entirely valid genesis pack with the SAME identity and
        // revision in an isolated owned library. No forgery of frame hashes.
        let mut alternate=Library::open(td.path().join("alternate")).unwrap();
        let replacement_title="Owned Replacement ReleaseNeedle";
        alternate.create_with_metadata_and_id(replacement_title,meta,&id).unwrap();
        let orig=library.root().join("units").join(&id);
        let alt=alternate.root().join("units").join(&id);
        let files=["unit.meta","unit.head"];
        let original=files.iter().map(|n|std::fs::read(orig.join(n)).unwrap()).collect::<Vec<_>>();
        let replacement=files.iter().map(|n|std::fs::read(alt.join(n)).unwrap()).collect::<Vec<_>>();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"));
        let cap=parse_capability(library.root(),&scope).unwrap();
        let reader=LibraryReader::open(library.root()).unwrap();
        let mut witness=ScopeRelease::default();
        let preview=indexed_visible_search(&state,&reader,&cap,"ReleaseNeedle",&["releaseneedle".into()],&mut witness).unwrap().expect("native visible projection ready");
        assert_eq!(preview["items"],json!([{"id":id,"title":title}]));
        assert_eq!(witness.metadata_proofs.len(),1,"actual optimized response must carry a Core witness");
        assert!(witness.items.is_empty());
        assert!(witness.current(&state,&cap));
        drop(witness);drop(reader);
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();
        let r=authorize(&state,BTreeMap::from([("client_id".into(),client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),("response_type".into(),"code".into()),("state".into(),"test".into()),("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),("resource".into(),state.resource.clone()),("scope".into(),scope)]));
        let pending=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let worker=thread::spawn(move||run_server(state,server,stop_server));
        // Simulate loss of the disposable SQLite index in this isolated
        // synthetic fixture. Preserve it under a distinct backup name; a
        // normal rebuild intentionally refuses to bless a changed immutable
        // manifest, whereas recovery from units alone must reconstruct.
        let root=library.root().to_owned();
        let reset_projection=|lib:Library,label:&str|{
            drop(lib);
            for n in ["library.sqlite","library.sqlite-wal","library.sqlite-shm"]{
                let path=root.join(n);
                if path.exists(){std::fs::rename(path,td.path().join(format!("{label}-{n}"))).unwrap();}
            }
            Library::open(&root).unwrap()
        };
        for scenario in ["unchanged","coherent","revoked"]{
            for (n,b) in files.iter().zip(&original){std::fs::write(orig.join(n),b).unwrap();}
            if scenario=="revoked"{library=reset_projection(library,"restored");}
            library.rebuild_index().unwrap();
            let auth=format!("Bearer {bearer}");
            let request=thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"ReleaseNeedle"}}}).to_string()));
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(control.audit(100).unwrap().iter().any(|a|a.event=="search_library"&&a.outcome=="success"));
            if scenario=="coherent"{
                for (n,b) in files.iter().zip(&replacement){std::fs::write(orig.join(n),b).unwrap();}
                assert!(library.rebuild_index().is_err(),"ordinary rebuild protects the immutable manifest");
                library=reset_projection(library,"alternate");
                assert!(library.warnings().is_empty(),"independent unit recovery must be clean");
                // The old ID/revision-only release witness would succeed:
                // the substitute has valid native authority, projection,
                // unchanged membership and the exact expected revision.
                let actual=LibraryReader::open(library.root()).unwrap().load_many_exact(&[(id.clone(),1)],Some(&cap.approved_ids),Some(&BTreeSet::from(["Allowed".into()]))).unwrap();
                assert_eq!(actual[0].title,replacement_title);
            }else if scenario=="revoked"{control.revoke_all().unwrap();}
            go_tx.send(()).unwrap();
            let (status,_,body,_)=request.join().unwrap();
            let body=String::from_utf8_lossy(&body);
            if scenario=="unchanged"{
                assert_eq!(status,200,"{body}");assert!(body.contains(title));
            }else{
                assert_eq!(status,if scenario=="revoked"{401}else{403},"{body}");
                assert!(!body.contains(title)&&!body.contains(replacement_title));
                let outcome=if scenario=="revoked"{"release_denied"}else{"release_scope_denied"};
                assert!(control.audit(100).unwrap().iter().any(|a|a.event=="search_library"&&a.outcome==outcome));
            }
        }
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_get_items_exact_all_or_nothing_and_coherent_replacement(){
        use litshop_core::{Library,Metadata};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let meta=Metadata{collections:vec!["Allowed".into()],..Default::default()};
        let title="Owned Original ReleaseNeedle";
        let id=library.create_with_metadata(title,meta.clone()).unwrap();
        let second=library.create_with_metadata("Second private batch title",meta.clone()).unwrap();
        let private=library.create_with_metadata("Never disclose this private title",Metadata{collections:vec!["Private".into()],..Default::default()}).unwrap();
        // Build an entirely valid genesis pack with the SAME identity and
        // revision in an isolated owned library. No forgery of frame hashes.
        let mut alternate=Library::open(td.path().join("alternate")).unwrap();
        let replacement_title="Owned Replacement ReleaseNeedle";
        alternate.create_with_metadata_and_id(replacement_title,meta,&id).unwrap();
        library.add_note(&id,"ORIGINAL-TEXT-SENTINEL").unwrap();
        alternate.add_note(&id,"REPLACEMENT-TEXT-SENTINEL").unwrap();
        let note_id=library.load(&id).unwrap().notes[0].id.clone();
        let orig=library.root().join("units").join(&id);
        let alt=alternate.root().join("units").join(&id);
        let files=["unit.meta","unit.head"];
        let original=files.iter().map(|n|std::fs::read(orig.join(n)).unwrap()).collect::<Vec<_>>();
        let replacement=files.iter().map(|n|std::fs::read(alt.join(n)).unwrap()).collect::<Vec<_>>();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"));
        let cap=parse_capability(library.root(),&scope).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();
        let r=authorize(&state,BTreeMap::from([("client_id".into(),client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),("response_type".into(),"code".into()),("state".into(),"test".into()),("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),("resource".into(),state.resource.clone()),("scope".into(),scope)]));
        let pending=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let worker=thread::spawn(move||run_server(state,server,stop_server));
        // Simulate loss of the disposable SQLite index in this isolated
        // synthetic fixture. Preserve it under a distinct backup name; a
        // normal rebuild intentionally refuses to bless a changed immutable
        // manifest, whereas recovery from units alone must reconstruct.
        let root=library.root().to_owned();
        let reset_projection=|lib:Library,label:&str|{
            drop(lib);
            for n in ["library.sqlite","library.sqlite-wal","library.sqlite-shm"]{
                let path=root.join(n);
                if path.exists(){std::fs::rename(path,td.path().join(format!("{label}-{n}"))).unwrap();}
            }
            Library::open(&root).unwrap()
        };
        let ask=|args:Value|{
            let auth=format!("Bearer {bearer}");
            thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_items","arguments":args}}).to_string()))
        };
        let row=json!({"id":id,"revision":2});
        let row2=json!({"id":second,"revision":1});
        let invalids=[
            json!({"items":[]}),
            json!({"items":[row.clone(),row.clone()]}),
            json!({"items":[row.clone(),{"id":private,"revision":1}]}),
            json!({"items":[row.clone(),{"id":second,"revision":999}]}),
            json!({"items":[row.clone(),{"id":"00000000-0000-0000-0000-000000000000","revision":1}]}),
            json!({"items":[{"id":id,"revision":1,"extra":true}]}),
            json!({"items":vec![row.clone();17]})
        ];
        for args in invalids{
            let request=ask(args);ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();go_tx.send(()).unwrap();
            let (status,_,body,_)=request.join().unwrap();assert_eq!(status,200);
            let body=String::from_utf8_lossy(&body);assert!(body.contains("Unable to read the requested item or query."));
            for secret in [title,replacement_title,"Second private batch title","Never disclose this private title",id.as_str(),second.as_str(),private.as_str()]{assert!(!body.contains(secret));}
        }
        for scenario in ["unchanged","coherent","coherent-single","coherent-details","coherent-text","revoked"]{
            for (n,b) in files.iter().zip(&original){std::fs::write(orig.join(n),b).unwrap();}
            if matches!(scenario,"coherent-single"|"coherent-details"|"coherent-text"|"revoked"){library=reset_projection(library,scenario);}
            library.rebuild_index().unwrap();
            let event=match scenario{"coherent-single"=>"get_item","coherent-details"=>"get_item_details","coherent-text"=>"get_item_text",_=>"get_items"};
            let request=if matches!(scenario,"coherent-single"|"coherent-details"|"coherent-text"){
                let auth=format!("Bearer {bearer}");let id=id.clone();let note_id=note_id.clone();
                thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":event,"arguments":if event=="get_item"{json!({"id":id})}else if event=="get_item_text"{json!({"id":id,"revision":2,"detail_id":note_id,"field":"note_text","limit":32})}else{json!({"id":id,"revision":2,"kind":"notes","limit":1})}}}).to_string()))
            }else{ask(json!({"items":[row2.clone(),row.clone()]}))};
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(control.audit(100).unwrap().iter().any(|a|a.event==event&&a.outcome=="success"));
            if matches!(scenario,"coherent"|"coherent-single"|"coherent-details"|"coherent-text"){
                for (n,b) in files.iter().zip(&replacement){std::fs::write(orig.join(n),b).unwrap();}
                assert!(library.rebuild_index().is_err(),"ordinary rebuild protects the immutable manifest");
                library=reset_projection(library,&format!("alternate-{scenario}"));
                assert!(library.warnings().is_empty(),"independent unit recovery must be clean");
                // The old ID/revision-only release witness would succeed:
                // the substitute has valid native authority, projection,
                // unchanged membership and the exact expected revision.
                let actual=LibraryReader::open(library.root()).unwrap().load_many_exact(&[(id.clone(),2)],Some(&cap.approved_ids),Some(&BTreeSet::from(["Allowed".into()]))).unwrap();
                assert_eq!(actual[0].title,replacement_title);
            }else if scenario=="revoked"{control.revoke_all().unwrap();}
            go_tx.send(()).unwrap();
            let (status,_,body,_)=request.join().unwrap();
            let body=String::from_utf8_lossy(&body);
            if scenario=="unchanged"{
                assert_eq!(status,200,"{body}");
                let rpc:Value=serde_json::from_str(&body).unwrap();
                let payload:Value=serde_json::from_str(rpc["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
                let items=payload["items"].as_array().unwrap();assert_eq!(items.len(),2);
                assert_eq!(items[0]["id"],second);assert_eq!(items[1]["id"],id);
                assert_eq!(items[1]["title"],title);assert!(!body.contains("relative_path")&&!body.contains("Never disclose this private title"));
            }else{
                assert_eq!(status,if scenario=="revoked"{401}else{403},"{body}");
                assert!(!body.contains(title)&&!body.contains(replacement_title)&&!body.contains("Second private batch title")&&!body.contains("ORIGINAL-TEXT-SENTINEL")&&!body.contains("REPLACEMENT-TEXT-SENTINEL"));
                let outcome=if scenario=="revoked"{"release_denied"}else{"release_scope_denied"};
                assert!(control.audit(100).unwrap().iter().any(|a|a.event==event&&a.outcome==outcome));
            }
        }
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="get_items"&&a.outcome=="denied_or_error"));
        let audit=serde_json::to_string(&control.audit(100).unwrap()).unwrap();
        assert!(!audit.contains(&id)&&!audit.contains(title)&&!audit.contains("Never disclose this private title"));
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_item_detail_pages_scoped_exact_grant_and_stale_cursor(){
        use litshop_core::{Library,Metadata,AnnotationInput};
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let metadata=Metadata{collections:vec!["Allowed".into()],..Default::default()};
        let id=library.create_with_metadata("Owned detail",metadata.clone()).unwrap();
        let other=library.create_with_metadata("Other permitted",metadata).unwrap();
        let private=library.create("DENIED-DETAIL-SENTINEL").unwrap();
        for text in ["NOTE-ONE".to_owned(),"🔬".repeat(8300),"NOTE-THREE".to_owned()]{
            library.add_note(&id,&text).unwrap();
        }
        library.add_note(&private,"DENIED-DETAIL-SENTINEL").unwrap();
        for (file_name,bytes) in [("one.txt","PRIVATE-ORIGINAL-BYTES"),("two.txt","PRIVATE-OTHER-BYTES")]{
            let file=td.path().join(file_name);std::fs::write(&file,bytes).unwrap();library.add_attachment(&id,&file).unwrap();
        }
        let initial=library.load(&id).unwrap();
        for a in &initial.attachments{
            library.add_annotation(&id,AnnotationInput{attachment_id:a.id.clone(),kind:"highlight".into(),text:"🔬".repeat(4100),comment:"COMMENT".into(),page:None,timestamp_ms:None,anchor:json!({"secret":"PRIVATE-ANCHOR-SENTINEL"}),color:Some("yellow".into())}).unwrap();
        }
        let m=library.load(&id).unwrap();let rev=m.revision;
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);let armed=Arc::new(AtomicBool::new(false));let armed_hook=armed.clone();
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            if armed_hook.swap(false,Ordering::AcqRel){ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();}
        }));
        let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());let stop_server=stop.clone();
        let server=tiny_http::Server::http(addr).unwrap();let runner=thread::spawn(move||run_server(state,server,stop_server));
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"));
        let (bearer,session)=bench_http_oauth_scope(addr,&scope);
        let (bearer2,session2)=bench_http_oauth_scope(addr,&scope);
        let raw_call=move|bearer:&str,session:&str,name:&str,args:Value|{
            let auth=format!("Bearer {bearer}");
            let (status,headers,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",session)],&json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string());
            // tiny_http uses standard chunked transfer for larger response bodies.
            // The older profiling wire helper intentionally returns raw bytes.
            let body=if headers.get("transfer-encoding").is_some_and(|v|v.eq_ignore_ascii_case("chunked")){
                let mut input=body.as_slice();let mut decoded=Vec::new();
                loop{
                    let end=input.windows(2).position(|p|p==b"\r\n").unwrap();
                    let n=usize::from_str_radix(std::str::from_utf8(&input[..end]).unwrap().split(';').next().unwrap(),16).unwrap();
                    input=&input[end+2..];if n==0{break;}
                    decoded.extend_from_slice(&input[..n]);assert_eq!(&input[n..n+2],b"\r\n");input=&input[n+2..];
                }
                decoded
            }else{body};
            (status,serde_json::from_slice::<Value>(&body).unwrap())
        };
        let call=|bearer:&str,session:&str,args:Value|raw_call(bearer,session,"get_item_details",args);
        let success=|args:Value|{
            let (status,r)=call(&bearer,&session,args);assert_eq!(status,200);assert_eq!(r["result"]["isError"],false,"{r}");
            let p:Value=serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            let serial=p.to_string();for secret in ["PRIVATE-ORIGINAL-BYTES","PRIVATE-OTHER-BYTES","PRIVATE-ANCHOR-SENTINEL","relative_path","DENIED-DETAIL-SENTINEL"]{assert!(!serial.contains(secret));}
            p
        };
        let reject=|(status,r):(u16,Value)|{
            assert_eq!(status,200);assert_eq!(r["result"]["isError"],true,"{r}");
            let serial=r.to_string();assert!(serial.contains("Unable to read the requested item or query."));
            for secret in ["NOTE-ONE","DENIED-DETAIL-SENTINEL","PRIVATE-ANCHOR-SENTINEL","PRIVATE-ORIGINAL-BYTES"]{assert!(!serial.contains(secret));}
        };
        let request=|kind:&str|json!({"id":id,"revision":rev,"kind":kind,"limit":1});
        let mut saved_cursor=String::new();
        for (kind,expected) in [("notes",m.notes.iter().map(|n|n.id.clone()).collect::<Vec<_>>()),("annotations",m.annotations.iter().map(|a|a.id.clone()).collect()),("attachments",m.attachments.iter().map(|a|a.id.clone()).collect())]{
            let mut args=request(kind);
            for (i,expected_id) in expected.iter().enumerate(){
                let p=success(args.clone());assert_eq!(p["total"],expected.len());assert_eq!(p["items"].as_array().unwrap().len(),1);assert_eq!(p["items"][0]["id"],*expected_id);
                if kind=="notes"&&i==1{assert_eq!(p["items"][0]["truncated"],true);assert_eq!(p["items"][0]["text"].as_str().unwrap().chars().count(),8192);}
                if kind=="annotations"{assert_eq!(p["items"][0]["text_truncated"],true);assert_eq!(p["items"][0]["comment_truncated"],false);}
                if i+1==expected.len(){assert!(p["next_cursor"].is_null());}else{
                    let cursor=p["next_cursor"].as_str().unwrap();
                    assert_eq!(cursor.len(),54);if kind=="notes"&&i==0{saved_cursor=cursor.to_owned();}
                    args["cursor"]=json!(cursor);
                }
            }
        }
        let mut args=request("notes");args["cursor"]=json!(saved_cursor);reject(call(&bearer2,&session2,args.clone()));
        for (field,value) in [("kind",json!("attachments")),("limit",json!(2)),("id",json!(other)),("revision",json!(rev+1)),("extra",json!(true)),("cursor",json!("invalid"))]{
            let mut bad=args.clone();bad[field]=value;reject(call(&bearer,&session,bad));
        }
        let mut bad=args.clone();let mut raw=URL_SAFE_NO_PAD.decode(&saved_cursor).unwrap();raw[12]^=1;bad["cursor"]=json!(URL_SAFE_NO_PAD.encode(raw));reject(call(&bearer,&session,bad));
        reject(call(&bearer,&session,json!({"id":private,"revision":2,"kind":"notes","limit":1})));
        reject(call(&bearer,&session,json!({"id":id,"revision":rev,"kind":"notes","limit":0})));
        // Reconstruct full Unicode note and annotation text, never exposing private fields.
        let text_call=|args:Value|raw_call(&bearer,&session,"get_item_text",args);
        let text_base=json!({"id":id,"revision":rev,"detail_id":m.notes[1].id,"field":"note_text","limit":4096});
        let mut text_args=text_base.clone();let mut rebuilt=String::new();let mut first_cursor=None;
        for offset in [0,4096,8192]{
            let (status,r)=text_call(text_args.clone());assert_eq!(status,200);assert_eq!(r["result"]["isError"],false,"{r}");
            let p:Value=serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(p["offset"],offset);assert_eq!(p["total"],8300);assert_eq!(p["offset_unit"],"unicode_scalar");
            rebuilt.push_str(p["text"].as_str().unwrap());
            assert!(!p.to_string().contains("relative_path"));
            if offset==8192{assert!(p["next_cursor"].is_null());}else{
                if first_cursor.is_none(){first_cursor=Some(p["next_cursor"].clone());}
                text_args["cursor"]=p["next_cursor"].clone();
            }
        }
        assert_eq!(rebuilt,m.notes[1].text);
        let mut continuation=text_base.clone();continuation["cursor"]=first_cursor.unwrap();
        reject(raw_call(&bearer2,&session2,"get_item_text",continuation.clone()));
        for (key,value) in [("field",json!("annotation_text")),("detail_id",json!(m.notes[0].id)),("limit",json!(8192)),("offset",json!(0)),("cursor",json!("invalid"))]{
            let mut invalid=continuation.clone();invalid[key]=value;reject(text_call(invalid));
        }
        let mut invalid=continuation.clone();let mut raw=URL_SAFE_NO_PAD.decode(invalid["cursor"].as_str().unwrap()).unwrap();raw[10]^=1;invalid["cursor"]=json!(URL_SAFE_NO_PAD.encode(raw));reject(text_call(invalid));
        let mut invalid=text_base.clone();invalid["offset"]=json!(8301);reject(text_call(invalid));
        let mut invalid=text_base.clone();invalid["id"]=json!(private);invalid["revision"]=json!(2);reject(text_call(invalid));
        for (field,expected) in [("annotation_text",m.annotations[0].text.as_str()),("annotation_comment",m.annotations[0].comment.as_str())]{
            let (status,r)=text_call(json!({"id":id,"revision":rev,"detail_id":m.annotations[0].id,"field":field,"limit":8192}));assert_eq!(status,200);assert_eq!(r["result"]["isError"],false);
            let p:Value=serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(p["text"],expected);assert!(p["next_cursor"].is_null());assert!(!p.to_string().contains("PRIVATE-ANCHOR-SENTINEL"));
        }
        library.add_note(&id,"NEW REVISION").unwrap();
        reject(text_call(continuation.clone()));continuation["revision"]=json!(rev+1);reject(text_call(continuation));
        reject(call(&bearer,&session,args.clone()));args["revision"]=json!(rev+1);reject(call(&bearer,&session,args));
        let next=success(json!({"id":id,"revision":rev+1,"kind":"notes","limit":1}));assert_eq!(next["total"],4);
        // Durable success audit already exists, but revocation before response must suppress bytes.
        armed.store(true,Ordering::Release);
        let late_args=json!({"id":id,"revision":rev+1,"detail_id":m.notes[0].id,"field":"note_text","limit":32});let late_bearer=bearer.clone();let late_session=session.clone();
        let task=thread::spawn(move||raw_call(&late_bearer,&late_session,"get_item_text",late_args));
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();control.revoke_all().unwrap();go_tx.send(()).unwrap();
        let (status,r)=task.join().unwrap();assert_eq!(status,401);assert!(!r.to_string().contains("NOTE-ONE"));
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="get_item_text"&&a.outcome=="release_denied"));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_attachment_bytes_denied_after_membership_change_before_release(){
        use litshop_core::{Library,Metadata};
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let mut meta=Metadata::default();meta.collections=vec!["Allowed".into()];
        let id=library.create_with_metadata("Private attachment release witness",meta.clone()).unwrap();
        let original=b"OWNED EXACT ATTACHMENT BYTES";
        let source=td.path().join("owned-release.txt");std::fs::write(&source,original).unwrap();library.add_attachment(&id,&source).unwrap();
        let m=library.load(&id).unwrap();let a=&m.attachments[0];
        let uri=format!("lit://library/{id}/{}/attachments/{}/{}/{}/0/{}",m.revision,a.id,a.version,a.sha256,original.len());
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let store=Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();
        let scope=format!("{COLLECTION_PREFIX}{} {ATTACHMENT_SCOPE}",URL_SAFE_NO_PAD.encode("Allowed"));
        let r=authorize(&state,BTreeMap::from([("client_id".into(),client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),("response_type".into(),"code".into()),("state".into(),"test".into()),("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),("resource".into(),state.resource.clone()),("scope".into(),scope)]));
        assert_eq!(status(&r),302);
        let pending=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let callback=wait_decision(&state,&pending);
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();let control=McpControl{state:state.clone()};
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();
        let worker=thread::spawn(move||run_server(state,server,stop_server));
        let auth=format!("Bearer {bearer}");
        let request=thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"resources/read","params":{"uri":uri}}).to_string()));
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(control.audit(100).unwrap().iter().any(|e|e.event=="resources/read"&&e.outcome=="success"));
        let mut moved=meta.clone();moved.collections=vec!["Private scope".into()];library.set_metadata(&id,moved).unwrap();
        go_tx.send(()).unwrap();
        let (status,_,body,_)=request.join().unwrap();
        assert_eq!(status,403);
        assert!(!String::from_utf8_lossy(&body).contains(&base64::engine::general_purpose::STANDARD.encode(original)));
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="resources/read"&&a.outcome=="release_scope_denied"));
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
    }

    #[test]
    fn public_index_union_matches_independent_scope_first_scan_and_safe_fallback(){
        use litshop_core::{Library,Metadata};
        let td=tempfile::tempdir().unwrap();let mut library=Library::open(td.path().join("library")).unwrap();
        for n in 0..260{
            let mut meta=Metadata::default();meta.collections=vec!["Private collection".into()];
            let title=if n<10{format!("A{n:03} unionNeedle mixedNeedle")}else{format!("A{n:03} unionNeedle")};
            let private=library.create_with_metadata(&title,meta).unwrap();
            if n==0 {library.add_note(&private,"isolatedexactç collision").unwrap();}
        }
        let mut allowed_ids=Vec::new();
        for n in 0..10{
            let mut meta=Metadata::default();meta.collections=vec!["Allowed collection".into()];
            if n==9 {meta.creators=vec!["İSTANBUL Élodie".into()];meta.tags=vec!["中文标记".into()];}
            let title=if n>=6{format!("Z{n:03} unionNeedle")}else{format!("Z{n:03} Source")};
            let id=library.create_with_metadata(&title,meta).unwrap();
            if n<6{library.add_note(&id,"unionNeedle mixedNeedle").unwrap();}
            if n==8{library.add_note(&id,"preisolatedexactç collisionpost").unwrap();}
            allowed_ids.push(id);
        }
        let mut hidden=Metadata::default();hidden.collections=vec!["Allowed collection".into()];
        hidden.extra.insert("opaque".into(),"unionNeedle forgedPublicNeedle".into());
        let hidden_id=library.create_with_metadata("Z999 hidden-only",hidden).unwrap();
        let state=make_state(library.root(),"127.0.0.1:34534".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let reader=LibraryReader::open(library.root()).unwrap();
        let full=Capability::library();
        let scoped=parse_capability(library.root(),&format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed collection"))).unwrap();
        for q in ["unionNeedle","mixedNeedle","forgedPublicNeedle"]{
            let terms=q.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
            let optimized=indexed_visible_search(&state,&reader,&full,q,&terms,&mut ScopeRelease::default()).unwrap().expect("actual public index must be ready, not fallback");
            let independent=search_scan_with_witness(&state,&full,q,&mut ScopeRelease::default()).unwrap();
            assert_eq!(optimized,independent,"public union exact oracle {q}");
            assert_eq!(search(&state,&full,q).unwrap(),independent);
        }
        let visible=search(&state,&scoped,"unionNeedle").unwrap();
        assert_eq!(visible["items"].as_array().unwrap().iter().map(|x|x["id"].as_str().unwrap()).collect::<Vec<_>>(),allowed_ids.iter().map(String::as_str).collect::<Vec<_>>());
        let exact_scoped=indexed_visible_search(&state,&reader,&scoped,"unionNeedle",&["unionneedle".into()],&mut ScopeRelease::default()).unwrap().expect("scoped public projection ready");
        assert_eq!(exact_scoped,visible);
        assert_eq!(exact_scoped,search_scan_with_witness(&state,&scoped,"unionNeedle",&mut ScopeRelease::default()).unwrap());
        // An out-of-scope exact FTS source hit may not suppress an approved
        // substring hit by changing source mode. Unicode metadata lower and
        // field-wise AND retain exact behavior under restricted projection.
        for (query,wanted) in [("isolatedexactç collision",&allowed_ids[8]),("i̇stanbul 中文",&allowed_ids[9])]{
            assert_eq!(search(&state,&scoped,query).unwrap()["items"][0]["id"],*wanted);
            assert_eq!(search(&state,&scoped,query).unwrap(),search_scan_with_witness(&state,&scoped,query,&mut ScopeRelease::default()).unwrap());
        }
        let expected=search_scan_with_witness(&state,&full,"mixedNeedle",&mut ScopeRelease::default()).unwrap();
        // Corrupt only the disposable public projection of this private
        // synthetic fixture; readiness trigger must prevent candidate use.
        let db=rusqlite::Connection::open(library.root().join("library.sqlite")).unwrap();
        db.execute("UPDATE public_metadata_items SET fields_json=? WHERE unit_id=?",rusqlite::params![r#"["forgedpublicneedle"]"#,hidden_id]).unwrap();
        drop(db);
        assert!(indexed_visible_search(&state,&reader,&full,"mixedNeedle",&["mixedneedle".into()],&mut ScopeRelease::default()).unwrap().is_none());
        assert_eq!(search(&state,&full,"mixedNeedle").unwrap(),expected);
        assert_eq!(search(&state,&full,"forgedPublicNeedle").unwrap()["items"],json!([]));
    }

    #[test]
    fn scoped_public_source_prefilter_never_loads_unapproved_manifests(){
        use litshop_core::{Library,Metadata};
        let td=tempfile::tempdir().unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let outside=library.create_with_metadata("A scopedPublicNeedle",Metadata{collections:vec!["Private".into()],..Default::default()}).unwrap();
        library.add_note(&outside,"scopedSourceNeedle").unwrap();
        let moved=library.create_with_metadata("B scopedPublicNeedle",Metadata{collections:vec!["Allowed".into()],..Default::default()}).unwrap();
        library.add_note(&moved,"scopedSourceNeedle").unwrap();
        let inside=library.create_with_metadata("Z scopedPublicNeedle",Metadata{collections:vec!["Allowed".into()],..Default::default()}).unwrap();
        library.add_note(&inside,"prescopedSourceNeedlepost").unwrap();
        let state=make_state(library.root(),"127.0.0.1:34534".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let scope=parse_capability(library.root(),&format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"))).unwrap();
        assert!(scope.approved_ids.contains(&moved)&&scope.approved_ids.contains(&inside)&&!scope.approved_ids.contains(&outside));
        library.set_metadata(&moved,Metadata{collections:vec!["Private".into()],..Default::default()}).unwrap();
        // New arrivals must not enter a previous approval snapshot.
        let newcomer=library.create_with_metadata("C scopedPublicNeedle",Metadata{collections:vec!["Allowed".into()],..Default::default()}).unwrap();
        library.add_note(&newcomer,"scopedSourceNeedle").unwrap();
        // Prove scope before manifest hydration by temporarily withholding
        // every out-of-scope synthetic candidate unit, leaving its committed
        // disposable index intact. No production corruption is involved.
        let mut withheld=Vec::new();
        for id in [&outside,&moved,&newcomer]{
            // Withhold the packed native authority bytes without changing
            // the root units directory's generation identity; an unrelated
            // physical library replacement must still deny late release.
            let path=library.root().join("units").join(id).join("unit.meta");
            let original=std::fs::read(&path).unwrap();
            std::fs::write(&path,b"synthetic unavailable native manifest").unwrap();
            withheld.push((path,original));
        }
        let reader=LibraryReader::open(library.root()).unwrap();
        for query in ["scopedPublicNeedle","scopedSourceNeedle"]{
            let mut witness=ScopeRelease::default();
            let result=indexed_visible_search(&state,&reader,&scope,query,&[query.to_lowercase()],&mut witness).unwrap().expect("exact scoped candidate DB remains available");
            assert_eq!(result["items"],json!([{"id":inside,"title":"Z scopedPublicNeedle"}]));
            assert!(witness.current(&state,&scope));
        }
        for (path,original) in withheld{std::fs::write(path,original).unwrap();}
    }

    #[test]
    fn scoped_request_local_streams_reuse_exact_source_exhaustion_and_merge_order(){
        use litshop_core::{Library,Metadata};
        let td=tempfile::tempdir().unwrap();let mut library=Library::open(td.path().join("library")).unwrap();
        let mut wanted=Vec::new();
        for n in 0..27{
            let title=if n==3||n==17{format!("Owned {n:03} source")}else{format!("Owned {n:03} mergeNeedle")};
            let id=library.create_with_metadata(&title,Metadata{collections:vec!["Allowed".into()],..Default::default()}).unwrap();
            if n==3||n==17||n==8{library.add_note(&id,"mergeNeedle").unwrap();}
            wanted.push(json!({"id":id,"title":title}));
        }
        let private=library.create_with_metadata("Private mergeNeedle",Metadata{collections:vec!["Private".into()],..Default::default()}).unwrap();
        library.add_note(&private,"mergeNeedle").unwrap();
        let cap=parse_capability(library.root(),&format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed"))).unwrap();
        let state=make_state(library.root(),"127.0.0.1:34534".parse().unwrap(),Arc::new(|_|false)).unwrap();
        let reader=LibraryReader::open(library.root()).unwrap();
        phase_profile::begin_fetch_counts();
        let mut witness=ScopeRelease::default();
        let actual=indexed_visible_search_page_size(&state,&reader,&cap,"mergeNeedle",&mut witness,5).unwrap().unwrap();
        let (meta_pages,source_pages)=phase_profile::end_fetch_counts();
        assert_eq!(actual["items"],json!(wanted));
        assert_eq!(meta_pages,5,"25 metadata results, bounded page5");
        assert_eq!(source_pages,1,"3 source results, exact exhaustion reused");
        assert_eq!(witness.metadata_proofs.len(),24,"24 genesis metadata hits carry exact native proofs");
        assert_eq!(witness.items.len(),3,"source-only and later revisions retain full late verification");
        assert!(witness.current(&state,&cap));
        assert_eq!(actual,search_scan_with_witness(&state,&cap,"mergeNeedle",&mut ScopeRelease::default()).unwrap());
        // A distinct request starts fresh, not from the preceding request's
        // source exhaustion or approval state.
        phase_profile::begin_fetch_counts();
        let again=indexed_visible_search_page_size(&state,&reader,&cap,"absentNeedle",&mut ScopeRelease::default(),5).unwrap().unwrap();
        assert_eq!(again["items"],json!([]));assert_eq!(phase_profile::end_fetch_counts(),(1,1));
    }
    #[test]
    fn restricted_search_merge_order_matches_native_sqlite_nocase(){
        let db=rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE test(title TEXT,id TEXT)").unwrap();
        let mut rows=vec![("A\0x","b"),("a\0y","a"),("a\0long","c"),("Ab","z"),("A","r"),("a\0","s"),("É","d"),("é","e"),("B","f"),("a","g")];
        for (title,id) in &rows{db.execute("INSERT INTO test VALUES(?,?)",rusqlite::params![title,id]).unwrap();}
        let mut stmt=db.prepare("SELECT id FROM test ORDER BY title COLLATE NOCASE,id").unwrap();
        let expected=stmt.query_map([],|r|r.get::<_,String>(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap();
        rows.sort_by(|a,b|sqlite_title_key(a.0).cmp(&sqlite_title_key(b.0)).then(a.1.cmp(b.1)));
        assert_eq!(rows.into_iter().map(|(_,id)|id.to_owned()).collect::<Vec<_>>(),expected);
    }

    #[test]
    fn actual_http_search_excludes_protected_metadata_membership_but_keeps_authorized_source_matches(){
        use litshop_core::{Library,Metadata};use std::net::TcpListener;
        let td=tempfile::tempdir().unwrap();let mut library=Library::open(td.path().join("library")).unwrap();
        let private=library.create("Private source item").unwrap();
        library.add_note(&private,"credentialURLneedle actual private text").unwrap();
        let mut hidden=Metadata::default();
        hidden.collections=vec!["Allowed scope".into(),"HiddenScopeNeedle".into()];
        hidden.tags=vec!["visibleFacet".into()];
        hidden.url=Some("https://example.invalid/paper?%61ccess_token=credentialURLneedle#ref".into());
        hidden.extra.insert("opaque-private".into(),"opaqueMetadataNeedle".into());
        hidden.extra.insert("lit.compat.relations.v1".into(),json!({"dc:relation":[format!("lit://items/{private}")]}).to_string());
        let protected=library.create_with_metadata("Protected bibliographic item",hidden).unwrap();
        let mut public=Metadata::default();public.collections=vec!["Allowed scope".into()];
        public.url=Some("https://example.invalid/?q=ordinaryVisibleNeedle#ref".into());
        let source_id=library.create_with_metadata("Authorized source item",public).unwrap();
        library.add_note(&source_id,"credentialURLneedle genuine approved source text").unwrap();
        let file=td.path().join("owned.txt");std::fs::write(&file,"attachmentOnlyNeedle").unwrap();library.add_attachment(&source_id,&file).unwrap();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let mutation_calls=Arc::new(AtomicUsize::new(0));let called=mutation_calls.clone();
        Arc::get_mut(&mut state).unwrap().mutator=Some(Arc::new(move|_|{called.fetch_add(1,Ordering::AcqRel);bail!("Unexpected native mutation request")}));
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap()).unwrap();
        let scoped_client=reg(&state);let verifier=secret();
        let scope=format!("{COLLECTION_PREFIX}{} {WRITE_METADATA}",URL_SAFE_NO_PAD.encode("Allowed scope"));
        let r=authorize(&state,BTreeMap::from([("client_id".into(),scoped_client.clone()),("redirect_uri".into(),"http://127.0.0.1:34535/callback".into()),("response_type".into(),"code".into()),("state".into(),"test".into()),("code_challenge_method".into(),"S256".into()),("code_challenge".into(),challenge(&verifier)),("resource".into(),state.resource.clone()),("scope".into(),scope)]));
        assert_eq!(status(&r),302);
        let p=location(&r).query_pairs().find(|(k,_)|k=="request_id").unwrap().1.into_owned();
        let code=wait_decision(&state,&p).query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&scoped_client,&code,&verifier));
        let scoped=token["access_token"].as_str().unwrap().to_owned();
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());let server=tiny_http::Server::http(addr).unwrap();
        let runner=thread::spawn(move||run_server(state,server,stop_server));
        let (full,full_session)=bench_http_oauth(addr);
        let auth=format!("Bearer {scoped}");
        let (_,headers,_,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth)],&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":MCP_VERSION,"clientInfo":{"name":"Scoped client","version":"1"},"capabilities":{}}}).to_string());
        let scoped_session=headers["mcp-session-id"].clone();
        let queries=[
            ("credentialURLneedle",vec![source_id.clone(),private.clone()],vec![source_id.clone()]),
            ("opaqueMetadataNeedle",vec![],vec![]),
            (private.as_str(),vec![],vec![]),
            ("HiddenScopeNeedle",vec![protected.clone()],vec![]),
            ("Protected visibleFacet",vec![protected.clone()],vec![protected.clone()]),
            ("ordinaryVisibleNeedle",vec![source_id.clone()],vec![source_id.clone()]),
            ("attachmentOnlyNeedle",vec![source_id.clone()],vec![source_id.clone()]),
        ];
        for (n,(query,want_full,want_scoped)) in queries.iter().enumerate(){
            let (full_items,_)=bench_http_search(addr,&full,&full_session,query,100+n);
            assert_eq!(full_items.into_iter().map(|(id,_)|id).collect::<Vec<_>>(),*want_full,"full query {query}");
            let (scoped_items,_)=bench_http_search(addr,&scoped,&scoped_session,query,200+n);
            assert_eq!(scoped_items.into_iter().map(|(id,_)|id).collect::<Vec<_>>(),*want_scoped,"scoped query {query}");
        }
        // Public item projection never reveals the protected URL or opaque
        // value. Membership search must not act as an alternate oracle.
        let (status,_,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("Mcp-Session-Id",&scoped_session),("MCP-Protocol-Version",MCP_VERSION)],&json!({"jsonrpc":"2.0","id":301,"method":"tools/call","params":{"name":"get_item","arguments":{"id":protected}}}).to_string());
        assert_eq!(status,200);
        let text=String::from_utf8_lossy(&body);assert!(!text.contains("credentialURLneedle")&&!text.contains("opaqueMetadataNeedle")&&!text.contains("HiddenScopeNeedle"));
        for (target,revision,url) in [(&protected,library.load(&protected).unwrap().revision,Value::Null),
            (&source_id,library.load(&source_id).unwrap().revision,json!("https://example.invalid/?token=unsafeNewCredential"))]{
            let (status,_,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth),("Mcp-Session-Id",&scoped_session),("MCP-Protocol-Version",MCP_VERSION)],&json!({"jsonrpc":"2.0","id":302,"method":"tools/call","params":{"name":"update_item","arguments":{"id":target,"expected_revision":revision,"fields":{"url":url}}}}).to_string());
            assert_eq!(status,200);assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["result"]["isError"],true);
        }
        assert_eq!(mutation_calls.load(Ordering::Acquire),0);
        assert!(library.load(&protected).unwrap().metadata.url.unwrap().contains("credentialURLneedle"));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_live_library_replacement_cannot_inherit_active_grant(){
        use litshop_core::Library;
        use std::net::TcpListener;
        use std::sync::mpsc;
        let td=tempfile::tempdir().unwrap();
        let root=td.path().join("library");
        let replacement=td.path().join("replacement");
        let former=td.path().join("former");
        {
            let mut old=Library::open(&root).unwrap();
            old.create("Authorized prior research").unwrap();
            let mut new=Library::open(&replacement).unwrap();
            new.create("PRIVATE replacement library research").unwrap();
        }
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(&root,addr,Arc::new(|_|true)).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),&root,&state.origin).unwrap()).unwrap();
        // Simulate a misplaced backup that even copied the marker: the active
        // guard compares physical root/file identity as well as marker bytes.
        std::fs::create_dir_all(replacement.join("device")).unwrap();
        std::fs::copy(root.join("device/mcp-library-id"),replacement.join("device/mcp-library-id")).unwrap();
        let marker=std::fs::read_to_string(root.join("device/mcp-library-id")).unwrap();
        let (ready_tx,ready_rx)=mpsc::sync_channel(1);let (go_tx,go_rx)=mpsc::sync_channel(1);
        let go_rx=Mutex::new(go_rx);
        Arc::get_mut(&mut state).unwrap().release_hook=Some(Arc::new(move||{
            ready_tx.send(()).unwrap();go_rx.lock().unwrap().recv_timeout(Duration::from_secs(10)).unwrap();
        }));
        let client=reg(&state);let verifier=secret();
        let p=auth(&state,&client,&verifier);
        let code=wait_decision(&state,&p).query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let token=data(exchange(&state,&client,&code,&verifier));
        let bearer=token["access_token"].as_str().unwrap().to_owned();
        let control=McpControl{state:state.clone()};
        // A second native code is issued, but left unexchanged until the
        // identity changes; it must not issue a token in the new library.
        let p=auth(&state,&client,&verifier);
        let unexchanged=wait_decision(&state,&p).query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let server_state=state.clone();
        let runner=thread::spawn(move||run_server(server_state,server,stop_server));
        let auth_header=format!("Bearer {bearer}");
        let raw_query=json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"research"}}}).to_string();
        let auth_for_client=auth_header.clone();let query=raw_query.clone();
        let requester=thread::spawn(move||bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth_for_client)],&query));
        ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(control.audit(100).unwrap().iter().any(|a|a.event=="search_library"&&a.outcome=="success"));
        std::fs::rename(&root,&former).unwrap();std::fs::rename(&replacement,&root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("device/mcp-library-id")).unwrap(),marker);
        go_tx.send(()).unwrap();
        let (status,_,body,_)=requester.join().unwrap();assert_eq!(status,401);
        let wire=String::from_utf8_lossy(&body);assert!(!wire.contains("Authorized prior research")&&!wire.contains("PRIVATE replacement")&&!wire.contains(&marker));
        let (status,_,body,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth_header)],&raw_query);
        assert_eq!(status,401);assert!(!String::from_utf8_lossy(&body).contains("PRIVATE replacement"));
        assert_eq!(exchange(&state,&client,&unexchanged,&verifier).status_code().0,503);
        let audit=control.audit(100).unwrap();
        assert_eq!(audit.iter().filter(|a|a.event=="library_identity_changed").count(),1);
        assert!(!serde_json::to_string(&audit).unwrap().contains(&marker));
        // Even restoring the original path does not reactivate a faulted
        // process. Native restart is required.
        std::fs::rename(&root,&replacement).unwrap();std::fs::rename(&former,&root).unwrap();
        assert_eq!(bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&auth_header)],&raw_query).0,401);
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }

    #[test]
    fn actual_http_token_issuance_detects_changed_marker_before_any_data_call(){
        use litshop_core::Library;use std::net::TcpListener;
        let td=tempfile::tempdir().unwrap();let library=Library::open(td.path().join("library")).unwrap();
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap()).unwrap();
        let client=reg(&state);let verifier=secret();let p=auth(&state,&client,&verifier);
        let code=wait_decision(&state,&p).query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let state_server=state.clone();
        let worker=thread::spawn(move||run_server(state_server,server,stop_server));
        let changed=secret();std::fs::write(library.root().join("device/mcp-library-id"),&changed).unwrap();
        let mut form=url::form_urlencoded::Serializer::new(String::new());
        form.extend_pairs([("grant_type","authorization_code"),("client_id",&client),("redirect_uri","http://127.0.0.1:34535/callback"),("resource",&state.resource),("code",&code),("code_verifier",&verifier)]);
        let (status,_,body,_)=bench_http(addr,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&form.finish());
        assert_eq!(status,503);
        let wire=String::from_utf8_lossy(&body);assert!(!wire.contains("access_token")&&!wire.contains(&changed));
        let a=state.auth.lock().unwrap();assert!(a.is_faulted()&&a.tokens.is_empty()&&a.codes.is_empty());
        assert!(a.store.as_ref().unwrap().audits(100).unwrap().iter().any(|e|e.event=="library_identity_changed"));drop(a);
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
    }

    #[test]
    #[ignore="actual loopback marker overhead phase probe; report environment contention separately"]
    fn profile_live_library_identity_http_cost(){
        use litshop_core::Library;use std::net::TcpListener;
        let td=tempfile::tempdir().unwrap();let mut library=Library::open(td.path().join("library")).unwrap();
        for i in 0..20{let title=format!("Exact marker profile research {i:02}");library.create(&title).unwrap();}
        // Query oracle uses native keyset ordering, independent of HTTP.
        let reader=LibraryReader::open(library.root()).unwrap();
        let expected=reader.search_page("marker profile",None,100).unwrap().items.into_iter().map(|i|(i.id,i.title)).collect::<Vec<_>>();
        assert_eq!(expected.len(),20);
        let addr=TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(library.root(),addr,Arc::new(|_|true)).unwrap();
        let probe:phase_profile::Probe=Arc::new(Mutex::new(vec![]));
        Arc::get_mut(&mut state).unwrap().profile=Some(probe.clone());
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),library.root(),&state.origin).unwrap()).unwrap();
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();
        struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
        let _guard=Stopper(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let state_server=state.clone();
        let worker=thread::spawn(move||run_server(state_server,server,stop_server));
        let (bearer,session)=bench_http_oauth(addr);
        let mut phases=BTreeMap::<String,Vec<u64>>::new();
        for i in 1..=110{
            let request_id=i+100;
            let (actual,client)=bench_http_search(addr,&bearer,&session,"marker profile",request_id);
            assert_eq!(actual,expected);
            let deadline=Instant::now()+Duration::from_secs(2);
            let trace=loop{
                if let Some(t)=probe.lock().unwrap().pop(){if t.get("rpc_id")==Some(&(request_id as u64)){break t;}}
                assert!(Instant::now()<deadline);thread::yield_now();
            };
            if i>10{
                let mut total=0;
                for name in ["library_identity_admission","library_identity_pre_read","library_identity_release"]{
                    let ns=trace[name];total+=ns;phases.entry(name.into()).or_default().push(ns);
                }
                phases.entry("library_identity_total".into()).or_default().push(total);
                phases.entry("client_http_roundtrip".into()).or_default().push(client["client_http_roundtrip"]);
            }
        }
        stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
        let report=phases.into_iter().map(|(k,mut v)|{v.sort_unstable();(k,json!({"samples":v.len(),"p50_ns":v[49],"p95_ns":v[94],"max_ns":v[99]}))}).collect::<BTreeMap<_,_>>();
        println!("MCP_IDENTITY_HTTP_PROFILE {}",json!({"boundary":"actual 100 warm loopback HTTP requests, 20 exact results each, native OAuth + session + durable audit + exact marker/root/file validation before admission/read/release; debug build, contended workload; no comparison ratio","phases":report}));
    }

    fn bench_ns(start:Instant)->u64{start.elapsed().as_nanos().min(u64::MAX as u128) as u64}
    fn bench_http(addr:SocketAddr,method:&str,path:&str,headers:&[(&str,&str)],body:&str)->(u16,HashMap<String,String>,Vec<u8>,phase_profile::Trace){
        use std::io::{Read,Write};use std::net::TcpStream;
        let total=Instant::now();
        let t=Instant::now();let mut conn=TcpStream::connect_timeout(&addr,Duration::from_secs(3)).unwrap();
        let mut timings=phase_profile::Trace::new();
        timings.insert("client_connect".into(),bench_ns(t));
        conn.set_read_timeout(Some(Duration::from_secs(15))).unwrap();conn.set_write_timeout(Some(Duration::from_secs(15))).unwrap();
        let t=Instant::now();
        let mut wire=format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nConnection: close\r\n",body.len());
        use std::fmt::Write as _;
        for (k,v) in headers {write!(wire,"{k}: {v}\r\n").unwrap();}
        write!(wire,"\r\n{body}").unwrap();
        conn.write_all(wire.as_bytes()).unwrap();conn.flush().unwrap();
        timings.insert("client_encode_write".into(),bench_ns(t));
        let t=Instant::now();let mut raw=Vec::new();let split=loop{
            let mut buf=[0u8;4096];let n=conn.read(&mut buf).unwrap_or_else(|e|panic!("HTTP response header {method} {}: {e}",path.split('?').next().unwrap_or("/")));assert!(n>0,"no HTTP response header");raw.extend_from_slice(&buf[..n]);
            if let Some(split)=raw.windows(4).position(|x|x==b"\r\n\r\n"){break split;}assert!(raw.len()<65536,"oversized response header");
        };
        timings.insert("client_response_headers".into(),bench_ns(t));
        let t=Instant::now();conn.read_to_end(&mut raw).unwrap();
        timings.insert("client_remaining_body".into(),bench_ns(t));
        let t=Instant::now();let headers=std::str::from_utf8(&raw[..split]).unwrap();
        let mut lines=headers.lines();let status:u16=lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
        let fields=lines.filter_map(|x|x.split_once(':')).map(|(k,v)|(k.to_ascii_lowercase(),v.trim().to_owned())).collect();
        let body=raw.split_off(split+4);timings.insert("client_http_header_parse".into(),bench_ns(t));
        timings.insert("client_http_without_json".into(),bench_ns(total));
        (status,fields,body,timings)
    }
    fn bench_http_search(addr:SocketAddr,bearer:&str,session:&str,query:&str,id:usize)->(Vec<(String,String)>,phase_profile::Trace){
        let start=Instant::now();
        let t=Instant::now();let body=json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"search_library","arguments":{"query":query}}}).to_string();
        let request_json=bench_ns(t);
        let authorization=format!("Bearer {bearer}");
        let (status,_,response,mut timings)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&authorization),("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",session)],&body);
        assert_eq!(status,200);
        let t=Instant::now();let v:Value=serde_json::from_slice(&response).unwrap();
        assert_eq!(v["id"],id);assert_eq!(v["result"]["isError"],false);
        timings.insert("client_outer_json_parse".into(),bench_ns(t));
        let t=Instant::now();let p:Value=serde_json::from_str(v["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        let items=p["items"].as_array().unwrap().iter().map(|i|(i["id"].as_str().unwrap().to_owned(),i["title"].as_str().unwrap().to_owned())).collect::<Vec<_>>();
        timings.insert("client_nested_json_parse_projection".into(),bench_ns(t));
        timings.insert("client_request_json".into(),request_json);
        timings.insert("client_http_roundtrip".into(),bench_ns(start));
        (items,timings)
    }
    fn bench_encode(pairs:&[(&str,&str)])->String{url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs.iter().copied()).finish()}
    fn bench_http_oauth(addr:SocketAddr)->(String,String){bench_http_oauth_scope(addr,READ_SCOPE)}
    fn bench_http_oauth_scope(addr:SocketAddr,scope:&str)->(String,String){
        let origin=format!("http://{addr}");let resource=format!("{origin}/mcp");
        let redirect="http://127.0.0.1:38444/callback";
        let (status,_,r,_)=bench_http(addr,"POST","/oauth/register",&[("Content-Type","application/json")],&json!({"client_name":"Synthetic phase profile","redirect_uris":[redirect],"token_endpoint_auth_method":"none","application_type":"native","grant_types":["authorization_code"]}).to_string());
        assert_eq!(status,201);
        let r:Value=serde_json::from_slice(&r).unwrap();let client=r["client_id"].as_str().unwrap();
        let verifier=secret();let pkce=challenge(&verifier);
        let query=bench_encode(&[("client_id",client),("redirect_uri",redirect),("response_type","code"),("state","synthetic-profile"),("resource",&resource),("scope",scope),("code_challenge_method","S256"),("code_challenge",&pkce)]);
        let (status,h,_,_)=bench_http(addr,"GET",&format!("/oauth/authorize?{query}"),&[],"");assert_eq!(status,302);
        let pending=Url::parse(&h["location"]).unwrap();assert_eq!(pending.origin().ascii_serialization(),origin);
        let pending_path=format!("{}?{}",pending.path(),pending.query().unwrap());
        let deadline=Instant::now()+PREPARATION_TTL+Duration::from_secs(15);
        let callback=loop{assert!(Instant::now()<deadline,"native scope preparation/approval timeout");let (status,h,_,_)=bench_http(addr,"GET",&pending_path,&[],"");if status==302{break Url::parse(&h["location"]).unwrap();}assert_eq!(status,200);thread::sleep(Duration::from_millis(20));};
        assert!(callback.as_str().starts_with(redirect));
        assert!(callback.query_pairs().any(|(k,v)|k=="iss"&&v==origin));
        assert!(callback.query_pairs().any(|(k,v)|k=="state"&&v=="synthetic-profile"));
        let code=callback.query_pairs().find(|(k,_)|k=="code").unwrap().1.into_owned();
        let form=bench_encode(&[("client_id",client),("redirect_uri",redirect),("resource",&resource),("grant_type","authorization_code"),("code",&code),("code_verifier",&verifier)]);
        let (status,_,r,_)=bench_http(addr,"POST","/oauth/token",&[("Content-Type","application/x-www-form-urlencoded")],&form);assert_eq!(status,200);
        let r:Value=serde_json::from_slice(&r).unwrap();assert_eq!(r["scope"],scope);let bearer=r["access_token"].as_str().unwrap().to_owned();
        let authorization=format!("Bearer {bearer}");
        let init=json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":MCP_VERSION,"clientInfo":{"name":"Synthetic phase profile","version":"1"},"capabilities":{}}}).to_string();
        let (status,h,r,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&authorization),("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MCP_VERSION)],&init);assert_eq!(status,200);
        let r:Value=serde_json::from_slice(&r).unwrap();assert_eq!(r["result"]["protocolVersion"],MCP_VERSION);
        let session=h["mcp-session-id"].clone();
        let (status,_,_,_)=bench_http(addr,"POST","/mcp",&[("Content-Type","application/json"),("Authorization",&authorization),("Accept","application/json, text/event-stream"),("MCP-Protocol-Version",MCP_VERSION),("Mcp-Session-Id",&session)],r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);assert_eq!(status,202);
        (bearer,session)
    }
    struct BenchStop(Arc<AtomicBool>);
    impl Drop for BenchStop{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
    fn bench_group_server(root:&Path,base:&Path,disable:bool,full:bool,fault_outcome:bool)
        ->(Arc<ServerState>,SocketAddr,Arc<AtomicBool>,std::thread::JoinHandle<Result<()>>)
    {
        let socket=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=socket.local_addr().unwrap();drop(socket);
        let mut state=make_state(root,addr,Arc::new(|_|true)).unwrap();
        let config=Arc::get_mut(&mut state).unwrap();
        config.disable_read_group=disable;
        // Explicit test-only route for deterministic actual HTTP group outcome failure.
        config.force_read_group=fault_outcome;
        let store=Store::open(base,root,&state.origin).unwrap();
        if full{store.seed_full_audit_for_profile().unwrap();}
        if fault_outcome{
            let conn=store.group_connection().unwrap();
            conn.execute_batch("CREATE TRIGGER deny_read_outcome BEFORE INSERT ON audit WHEN NEW.event='search_library' AND NEW.outcome='success' BEGIN SELECT RAISE(ABORT,'synthetic outcome fault'); END;").unwrap();
        }
        *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
        let server=tiny_http::Server::http(addr).unwrap();
        let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();let state_server=state.clone();
        let runner=thread::spawn(move||run_server(state_server,server,stop_server));
        (state,addr,stop,runner)
    }
    fn concurrent_bench_search(addr:SocketAddr,bearer:&str,session:&str,queries:&[(&str,&Vec<(String,String)>)],first_rpc_id:usize)->(Vec<u64>,u64){
        let barrier=std::sync::Barrier::new(queries.len());
        let started=Instant::now();
        let times=thread::scope(|scope|{
            let handles:Vec<_>=queries.iter().enumerate().map(|(i,(query,oracle))|{
                let b=&barrier;
                scope.spawn(move||{
                    b.wait();
                    let (items,timing)=bench_http_search(addr,bearer,session,query,first_rpc_id+i);
                    assert_eq!(&items,*oracle);
                    timing["client_http_roundtrip"]
                })
            }).collect();
            handles.into_iter().map(|h|h.join().unwrap()).collect::<Vec<_>>()
        });
        (times,bench_ns(started))
    }
    #[test]
    fn actual_concurrent_http_grouped_read_receipts_and_fail_closed(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let title="Private audited group fixture";let id=lib.create(title).unwrap();
        let oracle=vec![(id,title.to_owned())];
        let (state,addr,stop,runner)=bench_group_server(lib.root(),&td.path().join("group"),false,true,false);
        let _guard=BenchStop(stop.clone());
        let (bearer,session)=bench_http_oauth(addr);
        let single=bench_http_search(addr,&bearer,&session,"group fixture",1);
        assert_eq!(single.0,oracle);
        assert_eq!(state.read_audit.get().unwrap().stats(),(0,0,0));
        let queries=vec![("group fixture",&oracle);8];
        concurrent_bench_search(addr,&bearer,&session,&queries,2);
        let group=state.read_audit.get().unwrap();
        let (commits,records,max_batch)=group.stats();
        assert!(records>0&&records<=16&&commits>0&&commits<=records&&max_batch>=1&&max_batch<=16);
        let control=McpControl{state:state.clone()};
        let a=state.auth.lock().unwrap();
        let s=a.store.as_ref().unwrap();
        assert_eq!(s.profile_event_count("search_library","request").unwrap(),9);
        assert_eq!(s.profile_event_count("search_library","success").unwrap(),9);
        assert_eq!(s.profile_audit_count().unwrap(),10000);
        assert_eq!(s.profile_integrity().unwrap(),"ok");drop(a);
        control.revoke_all().unwrap();
        let authorization=format!("Bearer {bearer}");
        let body=json!({"jsonrpc":"2.0","id":99,"method":"tools/call","params":{"name":"search_library","arguments":{"query":"group fixture"}}}).to_string();
        let (status,_,r,_)=bench_http(addr,"POST","/mcp",&[("Authorization",&authorization),("Content-Type","application/json"),("Mcp-Session-Id",&session)],&body);
        assert_eq!(status,401);assert!(!String::from_utf8_lossy(&r).contains(title));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();

        let (state,addr,stop,runner)=bench_group_server(lib.root(),&td.path().join("fault"),false,false,true);
        let _guard=BenchStop(stop.clone());
        let (bearer,session)=bench_http_oauth(addr);
        let authorization=format!("Bearer {bearer}");
        let (status,_,r,_)=bench_http(addr,"POST","/mcp",&[("Authorization",&authorization),("Content-Type","application/json"),("Mcp-Session-Id",&session)],&body);
        assert_eq!(status,503);assert!(!String::from_utf8_lossy(&r).contains(title));
        let a=state.auth.lock().unwrap();assert!(a.is_faulted());
        let store=a.store.as_ref().unwrap();
        assert_eq!(store.profile_event_count("search_library","request").unwrap(),1);
        assert_eq!(store.profile_event_count("search_library","success").unwrap(),0);
        assert_eq!(store.profile_integrity().unwrap(),"ok");drop(a);
        let (status,_,r,_)=bench_http(addr,"POST","/mcp",&[("Authorization",&authorization),("Content-Type","application/json"),("Mcp-Session-Id",&session)],&body);
        assert_eq!(status,401);assert!(!String::from_utf8_lossy(&r).contains(title));
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
    }
    // Actual HTTP, same fixture and same FULL durable ledger, bounded
    // synchronous grouped receipts vs primary per-record comparator.
    #[test]
    #[ignore]
    fn profile_concurrent_grouped_read_audit_http(){
        use litshop_core::Library;
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let mut all=vec![];
        for i in 0..50{let title=format!("Report {i:03} {}",if i==0{"rare"}else if i<20{"group"}else{"other"});let id=lib.create(&title).unwrap();all.push((id,title));}
        all.sort_by(|a,b|a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        let queries=["rare","group","missing"];
        let expected:Vec<_>=queries.iter().map(|q|all.iter().filter(|(_,t)|t.contains(q)).cloned().collect::<Vec<_>>()).collect();
        assert_eq!(expected.iter().map(Vec::len).collect::<Vec<_>>(),vec![1,19,0]);
        if let Some(dir)=std::env::var_os("LIT_MCP_GROUP_PROFILE_BARRIER"){
            let dir=PathBuf::from(dir);std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("ready"),b"50-unit fixture ready").unwrap();
            let until=Instant::now()+Duration::from_secs(20*60);
            while !dir.join("go").is_file(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(200));}
        }
        let rounds=std::env::var("LIT_MCP_GROUP_PROFILE_ROUNDS").ok().and_then(|v|v.parse::<usize>().ok()).unwrap_or(32).clamp(4,100);
        let warmup=4;
        let mut reports=Vec::new();
        // Alternating mode order across fresh/full ledger conditions.
        for (disable,full) in [(true,false),(false,false),(false,true),(true,true)]{
            let mode=if disable{"serial"}else{"grouped"};
            let tag=format!("{mode}-{}",if full{"full"}else{"fresh"});
            let (state,addr,stop,runner)=bench_group_server(lib.root(),&td.path().join(&tag),disable,full,false);
            let _guard=BenchStop(stop.clone());
            let (bearer,session)=bench_http_oauth(addr);
            let before=state.auth.lock().unwrap().store.as_ref().unwrap().profile_audit_count().unwrap();
            let mut request_id=1;let mut samples=Vec::new();
            for concurrency in if full{[8,1]}else{[1,8]}{
                let mut wall=Vec::new();let mut latencies=Vec::new();
                let before_stats=state.read_audit.get().map(|g|g.stats()).unwrap_or((0,0,0));
                for r in 0..rounds+warmup{
                    let calls:Vec<_>=(0..concurrency).map(|i|{let qi=(r+i)%queries.len();(queries[qi],&expected[qi])}).collect();
                    let (times,elapsed)=concurrent_bench_search(addr,&bearer,&session,&calls,request_id);
                    request_id+=concurrency;
                    if r>=warmup{wall.push(elapsed);latencies.extend(times);}
                }
                let after_stats=state.read_audit.get().map(|g|g.stats()).unwrap_or((0,0,0));
                let total_records=2*(rounds+warmup)*concurrency;
                let grouped_records=after_stats.1-before_stats.1;
                assert!(grouped_records<=total_records);
                if disable||concurrency==1{assert_eq!(grouped_records,0);}
                samples.push(json!({"concurrency":concurrency,"rounds":rounds,"warmup_rounds":warmup,"burst_wall_ns":wall,"request_wall_ns":latencies,"group_commits_including_warmup":after_stats.0-before_stats.0,"group_records_including_warmup":grouped_records,"max_batch_since_server_start":after_stats.2,"serial_commits_including_warmup":total_records-grouped_records}));
            }
            let n=request_id-1;let a=state.auth.lock().unwrap();let s=a.store.as_ref().unwrap();
            assert_eq!(s.profile_event_count("search_library","request").unwrap(),n);
            assert_eq!(s.profile_event_count("search_library","success").unwrap(),n);
            assert_eq!(s.profile_audit_count().unwrap(),(before+2*n as i64).min(10000));
            assert_eq!(s.profile_integrity().unwrap(),"ok");drop(a);
            reports.push(json!({"mode":tag,"actual_queries":n,"samples":samples}));
            stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
        }
        println!("MCP_GROUP_PROFILE {}",json!({"fixture_units":all.len(),"boundary":"actual loopback HTTP PKCE + session + client JSON parse; same exact result oracle, FULL WAL intention/outcome and live revoke gates in both modes; adaptive grouped only concurrent already queued read records, isolated read primary FULL, no delay; not Zotero ratio","reports":reports}));
    }
    /// Owned synthetic end-to-end restricted search profiling. Both actual
    /// loopback OAuth grants use native approval, durable audits and current
    /// release gates. No raw/hidden metadata baseline is emitted.
    #[test]
    #[ignore="10k real native units, actual loopback profiling; setup may be slow"]
    fn profile_visible_search_full_and_scoped_10000(){
        use litshop_core::{Library,Metadata};
        let units=std::env::var("LIT_MCP_VISIBLE_PROFILE_UNITS").ok().map(|v|v.parse::<usize>().unwrap()).unwrap_or(10_000);
        assert!((300..=10_000).contains(&units));
        let samples=std::env::var("LIT_MCP_VISIBLE_PROFILE_SAMPLES").ok().map(|v|v.parse::<usize>().unwrap()).unwrap_or(30);
        assert!((5..=200).contains(&samples));
        let td=tempfile::tempdir().unwrap();let fixture_root=td.path().join("library");
        let mut lib=Library::open(&fixture_root).unwrap();
        let mut full_rare=Vec::new();let mut full_group=Vec::new();let mut scoped_group=Vec::new();
        let mut scoped_unicode=Vec::new();let mut source_full=Vec::new();let mut source_scoped=Vec::new();
        let mut expected_scope=BTreeSet::new();
        let fixture_started=Instant::now();
        for n in 0..units{
            let allowed=n%5==0||n==units-1;
            let rare=n==0||n==units-1;
            let group=n<200;
            let unicode=n==5||n==7;
            let title=format!("Research {:06}{}{}",n,if rare{" quasarpublicneedle"}else{""},if group{" tungstenpublicgroup"}else{""});
            let mut metadata=Metadata::default();
            metadata.collections=vec![if allowed{"Allowed profile collection".into()}else{"Private profile collection".into()}];
            if unicode{metadata.creators=vec!["İSTANBUL Élodie".into()];metadata.tags=vec!["中文标记".into()];}
            if allowed&&n%20==0{
                metadata.url=Some("https://example.invalid/?%74oken=hiddenprofilesecret".into());
                metadata.extra.insert("opaque".into(),"hiddenprofileopaque".into());
            }
            let id=lib.create_with_metadata(&title,metadata).unwrap();
            let item=(id.clone(),title);
            if allowed{expected_scope.insert(id.clone());}
            if rare{full_rare.push(item.clone());}
            if group{full_group.push(item.clone());if allowed{scoped_group.push(item.clone());}}
            if unicode&&allowed{scoped_unicode.push(item.clone());}
            if n==10||n==11{lib.add_note(&id,"allowed sourceprofile exact source needle").unwrap();source_full.push(item.clone());if allowed{source_scoped.push(item.clone());}}
            if (n+1)%1000==0{eprintln!("Owned fixture created {}/{} units",n+1,units);}
        }
        let fixture_ns=bench_ns(fixture_started);
        full_group.truncate(100);scoped_group.truncate(100);
        let scoped_rare=full_rare.clone();
        let full_unicode=lib.list().unwrap().into_iter().filter(|i|i.title.starts_with("Research 000005 ")||i.title.starts_with("Research 000007 ")).map(|i|(i.id,i.title)).collect::<Vec<_>>();
        assert_eq!(full_unicode.len(),2);
        let queries=vec![
            ("quasarpublicneedle",full_rare,scoped_rare),
            ("tungstenpublicgroup",full_group,scoped_group),
            ("i̇stanbul 中文",full_unicode,scoped_unicode),
            ("sourceprofile",source_full,source_scoped),
            ("zzzznotpresent",vec![],vec![]),
            ("hiddenprofilesecret",vec![],vec![]),
            ("hiddenprofileopaque",vec![],vec![]),
        ];
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(lib.root(),addr,Arc::new(|_|true)).unwrap();
        let probe:phase_profile::Probe=Arc::new(Mutex::new(vec![]));Arc::get_mut(&mut state).unwrap().profile=Some(probe.clone());
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),lib.root(),&state.origin).unwrap()).unwrap();
        let cap_full=Capability::library();
        let scope=format!("{COLLECTION_PREFIX}{}",URL_SAFE_NO_PAD.encode("Allowed profile collection"));
        let prep_started=Instant::now();
        let cap_scoped=parse_capability(&fixture_root,&scope).unwrap();
        let local_preparation_ns=bench_ns(prep_started);
        assert_eq!(cap_scoped.approved_ids,expected_scope,"exact native approval snapshot oracle");
        eprintln!("Owned scope prepared {} exact native IDs",cap_scoped.approved_ids.len());
        let oracle_started=Instant::now();
        // Independent generated oracle + single native manifest traversal.
        // This fixture's source docs are two actual notes, so exact source
        // fixture terms are independently matched in native note text. No
        // protected metadata, Core search backend, or query results feed it.
        let mut independent=vec![vec![Vec::<(String,String)>::new();queries.len()];2];
        let scoped_live=cap_scoped.live_collection_keys(lib.root());
        for summary in lib.list().unwrap(){
            let m=lib.load(&summary.id).unwrap();
            assert_eq!(m.revision,summary.revision);assert_eq!(m.title,summary.title);
            for mode in 0..2{
                if mode==1&&!expected_scope.contains(&m.id){continue;}
                let fields=std::iter::once(m.title.as_str()).chain(m.metadata.creators.iter().map(String::as_str))
                    .chain(m.metadata.tags.iter().map(String::as_str))
                    .chain(m.metadata.collections.iter().filter(|key|mode==0||scoped_live.contains(*key)).map(String::as_str))
                    .map(str::to_lowercase).collect::<Vec<_>>();
                for (qi,(q,_,_)) in queries.iter().enumerate(){
                    if independent[mode][qi].len()>=100{continue;}
                    let terms=q.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
                    let metadata=terms.iter().all(|t|fields.iter().any(|f|f.contains(t)));
                    let note=m.notes.iter().any(|n|{let folded=n.text.to_lowercase();terms.iter().all(|t|folded.contains(t))});
                    if metadata||note{independent[mode][qi].push((m.id.clone(),m.title.clone()));}
                }
            }
        }
        for (qi,(q,full,scoped)) in queries.iter().enumerate(){
            for (mode,(cap,expected)) in [(&cap_full,full),(&cap_scoped,scoped)].into_iter().enumerate(){
                assert_eq!(&independent[mode][qi],expected,"independent native manifest oracle {q} library={}",cap.library);
                let terms=q.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
                let reader=LibraryReader::open(lib.root()).unwrap();
                let optimized=indexed_visible_search(&state,&reader,cap,q,&terms,&mut ScopeRelease::default()).unwrap().expect("public index ready; no scan fallback");
                let items=optimized["items"].as_array().unwrap().iter().map(|i|(i["id"].as_str().unwrap().to_owned(),i["title"].as_str().unwrap().to_owned())).collect::<Vec<_>>();
                assert_eq!(&items,expected,"actual indexed candidate oracle {q} library={}",cap.library);
            }
        }
        let oracle_ns=bench_ns(oracle_started);
        eprintln!("Exact independent native-manifest + generated + indexed oracle passed all 14 checks");
        let server=tiny_http::Server::http(addr).unwrap();let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let state_server=state.clone();let stop_server=stop.clone();let runner=thread::spawn(move||run_server(state_server,server,stop_server));
        let t=Instant::now();let full=bench_http_oauth(addr);let full_oauth_ns=bench_ns(t);
        let t=Instant::now();let scoped=bench_http_oauth_scope(addr,&scope);let scoped_oauth_ns=bench_ns(t);
        eprintln!("Actual DCR/PKCE native full and scoped approvals complete; timed phase ready");
        let before=state.auth.lock().unwrap().store.as_ref().unwrap().profile_audit_count().unwrap();
        if let Some(dir)=std::env::var_os("LIT_MCP_PROFILE_BARRIER"){
            let dir=PathBuf::from(dir);std::fs::create_dir_all(&dir).unwrap();std::fs::write(dir.join("ready"),b"fixture + exact independent oracle ready").unwrap();
            let until=Instant::now()+Duration::from_secs(20*60);
            while !dir.join("go").is_file(){assert!(Instant::now()<until);thread::sleep(Duration::from_millis(100));}
        }
        let mut per_query=vec![vec![BTreeMap::<String,Vec<u64>>::new();queries.len()];2];let mut request_id=0usize;
        let warmups=5;
        for n in 0..samples+warmups{
            for offset in 0..queries.len(){
                let qi=(offset+n)%queries.len();let (query,full_oracle,scoped_oracle)=&queries[qi];
                for mode in [n%2,1-n%2]{
                    request_id+=1;
                    let ((bearer,session),expected)=if mode==0{(&full,full_oracle)}else{(&scoped,scoped_oracle)};
                    let (actual,client)=bench_http_search(addr,bearer,session,query,request_id);
                    assert_eq!(&actual,expected,"HTTP result IDs/titles/order {query} mode{mode}");
                    let deadline=Instant::now()+Duration::from_secs(3);
                    let trace=loop{
                        if let Some(t)=probe.lock().unwrap().pop(){if t.get("rpc_id")==Some(&(request_id as u64)){break t;}}
                        assert!(Instant::now()<deadline,"missing actual phase trace");thread::yield_now();
                    };
                    if n>=warmups{
                        for (k,v) in client.into_iter().chain(trace){if k!="rpc_id"{per_query[mode][qi].entry(k).or_default().push(v);}}
                    }
                }
            }
        }
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
        let a=state.auth.lock().unwrap();let store=a.store.as_ref().unwrap();
        assert_eq!(store.profile_event_count("search_library","request").unwrap(),request_id);
        assert_eq!(store.profile_event_count("search_library","success").unwrap(),request_id);
        assert_eq!(store.profile_audit_count().unwrap(),(before+2*request_id as i64).min(10000));
        assert_eq!(store.profile_integrity().unwrap(),"ok");
        let mut reports=Vec::new();
        for (mode,per_mode) in per_query.into_iter().enumerate(){
            for ((query,full,scoped),values) in queries.iter().zip(per_mode){
                let phases=values.into_iter().map(|(name,mut v)|{
                    let raw=v.clone();v.sort_unstable();let n=v.len();
                    (name,json!({"raw_ns":raw,"p50_ns":v[n/2],"p95_ns":v[(n*95+99)/100-1]}))
                }).collect::<BTreeMap<_,_>>();
                reports.push(json!({"scope":if mode==0{"full"}else{"collection"},"query":query,"rows":if mode==0{full.len()}else{scoped.len()},"phases":phases}));
            }
        }
        println!("MCP_VISIBLE_SEARCH_PROFILE {}",json!({"fixture_units":units,"snapshot_approved_ids":cap_scoped.approved_ids.len(),"samples":samples,"warmups":warmups,"actual_requests":request_id,"setup_ns":{"fixture":fixture_ns,"local_scope_preparation":local_preparation_ns,"independent_oracle":oracle_ns,"full_dcr_pkce_consent":full_oauth_ns,"scoped_dcr_pkce_consent":scoped_oauth_ns},"boundary":"actual owned loopback HTTP PKCE in-app approval + durable request/outcome + current scope witness and grant recheck, exact independent generated and native manifest oracle, no unsafe raw metadata baseline; label host contention externally","reports":reports}));
    }
    /// Exact pinned RIS fixture, imported in a newly-created temporary native
    /// library by the previously verified optimized CLI. No caller-provided
    /// existing library is read or written. Timings begin after import/oracle.
    #[test]
    #[ignore="actual isolated 10k pinned synthetic RIS HTTP phase probe; run on quiet host"]
    fn profile_exact_10000_imported_http(){
        use std::process::Command;
        let baseline=PathBuf::from(std::env::var_os("LIT_MCP_EXACT_PROFILE_BASELINE").expect("exact prior CLI path"));
        let ris=PathBuf::from(std::env::var_os("LIT_MCP_EXACT_PROFILE_RIS").expect("exact synthetic RIS fixture path"));
        let samples=std::env::var("LIT_MCP_VISIBLE_PROFILE_SAMPLES").ok().map(|v|v.parse::<usize>().unwrap()).unwrap_or(30);
        assert!((5..=200).contains(&samples));
        assert_eq!(hex(&Sha256::digest(std::fs::read(&baseline).unwrap())),"ede4fb318f67bbd23f8c47acec4c18666aed9e0f05321e9941d608a5ef637285");
        let ris_bytes=std::fs::read(ris).unwrap();
        assert_eq!(hex(&Sha256::digest(&ris_bytes)),"2bd93afcf2964bd8d937ccad814bc317c94b8af794091441093749eb21b49205");
        let td=tempfile::tempdir().unwrap();
        let fixture_root=td.path().join("library");
        let input=td.path().join("synthetic.ris");std::fs::write(&input,&ris_bytes).unwrap();
        let t=Instant::now();
        let mut cmd=Command::new(baseline);
        for (key,_) in std::env::vars_os(){if key.to_string_lossy().starts_with("LIT_INDEX_"){cmd.env_remove(key);}}
        let result=cmd.args(["--library"]).arg(&fixture_root).arg("import-bibliography").arg(&input)
            .env("XDG_DATA_HOME",td.path().join("device")).env("LOCALAPPDATA",td.path().join("device"))
            .env("LIT_INDEX_NEGATIVE","0").output().unwrap();
        assert!(result.status.success(),"pinned native fixture import failed");
        let import_ns=bench_ns(t);
        let t=Instant::now();
        let reader=LibraryReader::open(&fixture_root).unwrap();
        let titles=std::str::from_utf8(&ris_bytes).unwrap().lines().filter_map(|line|line.strip_prefix("TI  - ")).collect::<BTreeSet<_>>();
        assert_eq!(titles.len(),10_000);
        let all=reader.list().unwrap();assert_eq!(all.len(),titles.len());
        let indexed_titles=all.iter().map(|i|i.title.as_str()).collect::<BTreeSet<_>>();
        assert_eq!(titles,indexed_titles);
        let queries=["quasarbenchneedle","tungstenbenchgroup","zzzzbenchnotpresent","Deterministic Research Report"];
        let counts=[11,19,0,100];
        let mut oracle=Vec::new();
        for (query,count) in queries.iter().zip(counts){
            let wanted=titles.iter().filter(|title|title.to_ascii_lowercase().contains(&query.to_ascii_lowercase())).take(100).collect::<Vec<_>>();
            assert_eq!(wanted.len(),count);
            let mut expected=Vec::new();
            for title in wanted{
                let summary=all.iter().find(|i|i.title.as_str()==*title).unwrap();
                let m=reader.load(&summary.id).unwrap();
                assert_eq!(m.title.as_str(),*title);assert_eq!(m.id,summary.id);assert_eq!(m.revision,summary.revision);
                assert!(!m.deleted&&m.notes.is_empty()&&m.attachments.is_empty()&&m.annotations.is_empty());
                expected.push((m.id,m.title));
            }
            oracle.push(expected);
        }
        let oracle_ns=bench_ns(t);
        let authority_before=fixture_authority_digest(&fixture_root);
        let addr=std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let mut state=make_state(&fixture_root,addr,Arc::new(|_|true)).unwrap();
        let probe:phase_profile::Probe=Arc::new(Mutex::new(vec![]));
        Arc::get_mut(&mut state).unwrap().profile=Some(probe.clone());
        *state.auth.lock().unwrap()=AuthState::persistent(Store::open(&td.path().join("auth"),&fixture_root,&state.origin).unwrap()).unwrap();
        let stop=Arc::new(AtomicBool::new(false));let _guard=BenchStop(stop.clone());
        let server=tiny_http::Server::http(addr).unwrap();let state_server=state.clone();let stop_server=stop.clone();
        let runner=thread::spawn(move||run_server(state_server,server,stop_server));
        let (bearer,session)=bench_http_oauth(addr);
        let warmups=5;
        let mut per_query=vec![BTreeMap::<String,Vec<u64>>::new();queries.len()];let mut request_id=0usize;
        for n in 0..samples+warmups{
            for offset in 0..queries.len(){
                let qi=(offset+n)%queries.len();request_id+=1;
                let (actual,client)=bench_http_search(addr,&bearer,&session,queries[qi],request_id);
                assert_eq!(actual,oracle[qi],"exact HTTP title/id/order mismatch");
                let deadline=Instant::now()+Duration::from_secs(3);
                let trace=loop{
                    if let Some(t)=probe.lock().unwrap().pop(){if t.get("rpc_id")==Some(&(request_id as u64)){break t;}}
                    assert!(Instant::now()<deadline,"missing phase trace");thread::yield_now();
                };
                if n>=warmups{
                    for (key,value) in client.into_iter().chain(trace){if key!="rpc_id"{per_query[qi].entry(key).or_default().push(value);}}
                }
            }
        }
        stop.store(true,Ordering::Release);runner.join().unwrap().unwrap();
        let a=state.auth.lock().unwrap();let store=a.store.as_ref().unwrap();
        assert_eq!(store.profile_event_count("search_library","request").unwrap(),request_id);
        assert_eq!(store.profile_event_count("search_library","success").unwrap(),request_id);
        assert_eq!(store.profile_integrity().unwrap(),"ok");
        drop(a);drop(state);
        let reopened=Store::open(&td.path().join("auth"),&fixture_root,&format!("http://{addr}")).unwrap();
        assert_eq!(reopened.profile_event_count("search_library","request").unwrap(),request_id);
        assert_eq!(reopened.profile_event_count("search_library","success").unwrap(),request_id);
        assert_eq!(reopened.profile_integrity().unwrap(),"ok");
        drop(reopened);
        assert_eq!(authority_before,fixture_authority_digest(&fixture_root),"native unit authority changed");
        let reports=queries.iter().zip(oracle.iter()).zip(per_query).map(|((query,expected),phases)|{
            let phases=phases.into_iter().map(|(name,mut v)|{let raw=v.clone();v.sort_unstable();let n=v.len();
                (name,json!({"raw_ns":raw,"p50_ns":v[n/2],"p95_ns":v[(n*95+99)/100-1]}))}).collect::<BTreeMap<_,_>>();
            json!({"query":query,"rows":expected.len(),"phases":phases})
        }).collect::<Vec<_>>();
        println!("MCP_EXACT_IMPORTED_PROFILE {}",json!({"fixture_units":all.len(),"samples":samples,"warmups":warmups,"actual_requests":request_id,
            "import_ns":import_ns,"oracle_ns":oracle_ns,"native_authority_unchanged":true,"audit_reopened_exact":true,"reports":reports,
            "boundary":"actual pinned synthetic RIS, isolated native HTTP DCR/PKCE, exact output against RIS titles and current returned manifests, durable request/outcome; overlapping nested phase timers not additive; debug unless optimized test build"}));
    }
    fn fixture_authority_digest(root:&Path)->String{
        fn visit(root:&Path,path:&Path,h:&mut Sha256){
            let mut entries=std::fs::read_dir(path).unwrap().map(|e|e.unwrap().path()).collect::<Vec<_>>();entries.sort();
            for p in entries{
                let metadata=std::fs::symlink_metadata(&p).unwrap();assert!(!metadata.file_type().is_symlink());
                if metadata.is_dir(){visit(root,&p,h);}else{
                    assert!(metadata.is_file());let rel=p.strip_prefix(root).unwrap().to_string_lossy();
                    let data=std::fs::read(&p).unwrap();
                    h.update((rel.len() as u64).to_be_bytes());h.update(rel.as_bytes());
                    h.update((data.len() as u64).to_be_bytes());h.update(data);
                }
            }
        }
        let units=root.join("units");let mut h=Sha256::new();visit(&units,&units,&mut h);hex(&h.finalize())
    }
    // Deliberately ignored: actual synthetic HTTP phase benchmark with durable
    // logs. Run only on an idle machine and preserve raw per-request timings.
    #[test]
    #[ignore]
    fn profile_native_mcp_queries_1000_units() {
        use litshop_core::Library;
        use auth_store::AuditMode;
        use std::net::TcpListener;
        fn stats(mut ns:Vec<u64>)->Value{
            let raw=ns.clone();ns.sort_unstable();let n=ns.len();
            json!({"raw_ns":raw,"median_ms":ns[n/2] as f64/1e6,"p95_ms":ns[((n*95+99)/100).saturating_sub(1)] as f64/1e6})
        }
        let td=tempfile::tempdir().unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let wave8=std::env::var_os("LIT_MCP_PROFILE_WAVE8").is_some();
        let samples=if wave8{200}else{30};let warmups=if wave8{20}else{5};
        let mut all=Vec::with_capacity(1000);
        for n in 0..1000 {
            let title=if wave8{format!("Deterministic Research Report {:06}{}",n+1,if n==0||n==999{" quasarbenchneedle"}else if n<20{" tungstenbenchgroup"}else{""})}else{format!("Benchmark group{} item {n:04}",n%10)};
            let id=lib.create(&title).unwrap();all.push((id,title));
        }
        all.sort_by(|a,b|a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        let queries:Vec<&str>=if wave8{vec!["quasarbenchneedle","tungstenbenchgroup","zzzzbenchnotpresent",""]}else{vec!["","Benchmark","group7","0042"]};
        let expected=queries.iter().map(|q|{
            let e=all.iter().filter(|(_,t)|q.is_empty()||t.contains(q)).take(100).cloned().collect::<Vec<_>>();
            let old=lib.search(q).unwrap().into_iter().take(100).map(|i|(i.id,i.title)).collect::<Vec<_>>();
            assert_eq!(old,e,"exact synthetic oracle vs current Core query {q:?}");e
        }).collect::<Vec<_>>();
        assert_eq!(expected.iter().map(Vec::len).collect::<Vec<_>>(),if wave8{vec![2,19,0,100]}else{vec![100,100,100,1]});
        // Optional test-only coordination barrier: setup may overlap other
        // builds, but actual timed HTTP requests wait for a quiet-window signal.
        if let Some(dir)=std::env::var_os("LIT_MCP_PROFILE_BARRIER") {
            let dir=PathBuf::from(dir);std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("ready"),b"fixture ready; timing not started").unwrap();
            let until=Instant::now()+Duration::from_secs(20*60);
            while !dir.join("go").is_file(){
                assert!(Instant::now()<until,"profile quiet-window signal timed out");
                thread::sleep(Duration::from_millis(200));
            }
        }

        let mut reports=Vec::new();
        // Different order in steady-state mode to reduce monotonic warm/cache bias.
        let modes=if wave8{vec![(AuditMode::Durable,false),(AuditMode::Durable,true)]}else{vec![(AuditMode::LegacyDelete,false),(AuditMode::Durable,false),(AuditMode::Durable,true),(AuditMode::LegacyDelete,true)]};
        for (mode,full) in modes {
            let tag=format!("{mode:?}-{}",if full{"trim"}else{"fresh"});
            let probe_socket=TcpListener::bind("127.0.0.1:0").unwrap();let addr=probe_socket.local_addr().unwrap();drop(probe_socket);
            let mut state=make_state(lib.root(),addr,Arc::new(|_|true)).unwrap();
            let probe:phase_profile::Probe=Arc::new(Mutex::new(vec![]));
            Arc::get_mut(&mut state).unwrap().profile=Some(probe.clone());
            let store=Store::open_mode(&td.path().join(&tag),lib.root(),&state.origin,mode).unwrap();
            *state.auth.lock().unwrap()=AuthState::persistent(store).unwrap();
            let stop=Arc::new(AtomicBool::new(false));let stop_server=stop.clone();let state_server=state.clone();
            struct Stopper(Arc<AtomicBool>);impl Drop for Stopper{fn drop(&mut self){self.0.store(true,Ordering::Release);}}
            let _guard=Stopper(stop.clone());
            let server=tiny_http::Server::http(addr).map_err(|e|anyhow::anyhow!(e.to_string())).unwrap();
            let worker=thread::spawn(move||run_server(state_server,server,stop_server));
            let (bearer,session)=bench_http_oauth(addr);
            {
                let a=state.auth.lock().unwrap();if full{a.store.as_ref().unwrap().seed_full_audit_for_profile().unwrap();}
            }
            let before=state.auth.lock().unwrap().store.as_ref().unwrap().profile_audit_count().unwrap();
            let mut rpc_id=0;
            let mut per_query:Vec<Vec<BTreeMap<String,Vec<u64>>>>=vec![vec![BTreeMap::new();queries.len()];if wave8{2}else{1}];
            // Deterministic rotating query order and alternating AB/BA for the
            // exact-digest candidate versus baseline full repeated cleanup.
            // Both use the same final release check, same grants and ledger.
            for n in 0..samples+warmups {
                for offset in 0..queries.len(){
                    let rotated=(offset+n+usize::from(full))%queries.len();
                    let qi=if n%2==0{rotated}else{queries.len()-1-rotated};
                    let q=queries[qi];let oracle=&expected[qi];
                    for variant_offset in 0..per_query.len(){
                        let variant=(variant_offset+n+offset)%per_query.len();
                        state.profile_baseline.store(variant==1,Ordering::Relaxed);
                        rpc_id+=1;
                        let (items,client_trace)=bench_http_search(addr,&bearer,&session,q,rpc_id);
                        assert_eq!(&items,oracle,"actual HTTP item IDs/order and titles {tag} {q:?}");
                        let deadline=Instant::now()+Duration::from_secs(2);
                        let mut trace=loop{
                            if let Some(t)=probe.lock().unwrap().pop(){if t.get("rpc_id")==Some(&(rpc_id as u64)){break t;}assert!(!t.contains_key("rpc_id")||t.get("rpc_id")==Some(&0),"unexpected unmatched trace");}
                            assert!(Instant::now()<deadline,"missing request trace");thread::yield_now();
                        };
                        if n>=warmups {
                            trace.entry("audit_trim_sql".into()).or_insert(0);
                            for (name,ns) in client_trace.into_iter().chain(trace){if name!="rpc_id"{per_query[variant][qi].entry(name).or_default().push(ns);}}
                        }
                    }
                }
            }
            let mut query_reports=Vec::new();
            for (variant,per_variant) in per_query.into_iter().enumerate(){
                for ((q,oracle),phase_values) in queries.iter().zip(&expected).zip(per_variant){
                    let phases=phase_values.into_iter().map(|(k,v)|(k,stats(v))).collect::<BTreeMap<_,_>>();
                    query_reports.push(json!({"auth_mode":if variant==0{"exact-recheck"}else{"repeated-prune"},"query":q,"rows":oracle.len(),"phases":phases}));
                }
            }
            stop.store(true,Ordering::Release);worker.join().unwrap().unwrap();
            let a=state.auth.lock().unwrap();let store=a.store.as_ref().unwrap();
            let after=store.profile_audit_count().unwrap();
            assert_eq!(after,(before+2*rpc_id as i64).min(10000));
            assert_eq!(store.profile_event_count("search_library","request").unwrap(),rpc_id);
            assert_eq!(store.profile_event_count("search_library","success").unwrap(),rpc_id);
            assert_eq!(store.profile_integrity().unwrap(),"ok");
            reports.push(json!({"mode":tag,"audit_before":before,"audit_after":after,"actual_requests":rpc_id,"queries":query_reports}));
        }
        // Supplemental microprobe replicates Core's read-only SQLite connection
        // flags/version read against the same derived projection. Not subtracted
        // from the actual search phase or presented as in-request separate timing.
        let mut open_ns=vec![];
        for n in 0..105 {
            let t=Instant::now();
            let db=rusqlite::Connection::open_with_flags(lib.root().join("library.sqlite"),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY|rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).unwrap();
            db.busy_timeout(Duration::from_secs(3)).unwrap();
            let version:i64=db.query_row("PRAGMA user_version",[],|r|r.get(0)).unwrap();assert!(version>0);
            let elapsed=t.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            drop(db);if n>=5 {open_ns.push(elapsed);}
        }
        let report=json!({"fixture_count":all.len(),"requests_per_query":samples,"warmups":warmups,
            "boundary":"actual loopback HTTP + bearer authentication + durable request/outcome audit + Core bounded search + JSON response and client parse; same synthetic exact IDs and ordered titles; test-only legacy mode, no logs removed",
            "sqlite_open_microprobe_outside_http":stats(open_ns),"reports":reports});
        println!("MCP_PHASE_PROFILE {}",serde_json::to_string(&report).unwrap());
    }
    #[test]
    fn refresh_rotation_persists_and_cannot_widen_scope() {
        let td = tempfile::tempdir().unwrap();
        let root = td.path().join("library");
        std::fs::create_dir(&root).unwrap();
        let base = td.path().join("auth");
        let origin = "http://127.0.0.1:34534";
        let old = secret();
        let family_id = "family-id".to_owned();
        let mut cap = Capability::library();
        cap.offline = true;
        let mut state = make_state(
            &root,
            "127.0.0.1:34534".parse().unwrap(),
            Arc::new(|_| false),
        )
        .unwrap();
        {
            let mut auth = state.auth.lock().unwrap();
            *auth = AuthState::persistent(Store::open(&base, &root, origin).unwrap()).unwrap();
            auth.clients.insert("client".into(),Client{name:"Owned fixture".into(),redirects:vec!["http://127.0.0.1:34535/callback".into()],refresh:true});
            auth.families.insert(
                family_id.clone(),
                Family {
                    client_id: "client".into(),
                    resource: state.resource.clone(),
                    cap: cap.clone(),
                    expires: now() + 3600,
                    revoked: false,
                    rotations: 0,
                },
            );
            auth.refresh.insert(
                hex(&hash(&old)),
                RefreshEntry {
                    family: family_id.clone(),
                    used: false,
                },
            );
            auth.save().unwrap();
        }
        let fields = |refresh: &str, scope: &str| {
            BTreeMap::from([
                ("client_id".into(), "client".into()),
                ("resource".into(), format!("{origin}/mcp")),
                ("grant_type".into(), "refresh_token".into()),
                ("refresh_token".into(), refresh.to_owned()),
                ("scope".into(), scope.into()),
            ])
        };
        assert_eq!(status(&token(&state, fields(&old, "library:write"))), 400);
        let rotated = token(&state, fields(&old, ""));
        assert_eq!(status(&rotated), 200);
        let new = data(rotated)["refresh_token"].as_str().unwrap().to_owned();
        drop(state);
        state = make_state(
            &root,
            "127.0.0.1:34534".parse().unwrap(),
            Arc::new(|_| false),
        )
        .unwrap();
        *state.auth.lock().unwrap() =
            AuthState::persistent(Store::open(&base, &root, origin).unwrap()).unwrap();
        assert_eq!(status(&token(&state, fields(&old, ""))), 400);
        assert_eq!(status(&token(&state, fields(&new, ""))), 400);
        assert!(state.auth.lock().unwrap().families[&family_id].revoked);
    }
}
