//! Device-local module-specific proxy routing.
//!
//! An immutable resolved route is used by each HTTP client or trusted
//! subprocess launch. No environment variable of the parent is mutated.
//! Child environment variables are configuration, not a network sandbox:
//! an external executable may ignore them. Never infer enforcement from them.
//!
//! The System option reads conventional proxy environment settings. It does
//! not implement native Windows/macOS desktop proxy autodiscovery or PAC/WPAD;
//! if settings are unavailable or conflict, resolving System fails instead
//! of silently selecting a direct route. Explicit routes do not read ambient
//! proxy settings. Proxy authentication is intentionally not yet supported:
//! credential-bearing URLs are rejected and cannot enter device configuration.
use anyhow::{anyhow, ensure, Context, Result};
use fs2::FileExt;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fmt,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use url::{Host, Url};

const SETTINGS_VERSION: u32 = 1;
const MAX_SETTINGS_BYTES: u64 = 256 * 1024;
const MAX_ROUTES: usize = 256;
const MAX_BYPASS: usize = 128;

/// A device-owned module identifier, not an endpoint URL or a credential.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(tag = "module", content = "id", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProxyTarget {
    Default,
    Registry,
    Download,
    AgentDefault,
    Agent(String),
    Literature,
    WebDav(String),
    Auth,
    Mcp(String),
}

impl ProxyTarget {
    fn validate(&self) -> Result<()> {
        if let Self::Agent(id) | Self::WebDav(id) | Self::Mcp(id) = self {
            ensure!(
                !id.is_empty() && id.len() <= 128
                    && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
                "Invalid network module identifier"
            );
        }
        Ok(())
    }
}

/// Explicit endpoint must be HTTP(S), SOCKS5, or SOCKS5H, without credentials,
/// query, fragment or resource path. Bypass entries are literal IP addresses,
/// IP CIDR ranges, exact DNS names or DNS suffixes starting with a dot.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProxyRoute {
    #[default]
    Direct,
    System,
    Explicit {
        endpoint: String,
        #[serde(default)]
        bypass: Vec<String>,
    },
}

impl fmt::Debug for ProxyRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct => f.write_str("Direct"),
            Self::System => f.write_str("System"),
            Self::Explicit { endpoint, bypass } => {
                // Public enum variants can be constructed before validation.
                // Never display an unvalidated URL, even through Debug.
                let safe = endpoint_url(endpoint).ok();
                f.debug_struct("Explicit")
                    .field("endpoint", &safe.as_ref().map(|v| v.as_str()).unwrap_or("<invalid>"))
                    .field("bypass_count", &bypass.len())
                    .finish()
            }
        }
    }
}

impl ProxyRoute {
    pub fn validate(&self) -> Result<()> {
        self.normalized().map(|_| ())
    }

    fn normalized(&self) -> Result<Self> {
        match self {
            Self::Direct => Ok(Self::Direct),
            Self::System => Ok(Self::System),
            Self::Explicit { endpoint, bypass } => {
                let url = endpoint_url(endpoint)?;
                let bypass = normalize_bypass(bypass)?;
                Ok(Self::Explicit {
                    endpoint: url.to_string(),
                    bypass,
                })
            }
        }
    }
}

