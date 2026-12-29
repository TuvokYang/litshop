//! Outbound owner-driven MCP Streamable HTTP client. Independent of litshop's
//! inbound MCP server and native ACP research transport. No ambient authority,
//! subprocesses, automatic calls, back-channel tools, OAuth flow, or retries.
//!
//! Protocol references:
//! - https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http
//! - https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning
//! - https://modelcontextprotocol.io/specification/2025-11-25/basic/transports
//! Explicit modern stateless or legacy handshake mode; no downgrade/probe.
//! Only request-scoped JSON/SSE, listing and exact reviewed calls/reads. Server
//! requests, subscriptions, MRTR, tasks, legacy GET/resume, OAuth are unsupported.
//! Tool results and server metadata are untrusted; no nested URL is fetched.
use crate::strict_json::{decode, JsonPolicy};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use litshop_network::{resolve_device_route, ProxyTarget, ResolvedRoute};
use reqwest::{
    blocking::{Client, RequestBuilder},
    header::{
        HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE,
    },
    StatusCode, Url,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, BufReader, Read},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_REQUEST: usize = 128 * 1024;
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
const MAX_SSE_LINE: usize = 512 * 1024;
const MAX_SSE_EVENTS: usize = 128;
const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;
const MAX_CATALOG_ENTRIES: usize = 512;
const MAX_PAGES: usize = 16;
const MAX_DESCRIPTOR: usize = 128 * 1024;
const MAX_CURSOR: usize = 4096;
const MAX_HEADER: usize = 8192;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const REVIEW_TTL: Duration = Duration::from_secs(180);
const CATALOG_TTL: Duration = Duration::from_secs(600);
const CONNECT_TTL: Duration = Duration::from_secs(3600);
const DNS_TIMEOUT: Duration = Duration::from_secs(8);
static DNS_WORKERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpProtocol {
    V2026_07_28,
    V2025_11_25,
}
impl McpProtocol {
    pub fn version(self) -> &'static str {
        match self {
            Self::V2026_07_28 => "2026-07-28",
            Self::V2025_11_25 => "2025-11-25",
        }
    }
    fn modern(self) -> bool {
        self == Self::V2026_07_28
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpAuthentication {
    None,
    ExplicitBearer,
}

fn bounded_text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control)
}
fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 168 || (b == 0 && (c == 0 || c == 2)) || (b == 88 && c == 99)))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}
pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => {
            // Conservatively admit native global unicast only; refuse
            // mapped, scoped, ULA, multicast and transition/special ranges.
            let s = ip.segments();
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}
fn lookup_public(host: &str, port: u16) -> Result<Vec<SocketAddr>> {
    let mut active = DNS_WORKERS.load(Ordering::Acquire);
    loop {
        ensure!(active < 4, "MCP DNS resolution capacity unavailable");
        match DNS_WORKERS.compare_exchange_weak(active, active + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(current) => active = current,
        }
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let host = host.to_owned();
    let started = thread::Builder::new()
        .name("litshop-mcp-dns".into())
        .spawn(move || {
            struct Slot;
            impl Drop for Slot {
                fn drop(&mut self) {
                    DNS_WORKERS.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _slot = Slot;
            let result = (|| -> Result<Vec<SocketAddr>> {
                let mut addresses = BTreeSet::new();
                for address in (host.as_str(), port)
                    .to_socket_addrs()
                    .map_err(|_| anyhow!("MCP DNS resolution failed"))?
                {
                    ensure!(
                        public_ip(address.ip()),
                        "MCP remote DNS returned non-public address"
                    );
                    addresses.insert(address);
                    ensure!(addresses.len() <= 32, "MCP DNS address budget exceeded");
                }
                ensure!(!addresses.is_empty(), "MCP endpoint resolved no address");
                Ok(addresses.into_iter().collect())
            })();
            let _ = tx.send(result);
        });
    if started.is_err() {
        DNS_WORKERS.fetch_sub(1, Ordering::AcqRel);
        return Err(anyhow!("MCP DNS worker unavailable"));
    }
    rx.recv_timeout(DNS_TIMEOUT)
        .map_err(|_| anyhow!("MCP DNS resolution timed out"))?
}
/// Parse the transport locator without any DNS or HTTP request. Saved
/// non-secret presets use this same syntax fence, then apply stricter
/// persistence rules. Runtime connection review still pins actual addresses.
pub(crate) fn parse_endpoint_locator(raw: &str) -> Result<Url> {
    ensure!(
        bounded_text(raw, 4096) && !raw.chars().any(char::is_whitespace) && !raw.contains('\\'),
        "Invalid MCP endpoint"
    );
    let url = Url::parse(raw).map_err(|_| anyhow!("Invalid MCP endpoint URI"))?;
    let authority = raw
        .split_once("://")
        .map(|(_, tail)| tail.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && !authority.contains('@')
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "MCP URI must be HTTP(S) without credentials, query or fragment"
    );
    Ok(url)
}

struct EndpointPlan {
    url: Url,
    addresses: Vec<SocketAddr>,
    dns_pin: Option<String>,
}
impl EndpointPlan {
    fn prepare(raw: &str, route: &ResolvedRoute) -> Result<Self> {
        let url = parse_endpoint_locator(raw)?;
        let host = url
            .host_str()
            .context_safe("MCP endpoint host missing")?
            .to_owned();
        let port = url
            .port_or_known_default()
            .context_safe("MCP endpoint port missing")?;
        let unbracket = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = unbracket.parse::<IpAddr>() {
            ensure!(
                ip.is_loopback() || (url.scheme() == "https" && public_ip(ip)),
                "MCP endpoint must be literal loopback or public HTTPS"
            );
            // IPv4-mapped loopback is refused: route bypass/DNS semantics differ.
            ensure!(
                !matches!(ip,IpAddr::V6(v) if v.to_ipv4_mapped().is_some()),
                "Mapped MCP address refused"
            );
            return Ok(Self {
                url,
                addresses: vec![SocketAddr::new(ip, port)],
                dns_pin: None,
            });
        }
        if host.eq_ignore_ascii_case("localhost") {
            // The system DNS resolver is never used for localhost.
            return Ok(Self {
                url,
                addresses: vec![
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
                    SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port),
                ],
                dns_pin: Some(host),
            });
        }
        ensure!(
            url.scheme() == "https" && host.contains('.') && !host.ends_with('.'),
            "Remote MCP endpoint requires an explicit public HTTPS domain"
        );
        // A proxy could resolve the target differently (e.g. remote SOCKS5H
        // or HTTP CONNECT). Refuse DNS names unless the reviewed route is
        // direct; literal public HTTPS addresses may use a reviewed proxy.
        ensure!(
            *route == ResolvedRoute::direct(),
            "Remote DNS MCP endpoints require direct routing to enforce reviewed DNS pinning"
        );
        let addresses = lookup_public(&host, port)?;
        Ok(Self {
            url,
            addresses,
            dns_pin: Some(host),
        })
    }
}
// Avoid exposing raw endpoint/token-bearing networking errors through Context.
trait SafeOption<T> {
    fn context_safe(self, message: &'static str) -> Result<T>;
}
impl<T> SafeOption<T> for Option<T> {
    fn context_safe(self, message: &'static str) -> Result<T> {
        self.ok_or_else(|| anyhow!(message))
    }
}

/// Exact connection review. DNS may be resolved to pin the displayed public
/// addresses, but preparing a review sends no HTTP requests.
pub struct McpConnectReview {
    id: String,
    endpoint: EndpointPlan,
    protocol: McpProtocol,
    auth: McpAuthentication,
    route: ResolvedRoute,
    timeout: Duration,
    expires: Instant,
}
impl McpConnectReview {
    pub fn prepare(
        id: String,
        endpoint: &str,
        protocol: McpProtocol,
        auth: McpAuthentication,
        timeout: Duration,
    ) -> Result<Self> {
        ensure!(
            !id.is_empty()
                && id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            "Invalid MCP server identifier"
        );
        ensure!(
            timeout >= Duration::from_millis(250) && timeout <= Duration::from_secs(120),
            "MCP timeout outside supported limits"
        );
        let route = resolve_device_route(&ProxyTarget::Mcp(id.clone()))?;
        let endpoint = EndpointPlan::prepare(endpoint, &route)?;
        ensure!(
            auth == McpAuthentication::None || endpoint.url.scheme() == "https",
            "Bearer credentials require HTTPS"
        );
        Ok(Self {
            id,
            endpoint,
            protocol,
            auth,
            route,
            timeout,
            expires: Instant::now() + REVIEW_TTL,
        })
    }
    pub fn server_id(&self) -> &str {
        &self.id
    }
    pub fn endpoint(&self) -> &Url {
        &self.endpoint.url
    }
    pub fn addresses(&self) -> &[SocketAddr] {
        &self.endpoint.addresses
    }
    pub fn protocol(&self) -> McpProtocol {
        self.protocol
    }
    pub fn authentication(&self) -> McpAuthentication {
        self.auth
    }
    pub fn network_summary(&self) -> String {
        self.route.summary()
    }
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
    /// Bearer, if separately selected, is ephemeral and never serialized.
    /// No environment reference, OAuth discovery, credential redirects or
    /// challenge-following are performed.
    pub fn approve(self, approved: bool, bearer: Option<String>) -> Result<McpClient> {
        self.approve_with_revocation(approved, bearer, McpRevocation::new(), &|| true)
    }
    pub(crate) fn approve_with_revocation(
        self,
        approved: bool,
        bearer: Option<String>,
        revocation: McpRevocation,
        guard: &dyn Fn() -> bool,
    ) -> Result<McpClient> {
        ensure!(
            revocation.is_live() && guard(),
            "MCP connection review revoked"
        );
        ensure!(
            approved && Instant::now() < self.expires,
            "Current explicit MCP connection approval required"
        );
        ensure!(
            resolve_device_route(&ProxyTarget::Mcp(self.id.clone()))? == self.route,
            "MCP network configuration changed; review again"
        );
        let authorization = match (self.auth, bearer) {
            (McpAuthentication::None, None) => None,
            (McpAuthentication::ExplicitBearer, Some(token)) => {
                ensure!(
                    !token.is_empty()
                        && token.len() <= 4096
                        && token.bytes().all(|b| b.is_ascii_graphic()),
                    "Invalid explicit MCP bearer token"
                );
                let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|_| anyhow!("Invalid bearer credential"))?;
                value.set_sensitive(true);
                Some(value)
            }
            _ => return Err(anyhow!("MCP authentication differs from connection review")),
        };
        let mut builder = self
            .route
            .blocking_client_builder()?
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(self.timeout.min(Duration::from_secs(15)))
            .timeout(self.timeout)
            .pool_max_idle_per_host(0);
        if let Some(host) = &self.endpoint.dns_pin {
            builder = builder.resolve_to_addrs(host, &self.endpoint.addresses);
        }
        let client = builder
            .build()
            .map_err(|_| anyhow!("MCP HTTP client unavailable"))?;
        let mut session = McpClient {
            id: self.id,
            url: self.endpoint.url,
            route: self.route,
            protocol: self.protocol,
            client,
            timeout: self.timeout,
            authorization,
            session_id: None,
            server_info: None,
            capabilities: Value::Null,
            owner: Arc::new(()),
            live: revocation.0.clone(),
            expires: Instant::now() + CONNECT_TTL,
            tools: Catalog::default(),
            resources: Catalog::default(),
        };
        session.discover(guard)?;
        Ok(session)
    }
}

#[derive(Clone)]
pub struct McpRevocation(Arc<AtomicBool>);
impl McpRevocation {
    pub(crate) fn new() -> Self {
        Self(Arc::new(AtomicBool::new(true)))
    }
    /// Local revocation is immediate, suppresses any later response, and
    /// never performs an HTTP request. It cannot undo a remote side effect.
    pub fn revoke(&self) {
        self.0.store(false, Ordering::Release);
    }
    pub fn is_live(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogKind {
    Tools,
    Resources,
}
impl CatalogKind {
    fn method(self) -> &'static str {
        match self {
            Self::Tools => "tools/list",
            Self::Resources => "resources/list",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Resources => "resources",
        }
    }
    fn identity(self) -> &'static str {
        match self {
            Self::Tools => "name",
            Self::Resources => "uri",
        }
    }
}
#[derive(Default)]
struct Catalog {
    entries: BTreeMap<String, Value>,
    seen: BTreeSet<String>,
    next: Option<String>,
    revision: u64,
    pages: usize,
    bytes: usize,
    first: Option<Instant>,
}
impl Catalog {
    fn fresh(&self) -> bool {
        self.first.is_some_and(|t| t.elapsed() < CATALOG_TTL)
    }
}
/// Local-only endpoint and self-reported identity included in each owner
/// decision. Display these alongside exact method, descriptor and arguments.
pub struct McpReviewServer {
    pub server_id: String,
    pub endpoint: Url,
    pub protocol: McpProtocol,
    pub self_reported_identity: Option<Value>,
    pub network_summary: String,
}
pub struct McpCatalogReview {
    owner: Arc<()>,
    kind: CatalogKind,
    cursor: Option<String>,
    revision: u64,
    expires: Instant,
    server: McpReviewServer,
}
impl McpCatalogReview {
    pub fn method(&self) -> &str {
        self.kind.method()
    }
    pub fn cursor(&self) -> Option<&str> {
        self.cursor.as_deref()
    }
    pub fn server(&self) -> &McpReviewServer {
        &self.server
    }
}
pub struct McpCatalogPage {
    /// Inert server-supplied descriptors; neither instructions nor authority.
    pub entries: Vec<Value>,
    pub next_cursor: Option<String>,
    pub rejected_tools: Vec<(String, String)>,
}

/// Exact admitted operation with single-use, non-cloneable owner review.
/// Header values are shown in local review because some MCP servers request
/// mirroring exact arguments into network-visible headers (SEP-2243).
pub struct McpCallReview {
    owner: Arc<()>,
    kind: CatalogKind,
    identity: String,
    descriptor: Value,
    arguments: Option<Value>,
    revision: u64,
    expires: Instant,
    mirrors: Vec<(String, String)>,
    server: McpReviewServer,
}
impl McpCallReview {
    pub fn method(&self) -> &str {
        match self.kind {
            CatalogKind::Tools => "tools/call",
            CatalogKind::Resources => "resources/read",
        }
    }
    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn descriptor(&self) -> &Value {
        &self.descriptor
    }
    pub fn arguments(&self) -> Option<&Value> {
        self.arguments.as_ref()
    }
    pub fn mirrored_headers(&self) -> &[(String, String)] {
        &self.mirrors
    }
    pub fn server(&self) -> &McpReviewServer {
        &self.server
    }
}
pub struct McpResult {
    /// Untrusted raw result. Nothing is executed or fetched from it.
    pub untrusted: Value,
    pub tool_reported_error: bool,
}
struct HeaderPath {
    path: Vec<String>,
    name: String,
    ty: String,
}

fn header_value(raw: &str) -> Result<String> {
    let safe = raw
        .as_bytes()
        .iter()
        .all(|b| matches!(b, 0x20..=0x7e | b'\t'))
        && raw.trim() == raw
        && !(raw.starts_with("=?base64?") && raw.ends_with("?="));
    let encoded = if safe {
        raw.to_owned()
    } else {
        format!("=?base64?{}?=", STANDARD.encode(raw.as_bytes()))
    };
    ensure!(
        encoded.len() <= MAX_HEADER && HeaderValue::from_str(&encoded).is_ok(),
        "MCP mirrored header exceeds safe budget"
    );
    Ok(encoded)
}
fn collect_headers(
    value: &Value,
    path: &mut Vec<String>,
    reachable: bool,
    depth: usize,
    headers: &mut Vec<HeaderPath>,
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    ensure!(depth <= 64, "MCP schema nested too deeply");
    if let Some(object) = value.as_object() {
        if let Some(annotation) = object.get("x-mcp-header") {
            ensure!(
                reachable && !path.is_empty(),
                "Unreachable MCP header annotation"
            );
            let name = annotation
                .as_str()
                .context_safe("Invalid MCP header annotation")?;
            ensure!(
                !name.is_empty()
                    && name.len() <= 128
                    && HeaderName::from_bytes(name.as_bytes()).is_ok()
                    && seen.insert(name.to_ascii_lowercase())
                    && headers.len() < 32,
                "Invalid or duplicate MCP header annotation"
            );
            let ty = object
                .get("type")
                .and_then(Value::as_str)
                .context_safe("MCP header primitive type required")?;
            ensure!(
                matches!(ty, "string" | "integer" | "boolean"),
                "MCP header type unsupported"
            );
            headers.push(HeaderPath {
                path: path.clone(),
                name: format!("Mcp-Param-{name}"),
                ty: ty.into(),
            });
        }
        for (key, child) in object {
            if key == "x-mcp-header" {
                continue;
            }
            if reachable && key == "properties" {
                let properties = child
                    .as_object()
                    .context_safe("Invalid MCP schema properties")?;
                for (property, schema) in properties {
                    path.push(property.clone());
                    collect_headers(schema, path, true, depth + 1, headers, seen)?;
                    path.pop();
                }
            } else {
                collect_headers(child, path, false, depth + 1, headers, seen)?;
            }
        }
    } else if let Some(array) = value.as_array() {
        for child in array {
            collect_headers(child, path, false, depth + 1, headers, seen)?;
        }
    }
    Ok(())
}
fn schema_headers(schema: &Value) -> Result<Vec<HeaderPath>> {
    let mut headers = Vec::new();
    collect_headers(
        schema,
        &mut Vec::new(),
        true,
        0,
        &mut headers,
        &mut BTreeSet::new(),
    )?;
    Ok(headers)
}
fn integer_header(value: &Value) -> Result<String> {
    const MAX: i64 = 9_007_199_254_740_991;
    if let Some(n) = value.as_i64() {
        ensure!(
            (-MAX..=MAX).contains(&n),
            "MCP header integer exceeds safe range"
        );
        return Ok(n.to_string());
    }
    let n = value.as_f64().context_safe("MCP header integer required")?;
    ensure!(
        n.is_finite() && n.fract() == 0. && n >= -(MAX as f64) && n <= MAX as f64,
        "MCP header integer exceeds safe range"
    );
    Ok((n as i64).to_string())
}
fn mirrored_headers(
    descriptor: &Value,
    args: &Value,
    modern: bool,
) -> Result<Vec<(String, String)>> {
    if !modern {
        return Ok(vec![]);
    }
    let mut result = Vec::new();
    let mut total = 0;
    for h in schema_headers(&descriptor["inputSchema"])? {
        let mut value = Some(args);
        for key in &h.path {
            value = value.and_then(|v| v.as_object()).and_then(|o| o.get(key));
        }
        let Some(value) = value.filter(|v| !v.is_null()) else {
            continue;
        };
        let raw = match h.ty.as_str() {
            "string" => value
                .as_str()
                .context_safe("MCP mirrored argument must be string")?
                .to_owned(),
            "boolean" => value
                .as_bool()
                .context_safe("MCP mirrored argument must be boolean")?
                .to_string(),
            "integer" => integer_header(value)?,
            _ => return Err(anyhow!("Unsupported MCP mirrored argument")),
        };
        let encoded = header_value(&raw)?;
        total += h.name.len() + encoded.len();
        ensure!(
            total <= MAX_HEADER_BYTES,
            "MCP mirrored headers exceed budget"
        );
        result.push((h.name, encoded));
    }
    Ok(result)
}

pub struct McpClient {
    id: String,
    url: Url,
    route: ResolvedRoute,
    protocol: McpProtocol,
    client: Client,
    timeout: Duration,
    authorization: Option<HeaderValue>,
    session_id: Option<HeaderValue>,
    server_info: Option<Value>,
    capabilities: Value,
    owner: Arc<()>,
    live: Arc<AtomicBool>,
    expires: Instant,
    tools: Catalog,
    resources: Catalog,
}
impl McpClient {
    pub fn endpoint(&self) -> &Url {
        &self.url
    }
    pub fn server_id(&self) -> &str {
        &self.id
    }
    pub fn protocol(&self) -> McpProtocol {
        self.protocol
    }
    /// Optional self-reported name/version, not authenticated identity separate from the endpoint's TLS.
    pub fn server_info(&self) -> Option<&Value> {
        self.server_info.as_ref()
    }
    pub fn capabilities(&self) -> &Value {
        &self.capabilities
    }
    pub fn revocation(&self) -> McpRevocation {
        McpRevocation(self.live.clone())
    }
    pub(crate) fn cached_catalog(
        &self,
        kind: CatalogKind,
    ) -> Result<(u64, Vec<Value>, Option<String>)> {
        self.check()?;
        let state = self.catalog(kind);
        ensure!(state.fresh(), "MCP catalog missing or expired");
        Ok((
            state.revision,
            state.entries.values().cloned().collect(),
            state.next.clone(),
        ))
    }
    fn check(&self) -> Result<()> {
        ensure!(
            self.live.load(Ordering::Acquire) && Instant::now() < self.expires,
            "MCP connection expired or revoked"
        );
        ensure!(
            resolve_device_route(&ProxyTarget::Mcp(self.id.clone()))? == self.route,
            "MCP route changed; reconnect with review"
        );
        Ok(())
    }
    fn fail(&self) {
        self.live.store(false, Ordering::Release);
    }
    fn modern_meta(&self) -> Value {
        json!({"io.modelcontextprotocol/protocolVersion":self.protocol.version(),
            "io.modelcontextprotocol/clientCapabilities":{},
            "io.modelcontextprotocol/clientInfo":{"name":"litshop","version":"0.1.0"}})
    }
    fn request_headers(
        &self,
        method: &str,
        identity: Option<&str>,
        initialize: bool,
        req: RequestBuilder,
    ) -> Result<RequestBuilder> {
        let mut req = req
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json");
        if let Some(auth) = &self.authorization {
            req = req.header(AUTHORIZATION, auth.clone());
        }
        if !initialize || self.protocol.modern() {
            req = req.header("MCP-Protocol-Version", self.protocol.version());
        }
        if self.protocol.modern() {
            req = req.header("Mcp-Method", method);
            if let Some(identity) = identity {
                req = req.header("Mcp-Name", header_value(identity)?);
            }
        } else if let Some(session) = &self.session_id {
            req = req.header("Mcp-Session-Id", session.clone());
        }
        Ok(req)
    }
    fn response_headers(&mut self, headers: &HeaderMap, initialize: bool) -> Result<()> {
        let session = unique_header(headers, "Mcp-Session-Id")?;
        if self.protocol.modern() {
            ensure!(
                session.is_none(),
                "Stateless MCP response included a session token"
            );
        } else if initialize {
            if let Some(value) = session {
                let bytes = value.as_bytes();
                ensure!(
                    !bytes.is_empty()
                        && bytes.len() <= 512
                        && bytes.iter().all(|b| matches!(b, 0x21..=0x7e)),
                    "Invalid MCP session token"
                );
                let mut value = value.clone();
                value.set_sensitive(true);
                self.session_id = Some(value);
            }
        } else {
            if let Some(value) = session {
                ensure!(
                    self.session_id.as_ref() == Some(value),
                    "MCP response session identity changed"
                );
            }
        }
        if let Some(version) = unique_header(headers, "MCP-Protocol-Version")? {
            ensure!(
                version.as_bytes() == self.protocol.version().as_bytes(),
                "MCP response protocol version changed"
            );
        }
        Ok(())
    }
    fn discover(&mut self, guard: &dyn Fn() -> bool) -> Result<()> {
        let result = if self.protocol.modern() {
            let r = self.rpc_guarded("server/discover", json!({}), None, &[], guard)?;
            ensure!(
                r["supportedVersions"].as_array().is_some_and(|v| v
                    .iter()
                    .any(|v| v.as_str() == Some(self.protocol.version()))),
                "MCP server did not confirm the explicitly selected protocol"
            );
            self.server_info = server_info_modern(&r)?;
            r
        } else {
            let r = self.rpc_guarded(
                "initialize",
                json!({"protocolVersion":self.protocol.version(),"capabilities":{},
                "clientInfo":{"name":"litshop","version":"0.1.0"}}),
                None,
                &[],
                guard,
            )?;
            ensure!(
                r["protocolVersion"].as_str() == Some(self.protocol.version()),
                "MCP server negotiated a different protocol; no automatic downgrade"
            );
            self.server_info = Some(validate_server_info(&r["serverInfo"])?);
            self.notify_initialized(guard)?;
            r
        };
        ensure!(
            result["capabilities"].is_object()
                && serde_json::to_vec(&result["capabilities"])?.len() <= MAX_DESCRIPTOR,
            "Invalid MCP server capabilities"
        );
        self.capabilities = result["capabilities"].clone();
        Ok(())
    }
    fn notify_initialized(&mut self, guard: &dyn Fn() -> bool) -> Result<()> {
        self.check()?;
        let request = self.request_headers(
            "notifications/initialized",
            None,
            false,
            self.client.post(self.url.clone()),
        )?;
        self.check()?;
        ensure!(
            guard(),
            "MCP connection review revoked before initialized notification"
        );
        let response = request
            .body(json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string())
            .send()
            .map_err(|_| anyhow!("MCP initialization notification failed"))?;
        self.response_headers(response.headers(), false)?;
        ensure!(
            response.status() == StatusCode::ACCEPTED,
            "MCP initialized notification not accepted"
        );
        let empty = read_bounded(response, &self.live, Instant::now() + self.timeout, 0)?;
        ensure!(
            empty.is_empty(),
            "Unexpected MCP notification response body"
        );
        self.check()?;
        ensure!(guard(), "MCP connection review revoked");
        Ok(())
    }
    fn rpc(
        &mut self,
        method: &str,
        params: Value,
        identity: Option<&str>,
        mirrors: &[(String, String)],
    ) -> Result<Value> {
        self.rpc_guarded(method, params, identity, mirrors, &|| true)
    }
    fn rpc_guarded(
        &mut self,
        method: &str,
        mut params: Value,
        identity: Option<&str>,
        mirrors: &[(String, String)],
        guard: &dyn Fn() -> bool,
    ) -> Result<Value> {
        self.check()?;
        if !guard(){return Err(crate::acp::native_research_denied());}
        let mut denied_before_send = false;
        let outcome = (|| -> Result<Value> {
            let id = uuid::Uuid::new_v4().to_string();
            if self.protocol.modern() {
                params["_meta"] = self.modern_meta();
            }
            let payload = serde_json::to_vec(
                &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            )?;
            ensure!(
                payload.len() <= MAX_REQUEST,
                "MCP request exceeds byte budget"
            );
            let initialize = method == "initialize";
            let mut req = self.request_headers(
                method,
                identity,
                initialize,
                self.client.post(self.url.clone()),
            )?;
            for (name, value) in mirrors {
                let mut header = HeaderValue::from_str(value)
                    .map_err(|_| anyhow!("Invalid reviewed MCP header"))?;
                header.set_sensitive(true);
                req = req.header(
                    HeaderName::from_bytes(name.as_bytes())
                        .map_err(|_| anyhow!("Invalid reviewed MCP header name"))?,
                    header,
                );
            }
            // No automatic retry even for a connection/protocol failure.
            self.check()?;
            let deadline = Instant::now() + self.timeout;
            if !guard() {
                denied_before_send = true;
                return Err(crate::acp::native_research_denied());
            }
            let response = req.body(payload).send().map_err(|_| {
                anyhow!("MCP HTTP transport failed or timed out; remote outcome may be uncertain")
            })?;
            self.response_headers(response.headers(), initialize)?;
            if response.status() == StatusCode::UNAUTHORIZED {
                return Err(anyhow!("MCP authentication required or invalid; automatic OAuth discovery is not supported"));
            }
            ensure!(
                response.status() == StatusCode::OK,
                "MCP HTTP status {}; no redirect, retry or downgrade",
                response.status().as_u16()
            );
            let kind = content_type(response.headers())?;
            let rpc = if kind == "application/json" {
                if let Some(len) = unique_header(response.headers(), CONTENT_LENGTH.as_str())? {
                    ensure!(
                        len.to_str()
                            .ok()
                            .and_then(|s| s.parse::<usize>().ok())
                            .is_some_and(|n| n <= MAX_RESPONSE),
                        "MCP response exceeds byte budget"
                    );
                }
                parse_json(&read_bounded(response, &self.live, deadline, MAX_RESPONSE)?)?
            } else {
                read_sse(response, &self.live, deadline)?
            };
            let value = rpc_result(rpc, &id)?;
            if self.protocol.modern() {
                ensure!(value.get("resultType").is_none_or(|v|v.as_str()==Some("complete"))
                    && value.get("inputRequests").is_none() && value.get("requestState").is_none(),
                    "Unsupported MCP multi-round-trip or extension result; no automatic input or retry");
                if matches!(
                    method,
                    "server/discover" | "tools/list" | "resources/list" | "resources/read"
                ) {
                    ensure!(
                        value["ttlMs"].as_u64().is_some()
                            && matches!(value["cacheScope"].as_str(), Some("public" | "private")),
                        "Modern MCP cacheable result lacks valid cache hints"
                    );
                }
                if method != "server/discover" {
                    ensure!(
                        server_info_modern(&value)? == self.server_info,
                        "MCP self-reported server identity changed"
                    );
                }
            }
            self.check()?;
            Ok(value)
        })();
        if outcome.is_err() && !denied_before_send {
            self.fail();
        }
        let result = outcome?;
        ensure!(
            guard(),
            "MCP call grant revoked; remote outcome may already exist"
        );
        Ok(result)
    }
    fn review_server(&self) -> McpReviewServer {
        McpReviewServer {
            server_id: self.id.clone(),
            endpoint: self.url.clone(),
            protocol: self.protocol,
            self_reported_identity: self.server_info.clone(),
            network_summary: self.route.summary(),
        }
    }
    fn catalog(&self, kind: CatalogKind) -> &Catalog {
        match kind {
            CatalogKind::Tools => &self.tools,
            CatalogKind::Resources => &self.resources,
        }
    }
    fn catalog_mut(&mut self, kind: CatalogKind) -> &mut Catalog {
        match kind {
            CatalogKind::Tools => &mut self.tools,
            CatalogKind::Resources => &mut self.resources,
        }
    }
    /// Each opaque pagination cursor is reviewed explicitly. A fresh first
    /// page resets the previous catalog/review epoch; no implicit pagination.
    pub fn prepare_catalog(
        &self,
        kind: CatalogKind,
        cursor: Option<String>,
    ) -> Result<McpCatalogReview> {
        self.check()?;
        ensure!(
            self.capabilities[kind.key()].is_object(),
            "MCP server did not advertise requested catalog"
        );
        let state = self.catalog(kind);
        if let Some(next) = &cursor {
            ensure!(
                state.fresh()
                    && state.next.as_ref() == Some(next)
                    && state.pages < MAX_PAGES
                    && bounded_text(next, MAX_CURSOR),
                "Unreviewed, stale or exhausted MCP pagination cursor"
            );
        }
        Ok(McpCatalogReview {
            owner: self.owner.clone(),
            kind,
            cursor,
            revision: state.revision,
            expires: Instant::now() + REVIEW_TTL,
            server: self.review_server(),
        })
    }
    pub fn execute_catalog(
        &mut self,
        review: McpCatalogReview,
        approved: bool,
    ) -> Result<McpCatalogPage> {
        self.check()?;
        ensure!(
            approved
                && Instant::now() < review.expires
                && Arc::ptr_eq(&self.owner, &review.owner)
                && self.catalog(review.kind).revision == review.revision,
            "Current exact MCP catalog approval required"
        );
        if let Some(next) = &review.cursor {
            let state = self.catalog(review.kind);
            ensure!(
                state.fresh() && state.next.as_ref() == Some(next) && state.pages < MAX_PAGES,
                "MCP pagination changed; review again"
            );
        }
        let params = review
            .cursor
            .as_ref()
            .map_or_else(|| json!({}), |cursor| json!({"cursor":cursor}));
        let result = self.rpc(review.kind.method(), params, None, &[])?;
        let outcome = self.accept_page(review.kind, review.cursor, result);
        if outcome.is_err() {
            self.fail();
        }
        let page = outcome?;
        self.check()?;
        Ok(page)
    }
    fn accept_page(
        &mut self,
        kind: CatalogKind,
        cursor: Option<String>,
        result: Value,
    ) -> Result<McpCatalogPage> {
        let modern = self.protocol.modern();
        let state = self.catalog_mut(kind);
        let revision = state
            .revision
            .checked_add(1)
            .context_safe("MCP catalog epoch exhausted")?;
        if cursor.is_none() {
            *state = Catalog::default();
            state.first = Some(Instant::now());
        }
        state.revision = revision;
        ensure!(state.pages < MAX_PAGES, "MCP pagination budget exceeded");
        state.pages += 1;
        let data = result[kind.key()]
            .as_array()
            .context_safe("Invalid MCP catalog result")?;
        ensure!(
            data.len() <= MAX_CATALOG_ENTRIES,
            "MCP catalog page budget exceeded"
        );
        let mut accepted = Vec::new();
        let mut rejected_tools = Vec::new();
        for item in data {
            let identity = item[kind.identity()]
                .as_str()
                .context_safe("MCP catalog item identity missing")?;
            ensure!(
                bounded_text(identity, MAX_CURSOR) && item.is_object(),
                "Invalid MCP catalog identity"
            );
            let size = serde_json::to_vec(item)?.len();
            ensure!(
                size <= MAX_DESCRIPTOR
                    && state.seen.len() < MAX_CATALOG_ENTRIES
                    && state.seen.insert(identity.into()),
                "Duplicate or oversized MCP catalog descriptor"
            );
            state.bytes = state
                .bytes
                .checked_add(size)
                .context_safe("MCP catalog byte overflow")?;
            ensure!(
                state.bytes <= MAX_CATALOG_BYTES,
                "MCP catalog byte budget exceeded"
            );
            if kind == CatalogKind::Tools {
                if !item["inputSchema"].is_object()
                    || (modern && schema_headers(&item["inputSchema"]).is_err())
                {
                    rejected_tools.push((
                        identity.to_owned(),
                        "Invalid/unsupported input schema or mirrored header annotation".into(),
                    ));
                    continue;
                }
            }
            state.entries.insert(identity.into(), item.clone());
            accepted.push(item.clone());
        }
        let next = match result.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let cursor = v.as_str().context_safe("Invalid MCP pagination cursor")?;
                ensure!(
                    bounded_text(cursor, MAX_CURSOR) && Some(cursor) != state.next.as_deref(),
                    "Repeated or invalid MCP pagination cursor"
                );
                Some(cursor.to_owned())
            }
        };
        // Detect non-adjacent cycles as well; separate from item identities.
        if let Some(next) = &next {
            ensure!(
                state.seen.insert(format!("\0cursor:{next}")),
                "Cyclic MCP pagination cursor"
            );
            ensure!(state.pages < MAX_PAGES, "MCP pagination budget exhausted");
        }
        state.next = next.clone();
        Ok(McpCatalogPage {
            entries: accepted,
            next_cursor: next,
            rejected_tools,
        })
    }
    pub fn prepare_tool_call(&self, name: &str, arguments: Value) -> Result<McpCallReview> {
        ensure!(
            arguments.is_object() && serde_json::to_vec(&arguments)?.len() <= MAX_REQUEST,
            "MCP tool arguments must be a bounded JSON object"
        );
        self.prepare_call(CatalogKind::Tools, name, Some(arguments))
    }
    /// The URI is an opaque, catalog-listed identifier for the REMOTE
    /// provider. It is not interpreted as a local filepath or fetched.
    pub fn prepare_resource_read(&self, uri: &str) -> Result<McpCallReview> {
        self.prepare_call(CatalogKind::Resources, uri, None)
    }
    fn prepare_call(
        &self,
        kind: CatalogKind,
        identity: &str,
        arguments: Option<Value>,
    ) -> Result<McpCallReview> {
        self.check()?;
        let state = self.catalog(kind);
        ensure!(
            state.fresh(),
            "Refresh the MCP catalog before preparing a call"
        );
        let descriptor = state
            .entries
            .get(identity)
            .context_safe("MCP item is not in the reviewed catalog")?
            .clone();
        let mirrors = if let Some(args) = &arguments {
            mirrored_headers(&descriptor, args, self.protocol.modern())?
        } else {
            vec![]
        };
        Ok(McpCallReview {
            owner: self.owner.clone(),
            kind,
            identity: identity.into(),
            descriptor,
            arguments,
            revision: state.revision,
            expires: Instant::now() + REVIEW_TTL,
            mirrors,
            server: self.review_server(),
        })
    }
    /// A new explicit approval is required for every tool invocation,
    /// including read-only annotations. Tool side effects are provider
    /// controlled and cannot be reversed by cancellation.
    pub fn execute_call(&mut self, review: McpCallReview, approved: bool) -> Result<McpResult> {
        self.execute_call_guarded(review, approved, &|| true)
    }
    pub(crate) fn execute_call_guarded(
        &mut self,
        review: McpCallReview,
        approved: bool,
        guard: &dyn Fn() -> bool,
    ) -> Result<McpResult> {
        self.check()?;
        let state = self.catalog(review.kind);
        ensure!(
            approved
                && Instant::now() < review.expires
                && Arc::ptr_eq(&self.owner, &review.owner)
                && state.fresh()
                && state.revision == review.revision
                && state.entries.get(&review.identity) == Some(&review.descriptor),
            "Current exact MCP call approval required"
        );
        let params = match review.kind {
            CatalogKind::Tools => {
                let args = review
                    .arguments
                    .as_ref()
                    .context_safe("Reviewed tool arguments missing")?;
                ensure!(
                    mirrored_headers(&review.descriptor, args, self.protocol.modern())?
                        == review.mirrors,
                    "MCP reviewed headers changed"
                );
                json!({"name":review.identity,"arguments":args})
            }
            CatalogKind::Resources => json!({"uri":review.identity}),
        };
        let result = self.rpc_guarded(
            review.method(),
            params,
            Some(&review.identity),
            &review.mirrors,
            guard,
        )?;
        let tool_reported_error = result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.check()?;
        Ok(McpResult {
            untrusted: result,
            tool_reported_error,
        })
    }
    /// Explicit legacy session teardown only. Drop/revoke never issues HTTP.
    /// A faulted connection cannot be silently revived to send a DELETE.
    pub fn disconnect(mut self, approved: bool) -> Result<()> {
        ensure!(approved, "Explicit MCP disconnect approval required");
        if self.session_id.is_some() {
            self.check()?;
            let mut req = self
                .client
                .delete(self.url.clone())
                .header("MCP-Protocol-Version", self.protocol.version());
            if let Some(session) = &self.session_id {
                req = req.header("Mcp-Session-Id", session.clone());
            }
            if let Some(auth) = &self.authorization {
                req = req.header(AUTHORIZATION, auth.clone());
            }
            self.check()?;
            let response = req
                .send()
                .map_err(|_| anyhow!("MCP session termination uncertain"))?;
            self.response_headers(response.headers(), false)?;
            ensure!(
                matches!(
                    response.status(),
                    StatusCode::OK | StatusCode::NO_CONTENT | StatusCode::METHOD_NOT_ALLOWED
                ),
                "MCP session termination rejected"
            );
        }
        self.fail();
        Ok(())
    }
}
impl Drop for McpClient {
    fn drop(&mut self) {
        self.fail();
    }
}