fn endpoint_url(input: &str) -> Result<Url> {
    ensure!(input.len() <= 1024 && !input.is_empty() && !input.chars().any(char::is_control),
        "Invalid proxy endpoint");
    let url = Url::parse(input).map_err(|_| anyhow!("Invalid proxy endpoint URI"))?;
    ensure!(matches!(url.scheme(), "http" | "https" | "socks5" | "socks5h"),
        "Unsupported proxy protocol; use HTTP, HTTPS, SOCKS5 or SOCKS5H");
    // Reject even empty userinfo as well as conventional username/password.
    let authority = input.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    ensure!(!authority.contains('@') && url.username().is_empty() && url.password().is_none(),
        "Proxy credentials are not supported; enter an endpoint without user information");
    ensure!(url.host().is_some() && url.port_or_known_default().is_some() && matches!(url.path(), "" | "/")
        && url.query().is_none() && url.fragment().is_none(),
        "Proxy endpoint must include a host and port, without path, query or fragment");
    Ok(url)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Bypass {
    Ip(IpAddr),
    Network(IpNet),
    Dns(String),
    Suffix(String),
}

impl Bypass {
    fn parse(raw: &str) -> Result<Self> {
        ensure!(!raw.is_empty() && raw.len() <= 253 && !raw.chars().any(|c| c.is_whitespace() || c.is_control()),
            "Invalid proxy exclusion");
        let unbracket = raw.strip_prefix('[').and_then(|v| v.strip_suffix(']')).unwrap_or(raw);
        if let Ok(ip) = unbracket.parse::<IpAddr>() {
            return Ok(Self::Ip(ip));
        }
        if let Ok(cidr) = raw.parse::<IpNet>() {
            return Ok(Self::Network(cidr.trunc()));
        }
        let suffix = raw.starts_with('.');
        let plain = raw.trim_start_matches('.').trim_end_matches('.');
        ensure!(!plain.is_empty() && plain.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-'|b'.'))
            && plain.split('.').all(|p| !p.is_empty() && p.len() <= 63 && !p.starts_with('-') && !p.ends_with('-')),
            "Proxy exclusions must be literal hosts, dot-prefixed DNS suffixes or IP CIDR ranges (no wildcard/ports)");
        let domain = plain.to_ascii_lowercase();
        Ok(if suffix { Self::Suffix(domain) } else { Self::Dns(domain) })
    }

    fn canonical(&self) -> String {
        match self {
            Self::Ip(ip) => ip.to_string(),
            Self::Network(net) => net.to_string(),
            Self::Dns(name) => name.clone(),
            Self::Suffix(name) => format!(".{name}"),
        }
    }

    fn matches(&self, target: &Url) -> bool {
        match target.host() {
            Some(Host::Ipv4(ip)) => self.matches_ip(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => self.matches_ip(IpAddr::V6(ip)),
            Some(Host::Domain(d)) => {
                let d = d.trim_end_matches('.');
                match self {
                    // Exclusions without a leading dot are exact names.
                    Self::Dns(host) => d.eq_ignore_ascii_case(host),
                    Self::Suffix(host) => d.eq_ignore_ascii_case(host)
                        || d.strip_suffix(host).is_some_and(|p| p.ends_with('.')),
                    _ => false,
                }
            }
            None => false,
        }
    }

    fn matches_ip(&self, ip: IpAddr) -> bool {
        match self {
            Self::Ip(v) => *v == ip,
            Self::Network(v) => v.contains(&ip),
            _ => false,
        }
    }
}

fn normalize_bypass(entries: &[String]) -> Result<Vec<String>> {
    ensure!(entries.len() <= MAX_BYPASS, "Too many proxy exclusions");
    let mut out = BTreeSet::new();
    for entry in entries {
        out.insert(Bypass::parse(entry.trim())?.canonical());
    }
    Ok(out.into_iter().collect())
}

fn literal_loopback(target: &Url) -> bool {
    match target.host() {
        Some(Host::Ipv4(v)) => v.is_loopback(),
        Some(Host::Ipv6(v)) => v.is_loopback() || v.to_ipv4_mapped().is_some_and(|v| v.is_loopback()),
        // No DNS lookup to decide a bypass. The reserved localhost hostname
        // itself is safe; arbitrary public hostnames resolving to private
        // addresses do not inherit this exception.
        Some(Host::Domain(d)) => d.trim_end_matches('.').eq_ignore_ascii_case("localhost"),
        _ => false,
    }
}

/// Snapshot of effective route; values are sanitized and no credentials
/// are retained. Equality permits exact review/revalidation before launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedRoute {
    mode: &'static str,
    http: Option<Url>,
    https: Option<Url>,
    bypass: Vec<Bypass>,
}

impl ResolvedRoute {
    pub fn direct() -> Self {
        Self { mode: "direct", http: None, https: None, bypass: Vec::new() }
    }

    pub fn from_route(route: &ProxyRoute) -> Result<Self> {
        match route.normalized()? {
            ProxyRoute::Direct => Ok(Self::direct()),
            ProxyRoute::Explicit { endpoint, bypass } => {
                let proxy = endpoint_url(&endpoint)?;
                Ok(Self {
                    mode: "explicit",
                    http: Some(proxy.clone()),
                    https: Some(proxy),
                    bypass: bypass.iter().map(|v| Bypass::parse(v)).collect::<Result<_>>()?,
                })
            }
            ProxyRoute::System => Self::from_environment(|key| env::var_os(key)),
        }
    }

    fn from_environment(get: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        // An ambiguous case pair is a configuration error rather than a
        // hidden precedence difference between reqwest, node and other CLIs.
        fn value(get: &impl Fn(&str) -> Option<OsString>, key: &str) -> Result<Option<String>> {
            fn checked(v: Option<OsString>) -> Result<Option<String>> {
                v.map(|s| s.into_string().map_err(|_| anyhow!("Proxy environment contains a non-UTF-8 value")))
                    .transpose()
                    .map(|v| v.filter(|s| !s.trim().is_empty()))
            }
            let upper = checked(get(key))?;
            let lower = checked(get(&key.to_ascii_lowercase()))?;
            ensure!(upper.is_none() || lower.is_none() || upper == lower,
                "Uppercase and lowercase proxy environment settings disagree");
            Ok(upper.or(lower))
        }
        let all = value(&get, "ALL_PROXY")?.map(|v| endpoint_url(&v)).transpose()?;
        let http = value(&get, "HTTP_PROXY")?.map(|v| endpoint_url(&v)).transpose()?.or_else(|| all.clone());
        let https = value(&get, "HTTPS_PROXY")?.map(|v| endpoint_url(&v)).transpose()?.or(all);
        ensure!(http.is_some() || https.is_some(),
            "System proxy is unavailable: no HTTP_PROXY, HTTPS_PROXY or ALL_PROXY setting; configure an explicit endpoint (desktop/PAC autodiscovery is not supported)");
        let raw = value(&get, "NO_PROXY")?.unwrap_or_default();
        ensure!(raw.len() <= 16 * 1024, "Proxy exclusions are too large");
        let entries = raw.split(',').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        let bypass = normalize_bypass(&entries)?.iter().map(|v| Bypass::parse(v)).collect::<Result<_>>()?;
        Ok(Self { mode: "system environment", http, https, bypass })
    }

    /// Safe review text. Endpoints and exclusions shown are already validated.
    /// Child processes can ignore environment routing; successful configuration
    /// does not certify that an arbitrary program actually honored it.
    pub fn summary(&self) -> String {
        let http = self.http.as_ref().map(Url::as_str).unwrap_or("direct");
        let https = self.https.as_ref().map(Url::as_str).unwrap_or("direct");
        let mut bypass = vec!["localhost".to_owned(), "127.0.0.0/8".into(), "::1".into()];
        bypass.extend(self.bypass.iter().map(Bypass::canonical));
        format!("{}; HTTP: {}; HTTPS: {}; bypass: {}; ACP child routing is advisory (environment, not sandbox)",
            self.mode, http, https, bypass.join(", "))
    }

    fn endpoint_for(&self, target: &Url) -> Option<Url> {
        if literal_loopback(target) || self.bypass.iter().any(|r| r.matches(target)) {
            return None;
        }
        match target.scheme() {
            "http" => self.http.clone(),
            "https" => self.https.clone(),
            _ => None,
        }
    }

    /// All reqwest clients constructed here explicitly disable automatic
    /// ambient/system proxy detection; only the exact route is used. Requests
    /// to allowed loopback/exclusions are direct. Proxy failure is surfaced as
    /// an error by reqwest, not retried via direct connection. Redirects are
    /// disabled by default; the caller can install an operation-specific
    /// verified destination allowlist.
    pub fn blocking_client_builder(&self) -> Result<reqwest::blocking::ClientBuilder> {
        let mut builder = reqwest::blocking::Client::builder()
            .no_proxy()
            .use_rustls_tls()
            .tls_built_in_native_certs(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none());
        if self.http.is_some() || self.https.is_some() {
            let snapshot = self.clone();
            builder = builder.proxy(reqwest::Proxy::custom(move |target| snapshot.endpoint_for(target)));
        }
        Ok(builder)
    }

    /// Apply only to this child process. Includes conventional npm variables,
    /// because some installed agent programs launch npm-based tools. We do not
    /// claim that every third-party client obeys these settings; NO_PROXY
    /// matching may vary between implementations.
    pub fn apply_to_command(&self, cmd: &mut Command) -> Result<()> {
        // On Linux env names are case-sensitive, so clear mixed-case aliases
        // as well. On Windows Command normalizes environment keys.
        for (key, _) in env::vars_os() {
            if key.to_str().is_some_and(is_proxy_env_name) {
                cmd.env_remove(key);
            }
        }
        let configured_proxy_keys: Vec<_> = cmd.get_envs()
            .filter(|(key, _)| key.to_str().is_some_and(is_proxy_env_name))
            .map(|(key, _)| key.to_os_string()).collect();
        for key in configured_proxy_keys { cmd.env_remove(key); }
        for key in PROXY_NAMES {
            cmd.env_remove(key);
            cmd.env_remove(key.to_ascii_lowercase());
        }
        // Empty/no-proxy config cannot override a user's agent's own
        // independently configured proxy or credentials. Never claim it can.
        let mut exclusions = vec!["localhost".to_owned(), "127.0.0.1".to_owned(), "127.0.0.0/8".to_owned(), "::1".into()];
        exclusions.extend(self.bypass.iter().map(Bypass::canonical));
        let exclusions = exclusions.join(",");
        for key in ["NO_PROXY", "no_proxy", "npm_config_noproxy", "NPM_CONFIG_NOPROXY"] {
            cmd.env(key, &exclusions);
        }
        if let Some(http) = self.http.as_ref() {
            for key in ["HTTP_PROXY", "http_proxy", "npm_config_proxy", "NPM_CONFIG_PROXY"] {
                cmd.env(key, http.as_str());
            }
        }
        if let Some(https) = self.https.as_ref() {
            for key in ["HTTPS_PROXY", "https_proxy", "npm_config_https_proxy", "NPM_CONFIG_HTTPS_PROXY"] {
                cmd.env(key, https.as_str());
            }
        }
        if self.http.is_some() && self.http == self.https {
            let all = self.http.as_ref().unwrap();
            for key in ["ALL_PROXY", "all_proxy"] { cmd.env(key, all.as_str()); }
        }
        Ok(())
    }
}

const PROXY_NAMES: &[&str] = &[
    "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "FTP_PROXY",
    "NPM_CONFIG_PROXY", "NPM_CONFIG_HTTPS_PROXY", "NPM_CONFIG_NOPROXY",
];

/// ACP environment references cannot inject a competing proxy route.
pub fn is_proxy_env_name(name: &str) -> bool {
    PROXY_NAMES.iter().any(|n| name.eq_ignore_ascii_case(n))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    target: ProxyTarget,
    route: ProxyRoute,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    format_version: u32,
    routes: Vec<Binding>,
}

/// Non-secret device configuration with optimistic concurrency control plus
/// an OS advisory write lock. Multiple UI windows cannot silently overwrite
/// each other's route edits.
#[derive(Debug, Clone, Default)]
pub struct ProxyManager {
    routes: BTreeMap<ProxyTarget, ProxyRoute>,
    loaded_digest: Option<[u8; 32]>,
}

pub fn default_settings_path() -> Result<PathBuf> {
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()).map(PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()).map(PathBuf::from)
        .or_else(|| env::var_os("HOME").filter(|s| !s.is_empty()).map(|v| PathBuf::from(v).join(".config")));
    let base = base.context("Device proxy configuration directory is unavailable")?;
    ensure!(base.is_absolute(), "Device proxy configuration directory must use an absolute path");
    Ok(base.join("litshop").join("network-routes.json"))
}

fn is_reparse(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    { use std::os::windows::fs::MetadataExt; m.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))]
    { m.file_type().is_symlink() }
}

fn read_settings(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(meta.is_file() && !is_reparse(&meta) && meta.len() <= MAX_SETTINGS_BYTES,
        "Invalid or oversized network route settings");
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW); }
    #[cfg(windows)]
    { use std::os::windows::fs::OpenOptionsExt; options.custom_flags(0x0020_0000); }
    let file = options.open(path)?;
    let actual = file.metadata()?;
    ensure!(actual.is_file() && !is_reparse(&actual), "Invalid network route settings file");
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_SETTINGS_BYTES, "Network route settings exceed size limit");
    Ok(Some(bytes))
}

fn digest(bytes: &[u8]) -> [u8;32] { Sha256::digest(bytes).into() }

impl ProxyManager {
    pub fn load_device() -> Result<Self> { Self::load(&default_settings_path()?) }

    pub fn load(path: &Path) -> Result<Self> {
        let Some(bytes) = read_settings(path)? else { return Ok(Self::default()); };
        // serde can include offending input in an error; never format it
        // because a malformed settings file might contain credentials.
        let stored: Stored = serde_json::from_slice(&bytes).map_err(|_| anyhow!("Invalid network route settings JSON"))?;
        ensure!(stored.format_version == SETTINGS_VERSION && stored.routes.len() <= MAX_ROUTES,
            "Unsupported or oversized network route settings");
        let mut routes = BTreeMap::new();
        for b in stored.routes {
            b.target.validate()?;
            ensure!(routes.insert(b.target, b.route.normalized()?).is_none(), "Duplicate network route assignment");
        }
        Ok(Self { routes, loaded_digest: Some(digest(&bytes)) })
    }