fn unique_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a HeaderValue>> {
    let mut values = headers.get_all(name).iter();
    let value = values.next();
    ensure!(
        values.next().is_none(),
        "Ambiguous duplicate MCP HTTP header"
    );
    Ok(value)
}
fn content_type(headers: &HeaderMap) -> Result<&'static str> {
    let raw = unique_header(headers, CONTENT_TYPE.as_str())?
        .context_safe("MCP response missing content type")?;
    let value = raw
        .to_str()
        .map_err(|_| anyhow!("Invalid MCP response content type"))?;
    let mime = value.split(';').next().unwrap_or("").trim();
    if mime.eq_ignore_ascii_case("application/json") {
        Ok("application/json")
    } else if mime.eq_ignore_ascii_case("text/event-stream") {
        Ok("text/event-stream")
    } else {
        Err(anyhow!("Unsupported MCP response content type"))
    }
}
fn read_bounded(
    mut response: impl Read,
    live: &AtomicBool,
    deadline: Instant,
    cap: usize,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        ensure!(
            live.load(Ordering::Acquire) && Instant::now() < deadline,
            "MCP response revoked or timed out; remote outcome uncertain"
        );
        let n = response
            .read(&mut buffer)
            .map_err(|_| anyhow!("MCP response read failed or timed out"))?;
        if n == 0 {
            break;
        }
        ensure!(output.len() + n <= cap, "MCP response exceeds byte budget");
        output.extend_from_slice(&buffer[..n]);
    }
    Ok(output)
}
/// Parse exact manually entered arguments without collapsing duplicate fields.
pub fn parse_mcp_arguments(raw: &str) -> Result<Value> {
    ensure!(raw.len() <= MAX_REQUEST, "MCP arguments exceed byte budget");
    let value = parse_json(raw.as_bytes())?;
    ensure!(value.is_object(), "MCP arguments must be a JSON object");
    Ok(value)
}
fn parse_json(bytes: &[u8]) -> Result<Value> {
    decode(bytes, JsonPolicy::Acp).map_err(|_| anyhow!("Invalid or ambiguous MCP JSON response"))
}
fn rpc_result(raw: Value, id: &str) -> Result<Value> {
    ensure!(
        raw.is_object()
            && raw["jsonrpc"] == "2.0"
            && raw["id"].as_str() == Some(id)
            && raw.get("method").is_none(),
        "MCP response ID or message type mismatch; server requests are not supported"
    );
    match (raw.get("result"), raw.get("error")) {
        (Some(result), None) if result.is_object() => Ok(result.clone()),
        (None, Some(error)) => Err(anyhow!(
            "MCP server returned RPC error code {}",
            error["code"].as_i64().unwrap_or(0)
        )),
        _ => Err(anyhow!("Invalid MCP RPC result")),
    }
}
fn validate_server_info(info: &Value) -> Result<Value> {
    ensure!(
        info.is_object()
            && info["name"].as_str().is_some_and(|s| bounded_text(s, 256))
            && info["version"]
                .as_str()
                .is_some_and(|s| bounded_text(s, 256))
            && serde_json::to_vec(info)?.len() <= MAX_DESCRIPTOR,
        "Invalid MCP server identity"
    );
    Ok(info.clone())
}
fn server_info_modern(result: &Value) -> Result<Option<Value>> {
    ensure!(
        result.get("_meta").is_none_or(Value::is_object),
        "Invalid MCP response metadata"
    );
    result
        .get("_meta")
        .and_then(|meta| meta.get("io.modelcontextprotocol/serverInfo"))
        .map(validate_server_info)
        .transpose()
}
fn read_sse(response: impl Read, live: &AtomicBool, deadline: Instant) -> Result<Value> {
    // Request-scoped SSE only: comments and bounded message framing. Never
    // open a GET stream, resume an event, answer server requests/notifications
    // or treat supplied event IDs as retrieval instructions.
    let mut reader = BufReader::new(response);
    let mut line = Vec::new();
    let mut data = Vec::new();
    let mut total = 0usize;
    let mut events = 0usize;
    loop {
        ensure!(
            live.load(Ordering::Acquire) && Instant::now() < deadline,
            "MCP SSE revoked or timed out; remote outcome uncertain"
        );
        let available = reader
            .fill_buf()
            .map_err(|_| anyhow!("MCP SSE read failed or timed out"))?;
        ensure!(!available.is_empty(), "MCP SSE ended before final response");
        let count = available
            .iter()
            .position(|b| *b == b'\n')
            .map_or(available.len(), |n| n + 1);
        let newline = available[count - 1] == b'\n';
        total += count;
        ensure!(
            total <= MAX_RESPONSE && line.len() + count <= MAX_SSE_LINE,
            "MCP SSE exceeds byte budget"
        );
        line.extend_from_slice(&available[..count]);
        reader.consume(count);
        if !newline {
            continue;
        }
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() {
            if !data.is_empty() {
                events += 1;
                ensure!(events <= MAX_SSE_EVENTS, "MCP SSE event budget exceeded");
                let message = parse_json(&data)?;
                // No server-initiated methods or notifications are offered by
                // this narrow request/response client. Fail closed if asked.
                ensure!(
                    message.get("method").is_none(),
                    "MCP SSE server requests/notifications unsupported"
                );
                return Ok(message);
            }
        } else if line.starts_with(b":") {
        } else if let Some(payload) = line.strip_prefix(b"data:") {
            let payload = payload.strip_prefix(b" ").unwrap_or(payload);
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(payload);
        } else if let Some(event) = line.strip_prefix(b"event:") {
            let event = event.strip_prefix(b" ").unwrap_or(event);
            ensure!(
                event.is_empty() || event == b"message",
                "Unsupported MCP SSE event"
            );
        } else if line.starts_with(b"id:") || line.starts_with(b"retry:") {
        } else {
            return Err(anyhow!("Unsupported MCP SSE field"));
        }
        line.clear();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        io::Write,
        net::{TcpListener, TcpStream},
    };
    pub(crate) struct Wire {
        pub(crate) method: String,
        pub(crate) headers: BTreeMap<String, String>,
        pub(crate) body: Value,
    }
    pub(crate) type Step = Box<dyn FnOnce(Wire, &mut TcpStream) + Send>;
    pub(crate) fn step(f: impl FnOnce(Wire, &mut TcpStream) + Send + 'static) -> Step {
        Box::new(f)
    }
    pub(crate) fn fixture(steps: Vec<Step>) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let join = thread::spawn(move || {
            for step in steps {
                let deadline = Instant::now() + Duration::from_secs(5);
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(s) => break s,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "expected MCP call never arrived");
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("{e}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut reader = BufReader::new(&mut stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let method = line.split_whitespace().next().unwrap().to_owned();
                assert_eq!(line.split_whitespace().nth(1), Some("/mcp"));
                let mut headers = BTreeMap::new();
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    let (k, v) = line.split_once(':').unwrap();
                    headers.insert(k.to_ascii_lowercase(), v.trim().to_owned());
                }
                let len = headers
                    .get("content-length")
                    .map_or(0, |n| n.parse().unwrap());
                let mut raw = vec![0; len];
                reader.read_exact(&mut raw).unwrap();
                let body = if len > 0 {
                    serde_json::from_slice(&raw).unwrap()
                } else {
                    Value::Null
                };
                drop(reader);
                step(
                    Wire {
                        method,
                        headers,
                        body,
                    },
                    &mut stream,
                );
            }
        });
        (url, join)
    }
    fn respond(stream: &mut TcpStream, status: &str, kind: &str, extra: &str, body: &str) {
        let header=format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",body.len());
        let _ = stream
            .write_all(header.as_bytes())
            .and_then(|_| stream.write_all(body.as_bytes()))
            .and_then(|_| stream.flush());
    }
    pub(crate) fn rpc_reply(w: &Wire, stream: &mut TcpStream, result: Value, extra: &str) {
        respond(
            stream,
            "200 OK",
            "application/json",
            extra,
            &json!({"jsonrpc":"2.0","id":w.body["id"],"result":result}).to_string(),
        );
    }
    fn sse_reply(w: &Wire, stream: &mut TcpStream, result: Value) {
        let data=format!(": progress\r\nevent: message\r\ndata: {{\"jsonrpc\":\"2.0\",\r\ndata: \"id\":{},\"result\":{}}}\r\n\r\n",w.body["id"],result);
        respond(stream, "200 OK", "text/event-stream", "", &data);
    }
    fn connect(url: &str, protocol: McpProtocol) -> McpClient {
        McpConnectReview::prepare(
            "fixture".into(),
            url,
            protocol,
            McpAuthentication::None,
            Duration::from_secs(2),
        )
        .unwrap()
        .approve(true, None)
        .unwrap()
    }
    fn catalog(client: &mut McpClient, kind: CatalogKind, next: Option<String>) -> McpCatalogPage {
        let r = client.prepare_catalog(kind, next).unwrap();
        client.execute_catalog(r, true).unwrap()
    }
    fn legacy_steps() -> Vec<Step> {
        vec![
            step(|w, s| {
                assert_eq!(w.body["method"], "initialize");
                assert!(!w.headers.contains_key("mcp-session-id"));
                rpc_reply(
                    &w,
                    s,
                    json!({"protocolVersion":"2025-11-25","capabilities":{"tools":{},"resources":{}},"serverInfo":{"name":"fixture","version":"1"}}),
                    "Mcp-Session-Id: owned\r\n",
                );
            }),
            step(|w, s| {
                assert_eq!(w.body["method"], "notifications/initialized");
                assert_eq!(w.headers["mcp-session-id"], "owned");
                assert_eq!(w.headers["mcp-protocol-version"], "2025-11-25");
                respond(s, "202 Accepted", "application/json", "", "");
            }),
        ]
    }
    pub(crate) fn modern(result: Value) -> Value {
        let mut result = result;
        result["resultType"] = json!("complete");
        result["ttlMs"] = json!(0);
        result["cacheScope"] = json!("private");
        result["_meta"] =
            json!({"io.modelcontextprotocol/serverInfo":{"name":"fixture","version":"1"}});
        result
    }
    pub(crate) fn modern_steps() -> Vec<Step> {
        vec![step(|w, s| {
            assert_eq!(w.body["method"], "server/discover");
            assert_eq!(w.headers["mcp-method"], "server/discover");
            assert_eq!(w.headers["mcp-protocol-version"], "2026-07-28");
            assert_eq!(
                w.body["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"],
                "2026-07-28"
            );
            assert!(!w.headers.contains_key("mcp-session-id"));
            rpc_reply(
                &w,
                s,
                modern(
                    json!({"supportedVersions":["2026-07-28"],"capabilities":{"tools":{},"resources":{}}}),
                ),
                "",
            );
        })]
    }
    pub(crate) fn plain_tool(name: &str) -> Value {
        json!({"name":name,"inputSchema":{"type":"object","properties":{}}})
    }
    #[test]
    fn actual_legacy_session_review_pagination_call_resource_sse_disconnect() {
        let mut scripts = legacy_steps();
        scripts.extend([
            step(|w, s| {
                assert_eq!(w.body["method"], "tools/list");
                rpc_reply(
                    &w,
                    s,
                    json!({"tools":[plain_tool("search")],"nextCursor":"next"}),
                    "",
                );
            }),
            step(|w, s| {
                assert_eq!(w.body["params"]["cursor"], "next");
                rpc_reply(&w, s, json!({"tools":[plain_tool("other")]}), "");
            }),
            step(|w, s| {
                assert_eq!(w.body["method"], "tools/call");
                assert_eq!(
                    w.body["params"],
                    json!({"name":"search","arguments":{"query":"paper"}})
                );
                rpc_reply(
                    &w,
                    s,
                    json!({"content":[{"type":"text","text":"untrusted"}]}),
                    "",
                );
            }),
            step(|w, s| {
                assert_eq!(w.body["method"], "resources/list");
                rpc_reply(
                    &w,
                    s,
                    json!({"resources":[{"uri":"file:///remote/opaque","name":"paper"}]}),
                    "",
                );
            }),
            step(|w, s| {
                assert_eq!(w.body["params"]["uri"], "file:///remote/opaque");
                sse_reply(
                    &w,
                    s,
                    json!({"contents":[{"uri":"file:///remote/opaque","text":"data"}]}),
                );
            }),
            step(|w, s| {
                assert_eq!(w.method, "DELETE");
                assert_eq!(w.headers["mcp-session-id"], "owned");
                respond(s, "204 No Content", "application/json", "", "");
            }),
        ]);
        let (url, join) = fixture(scripts);
        let mut c = connect(&url, McpProtocol::V2025_11_25);
        let page = catalog(&mut c, CatalogKind::Tools, None);
        assert_eq!(page.entries.len(), 1);
        assert!(c
            .prepare_catalog(CatalogKind::Tools, Some("random".into()))
            .is_err());
        let stale = c
            .prepare_tool_call("search", json!({"query":"old"}))
            .unwrap();
        catalog(&mut c, CatalogKind::Tools, page.next_cursor);
        assert!(c.execute_call(stale, true).is_err());
        assert!(c.prepare_tool_call("missing", json!({})).is_err());
        let denied = c.prepare_tool_call("search", json!({})).unwrap();
        assert!(c.execute_call(denied, false).is_err());
        let call = c
            .prepare_tool_call("search", json!({"query":"paper"}))
            .unwrap();
        assert_eq!(call.method(), "tools/call");
        assert_eq!(call.arguments(), Some(&json!({"query":"paper"})));
        assert_eq!(
            c.execute_call(call, true).unwrap().untrusted["content"][0]["text"],
            "untrusted"
        );
        catalog(&mut c, CatalogKind::Resources, None);
        let read = c.prepare_resource_read("file:///remote/opaque").unwrap();
        assert_eq!(
            c.execute_call(read, true).unwrap().untrusted["contents"][0]["text"],
            "data"
        );
        c.disconnect(true).unwrap();
        join.join().unwrap();
    }
    #[test]
    fn actual_modern_stateless_headers_and_sse() {
        let mut scripts = modern_steps();
        scripts.extend([
            step(|w,s|{
                assert_eq!(w.headers["mcp-method"],"tools/list");assert!(!w.headers.contains_key("mcp-session-id"));
                let tool=json!({"name":"查询","inputSchema":{"type":"object","properties":{"nested":{"type":"object","properties":{"region":{"type":"string","x-mcp-header":"Region"}}},"count":{"type":"integer","x-mcp-header":"Count"},"flag":{"type":"boolean","x-mcp-header":"Flag"}}}});
                let invalid=json!({"name":"bad","inputSchema":{"type":"object","allOf":[{"type":"string","x-mcp-header":"bad"}]}});
                rpc_reply(&w,s,modern(json!({"tools":[tool,invalid]})),"");
            }),
            step(|w,s|{
                assert_eq!(w.headers["mcp-method"],"tools/call");assert_eq!(w.headers["mcp-name"],header_value("查询").unwrap());
                assert_eq!(w.headers["mcp-param-region"],header_value("中文").unwrap());
                assert_eq!(w.headers["mcp-param-count"],"3");assert_eq!(w.headers["mcp-param-flag"],"true");
                assert_eq!(w.body["params"]["arguments"],json!({"nested":{"region":"中文"},"count":3,"flag":true}));
                sse_reply(&w,s,modern(json!({"content":[{"type":"text","text":"remote"}],"isError":true})));
            }),
        ]);
        let (url, join) = fixture(scripts);
        let mut c = connect(&url, McpProtocol::V2026_07_28);
        let page = catalog(&mut c, CatalogKind::Tools, None);
        assert_eq!(page.entries.len(), 1);
        assert_eq!(page.rejected_tools.len(), 1);
        assert!(c.prepare_tool_call("bad", json!({})).is_err());
        let call = c
            .prepare_tool_call(
                "查询",
                json!({"nested":{"region":"中文"},"count":3,"flag":true}),
            )
            .unwrap();
        assert_eq!(call.mirrored_headers().len(), 3);
        let result = c.execute_call(call, true).unwrap();
        assert!(result.tool_reported_error);
        c.disconnect(true).unwrap();
        join.join().unwrap();
    }
    #[test]
    fn endpoint_policy_and_header_schema_fail_closed() {
        let route = ResolvedRoute::direct();
        for raw in [
            "http://8.8.8.8/mcp",
            "https://192.168.1.1/mcp",
            "https://169.254.169.254/latest",
            "http://[::ffff:127.0.0.1]/mcp",
            "http://user@localhost/mcp",
            "http://localhost/mcp?q=x",
            "http://localhost/mcp#x",
        ] {
            assert!(EndpointPlan::prepare(raw, &route).is_err(), "{raw}");
        }
        assert!(EndpointPlan::prepare("http://[::1]:1234/mcp", &route).is_ok());
        assert_eq!(
            EndpointPlan::prepare("http://localhost:1234/mcp", &route)
                .unwrap()
                .addresses
                .len(),
            2
        );
        assert!(EndpointPlan::prepare("https://8.8.8.8/mcp", &route).is_ok());
        assert!(header_value("=?base64?fake?=")
            .unwrap()
            .starts_with("=?base64?PT"));
        assert!(schema_headers(&json!({"properties":{"x":{"type":"string","x-mcp-header":"same"},"y":{"type":"integer","x-mcp-header":"SAME"}}})).is_err());
        assert!(schema_headers(
            &json!({"properties":{"x":{"type":"object","x-mcp-header":"bad"}}})
        )
        .is_err());
    }
    #[test]
    fn actual_redirect_and_session_mismatch_never_retry() {
        for mismatch in [false, true] {
            let mut scripts = legacy_steps();
            scripts.push(step(move |w, s| {
                if mismatch {
                    rpc_reply(&w, s, json!({"tools":[]}), "Mcp-Session-Id: attacker\r\n")
                } else {
                    respond(
                        s,
                        "302 Found",
                        "application/json",
                        "Location: http://127.0.0.1:9/evil\r\n",
                        "",
                    )
                }
            }));
            let (url, join) = fixture(scripts);
            let mut c = connect(&url, McpProtocol::V2025_11_25);
            let review = c.prepare_catalog(CatalogKind::Tools, None).unwrap();
            assert!(c.execute_catalog(review, true).is_err());
            assert!(!c.revocation().is_live());
            assert!(c.prepare_catalog(CatalogKind::Tools, None).is_err());
            join.join().unwrap();
        }
    }
    #[test]
    fn actual_malformed_oversize_auth_and_input_required_fail_closed() {
        for case in 0..4 {
            let mut scripts = modern_steps();
            scripts.push(step(move|w,s|match case{
                0=>respond(s,"200 OK","application/json","","{\"jsonrpc\":\"2.0\",\"id\":\"a\",\"id\":\"b\",\"result\":{}}"),
                1=>{let _=s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",MAX_RESPONSE+1).as_bytes());},
                2=>respond(s,"401 Unauthorized","application/json","WWW-Authenticate: Bearer\r\n",""),
                _=>rpc_reply(&w,s,json!({"resultType":"inputRequired","inputRequests":[{}]}),""),
            }));
            let (url, join) = fixture(scripts);
            let mut c = connect(&url, McpProtocol::V2026_07_28);
            let review = c.prepare_catalog(CatalogKind::Tools, None).unwrap();
            assert!(c.execute_catalog(review, true).is_err());
            assert!(!c.revocation().is_live());
            join.join().unwrap();
        }
    }
    #[test]
    fn actual_inflight_revoke_and_timeout_suppress_results() {
        for revoked in [false, true] {
            let mut scripts = modern_steps();
            scripts.push(step(|w, s| {
                rpc_reply(&w, s, modern(json!({"tools":[plain_tool("search")]})), "")
            }));
            let (entered_tx, entered_rx) = mpsc::sync_channel(1);
            let (resume_tx, resume_rx) = mpsc::sync_channel(1);
            scripts.push(step(move |w, s| {
                entered_tx.send(()).unwrap();
                // The owner releases this exact request after revocation, or
                // after the client has actually timed out. No assumed sleep
                // duration and no race against slow fixture setup.
                resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                rpc_reply(&w, s, modern(json!({"content":[]})), "");
            }));
            let (url, join) = fixture(scripts);
            let mut c = McpConnectReview::prepare(
                "fixture".into(),
                &url,
                McpProtocol::V2026_07_28,
                McpAuthentication::None,
                Duration::from_secs(3),
            )
            .unwrap()
            .approve(true, None)
            .unwrap();
            catalog(&mut c, CatalogKind::Tools, None);
            let r = c.prepare_tool_call("search", json!({})).unwrap();
            let lease = c.revocation();
            let owner_resume=resume_tx.clone();
            let owner = thread::spawn(move || {
                entered_rx.recv_timeout(Duration::from_secs(8)).unwrap();
                if revoked {
                    lease.revoke();
                    owner_resume.send(()).unwrap();
                }
            });
            let result=c.execute_call(r,true);
            if !revoked {
                resume_tx.send(()).unwrap();
            }
            assert!(result.is_err());
            assert!(!c.revocation().is_live());
            owner.join().unwrap();
            join.join().unwrap();
        }
    }
}