    pub fn routes(&self) -> &BTreeMap<ProxyTarget, ProxyRoute> { &self.routes }

    /// Exact module/agent override, then its module default, then application
    /// default. Fresh installations default to Direct (no ambient proxy).
    pub fn route(&self, target: &ProxyTarget) -> ProxyRoute {
        self.routes.get(target)
            .or_else(|| if matches!(target, ProxyTarget::Agent(_)) { self.routes.get(&ProxyTarget::AgentDefault) } else { None })
            .or_else(|| self.routes.get(&ProxyTarget::Default))
            .cloned().unwrap_or_default()
    }

    pub fn set_route(&mut self, target: ProxyTarget, route: ProxyRoute) -> Result<()> {
        target.validate()?;
        let normalized = route.normalized()?;
        ensure!(self.routes.len() < MAX_ROUTES || self.routes.contains_key(&target), "Too many network assignments");
        self.routes.insert(target, normalized);
        Ok(())
    }

    pub fn clear_route(&mut self, target: &ProxyTarget) { self.routes.remove(target); }

    pub fn resolve(&self, target: &ProxyTarget) -> Result<ResolvedRoute> {
        target.validate()?;
        ResolvedRoute::from_route(&self.route(target))
    }

    pub fn save_device(&mut self) -> Result<()> { self.save(&default_settings_path()?) }

    pub fn save(&mut self, path: &Path) -> Result<()> {
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).context("Missing network settings parent directory")?;
        fs::create_dir_all(parent)?;
        let parent_meta = fs::symlink_metadata(parent)?;
        ensure!(parent_meta.is_dir() && !is_reparse(&parent_meta), "Invalid network settings directory");
        ensure!(self.routes.len() <= MAX_ROUTES, "Too many network assignments");
        let routes = self.routes.iter().map(|(target, route)| {
            target.validate()?;
            Ok(Binding { target: target.clone(), route: route.normalized()? })
        }).collect::<Result<Vec<_>>>()?;
        let bytes = serde_json::to_vec_pretty(&Stored { format_version: SETTINGS_VERSION, routes })?;
        ensure!(bytes.len() as u64 <= MAX_SETTINGS_BYTES, "Network settings too large");
        let mut lock_name = path.file_name().context("Missing network settings filename")?.to_os_string();
        lock_name.push(".lock");
        let lock_path = parent.join(lock_name);
        if let Ok(m) = fs::symlink_metadata(&lock_path) {
            ensure!(m.is_file() && !is_reparse(&m), "Invalid network lock file");
        }
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600).custom_flags(libc::O_NOFOLLOW); }
        #[cfg(windows)]
        { use std::os::windows::fs::OpenOptionsExt; options.custom_flags(0x0020_0000); }
        let lock = options.open(lock_path)?;
        let lock_meta = lock.metadata()?;
        ensure!(lock_meta.is_file() && !is_reparse(&lock_meta), "Invalid network lock file");
        lock.try_lock_exclusive().context("Network settings busy; reload and retry")?;
        let current = read_settings(path)?;
        ensure!(current.as_deref().map(digest) == self.loaded_digest,
            "Network settings changed; reload before saving");
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|e| e.error).context("Could not atomically save network settings")?;
        #[cfg(unix)]
        { File::open(parent)?.sync_all()?; }
        self.loaded_digest = Some(digest(&bytes));
        drop(lock);
        Ok(())
    }
}

pub fn resolve_device_route(target: &ProxyTarget) -> Result<ResolvedRoute> {
    ProxyManager::load_device()?.resolve(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread, sync::mpsc, io::Read};

    fn route(endpoint: &str, bypass: Vec<String>) -> ProxyRoute {
        ProxyRoute::Explicit { endpoint: endpoint.into(), bypass }
    }

    #[test]
    fn device_routes_scope_fallback_and_stale_edit() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("network.json");
        let mut manager = ProxyManager::load(&path)?;
        assert_eq!(manager.route(&ProxyTarget::Download), ProxyRoute::Direct);
        manager.set_route(ProxyTarget::Default, route("http://127.0.0.1:9001", vec![]))?;
        manager.set_route(ProxyTarget::AgentDefault, ProxyRoute::Direct)?;
        manager.set_route(ProxyTarget::Agent("a".into()), route("https://127.0.0.1:9002", vec![]))?;
        manager.set_route(ProxyTarget::Download, route("socks5h://127.0.0.1:9003", vec![]))?;
        manager.save(&path)?;
        let mut current = ProxyManager::load(&path)?;
        let mut stale = current.clone();
        assert_eq!(current.route(&ProxyTarget::Agent("b".into())), ProxyRoute::Direct);
        assert!(current.resolve(&ProxyTarget::Agent("a".into()))?.summary().contains("9002"));
        assert!(current.resolve(&ProxyTarget::Download)?.summary().contains("9003"));
        assert!(current.resolve(&ProxyTarget::Registry)?.summary().contains("9001"));
        current.clear_route(&ProxyTarget::Download);
        current.save(&path)?;
        stale.set_route(ProxyTarget::Registry, ProxyRoute::Direct)?;
        assert!(stale.save(&path).is_err());
        assert!(ProxyManager::load(&path)?.resolve(&ProxyTarget::Download)?.summary().contains("9001"));
        Ok(())
    }

    #[test]
    fn rejects_credentials_unsupported_endpoints_and_invalid_exclusions_without_echo() {
        for s in ["http://secret:another-secret@proxy:80", "http://@proxy:80",
            "file:///tmp/socket", "http://proxy:99?token=secret", "http://proxy:99/path",
            "socks5://proxy", "http://", "http://proxy:99/#secret"] {
            let r = route(s, vec![]);
            let err = r.validate().unwrap_err().to_string();
            assert!(!err.contains("secret"), "{err}");
            assert!(!format!("{r:?}").contains("secret"));
        }
        for exclusion in ["*", "https://secret", "*.example.org", "foo:123", "<local>"] {
            assert!(route("http://proxy:80", vec![exclusion.into()]).validate().is_err());
        }
        let mut manager = ProxyManager::default();
        assert!(manager.set_route(ProxyTarget::Agent("https://secret".into()), ProxyRoute::Direct).is_err());
    }

    #[test]
    fn system_env_is_pinned_and_fails_for_credentials_or_conflict() -> Result<()> {
        let mut envs = BTreeMap::from([
            ("ALL_PROXY", OsString::from("http://proxy:8000")),
            ("HTTPS_PROXY", OsString::from("https://secure-proxy:8001")),
            ("no_proxy", OsString::from(".example.test,10.0.0.0/8")),
        ]);
        let resolved = ResolvedRoute::from_environment(|key| envs.get(key).cloned())?;
        envs.insert("ALL_PROXY", OsString::from("http://changed:9000"));
        assert_eq!(resolved.endpoint_for(&Url::parse("http://foo.invalid")?).unwrap().port(), Some(8000));
        assert_eq!(resolved.endpoint_for(&Url::parse("https://foo.invalid")?).unwrap().port(), Some(8001));
        assert!(resolved.endpoint_for(&Url::parse("https://a.example.test")?).is_none());
        assert!(resolved.endpoint_for(&Url::parse("http://10.1.2.3")?).is_none());
        envs.insert("all_proxy", OsString::from("http://conflict:8080"));
        assert!(ResolvedRoute::from_environment(|key| envs.get(key).cloned()).is_err());
        assert!(ResolvedRoute::from_environment(|_| None).is_err());
        let secret = ResolvedRoute::from_environment(|k| (k == "HTTP_PROXY").then(|| OsString::from("http://user:secret@proxy:80"))).unwrap_err();
        assert!(!secret.to_string().contains("secret"));
        Ok(())
    }

    #[test]
    fn loopback_and_exclusions_are_precise() -> Result<()> {
        let r = ResolvedRoute::from_route(&route("http://proxy:9000", vec![".example.test".into(), "exact.test".into(), "10.0.0.0/8".into()]))?;
        for target in ["http://127.88.2.1", "http://[::1]", "http://localhost.", "http://[::ffff:127.0.0.1]",
            "https://foo.example.test", "https://example.test", "http://exact.test", "http://10.0.0.2"] {
            assert!(r.endpoint_for(&Url::parse(target)?).is_none(), "{target}");
        }
        for target in ["http://localhost.evil.test", "http://notexample.test", "http://sub.exact.test",
            "http://10.0.0.2.test", "http://192.168.0.4"] {
            assert!(r.endpoint_for(&Url::parse(target)?).is_some(), "{target}");
        }
        Ok(())
    }

    fn spawn_http(listener: TcpListener, response: &'static str) -> (mpsc::Receiver<String>, thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel();
        listener.set_nonblocking(true).unwrap();
        let worker = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            while std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let mut all = Vec::new();
                        let mut buf = [0u8;512];
                        while all.len() < 8192 && !all.ends_with(b"\r\n\r\n") {
                            match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => all.extend_from_slice(&buf[..n]),
                            }
                        }
                        let _ = tx.send(String::from_utf8_lossy(&all).into_owned());
                        let _ = stream.write_all(response.as_bytes());
                        return;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(10)),
                    Err(_) => return,
                }
            }
        });
        (rx, worker)
    }

    #[test]
    fn actual_http_proxy_and_direct_loopback_use_different_connections() -> Result<()> {
        let proxy = TcpListener::bind("127.0.0.1:0")?;
        let proxy_addr = proxy.local_addr()?;
        let (proxy_rx, proxy_worker) = spawn_http(proxy, "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nproxy");
        let server = TcpListener::bind("127.0.0.1:0")?;
        let server_addr = server.local_addr()?;
        let (server_rx, server_worker) = spawn_http(server, "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\ndirect");
        let r = ResolvedRoute::from_route(&route(&format!("http://{proxy_addr}"), vec![]))?;
        let client = r.blocking_client_builder()?.build()?;
        assert_eq!(client.get("http://unresolvable.invalid/paper").send()?.text()?, "proxy");
        assert!(proxy_rx.recv_timeout(Duration::from_secs(1))?.starts_with("GET http://unresolvable.invalid/paper "));
        assert_eq!(client.get(format!("http://{server_addr}/local")).send()?.text()?, "direct");
        assert!(server_rx.recv_timeout(Duration::from_secs(1))?.starts_with("GET /local "));
        proxy_worker.join().unwrap();
        server_worker.join().unwrap();
        Ok(())
    }

    #[test]
    fn unavailable_explicit_proxy_does_not_fall_back_to_direct() -> Result<()> {
        // The fake target is pinned via reqwest's resolver to a listening
        // local HTTP server. A direct fallback would succeed and receive the
        // request. A proxy connection refusal must instead be returned.
        let dead = TcpListener::bind("127.0.0.1:0")?;
        let dead_addr = dead.local_addr()?;
        drop(dead);
        let server = TcpListener::bind("127.0.0.1:0")?;
        let addr = server.local_addr()?;
        server.set_nonblocking(true)?;
        let client = ResolvedRoute::from_route(&route(&format!("http://{dead_addr}"), vec![]))?
            .blocking_client_builder()?.resolve("fallback.invalid", addr).timeout(Duration::from_secs(2)).build()?;
        assert!(client.get(format!("http://fallback.invalid:{}/cannot-direct", addr.port())).send().is_err());
        assert_eq!(server.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        Ok(())
    }

    #[test]
    fn overlay_is_local_to_command_and_clears_competing_proxy_keys() -> Result<()> {
        let parent_http = env::var_os("HTTP_PROXY");
        let r = ResolvedRoute::from_route(&route("socks5h://127.0.0.1:9000", vec!["example.test".into()]))?;
        let mut cmd = Command::new("unused");
        cmd.env("HTTP_PROXY", "conflicting").env("NPM_CONFIG_PROXY", "conflicting");
        r.apply_to_command(&mut cmd)?;
        let overlay: BTreeMap<_, _> = cmd.get_envs().map(|(k, v)| (k.to_string_lossy().to_ascii_uppercase(), v.map(|v| v.to_string_lossy().into_owned()))).collect();
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NPM_CONFIG_PROXY", "NPM_CONFIG_HTTPS_PROXY"] {
            assert_eq!(overlay.get(name).and_then(Option::as_deref), Some("socks5h://127.0.0.1:9000"));
        }
        assert!(overlay.get("NO_PROXY").and_then(Option::as_deref).is_some_and(|v| v.contains("localhost") && v.contains("example.test")));
        assert_eq!(env::var_os("HTTP_PROXY"), parent_http);
        ResolvedRoute::direct().apply_to_command(&mut cmd)?;
        let direct: BTreeMap<_, _> = cmd.get_envs().map(|(k,v)|(k.to_string_lossy().to_ascii_uppercase(),v.map(|v|v.to_string_lossy().into_owned()))).collect();
        for name in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NPM_CONFIG_PROXY"] {
            assert_eq!(direct.get(name), Some(&None));
        }
        Ok(())
    }
}
