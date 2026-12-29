//! Device-local *non-secret* outbound MCP presets. Persistence is distinct from
//! connection/session authorization. Loading, editing, saving and recovery do
//! not resolve DNS, contact a server, launch a process or mint a grant.
use crate::{
    mcp_client::{parse_endpoint_locator, public_ip, McpAuthentication, McpProtocol},
    mcp_runtime::{ConnectionId, ConnectionReview, McpConnectionManager},
};
use anyhow::{anyhow, ensure, Context, Result};
use fs2::FileExt;
use litshop_network::ProxyTarget;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FORMAT: u32 = 1;
const MAX_PRESETS: usize = 64;
const MAX_FILE: u64 = 256 * 1024;
const FILENAME: &str = "outbound-mcp-presets.json";

/// All fields private so only validated construction/mutation can persist.
#[derive(Clone, PartialEq, Eq)]
pub struct McpPreset {
    id: String,
    name: String,
    endpoint: String,
    protocol: McpProtocol,
    route_target: ProxyTarget,
    revision: u64,
}
impl McpPreset {
    pub fn new(id: &str, name: &str, endpoint: &str, protocol: McpProtocol) -> Result<Self> {
        let value = Self {
            id: id.into(),
            name: name.into(),
            endpoint: endpoint.into(),
            protocol,
            route_target: ProxyTarget::Mcp(id.into()),
            revision: 1,
        };
        value.validate()?;
        Ok(value)
    }
    pub fn server_id(&self) -> &str {
        &self.id
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn protocol(&self) -> McpProtocol {
        self.protocol
    }
    pub fn route_target(&self) -> &ProxyTarget {
        &self.route_target
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty()
                && self.id.len() <= 128
                && self
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                && !looks_credential(&self.id),
            "Invalid or credential-like preset ID"
        );
        ensure!(
            !self.name.is_empty()
                && self.name == self.name.trim()
                && self.name.len() <= 128
                && !self.name.chars().any(|c| c.is_control() || invisible(c))
                && !self.name.contains("://")
                && !looks_credential(&self.name),
            "Invalid or credential-like preset name"
        );
        ensure!(
            self.route_target == ProxyTarget::Mcp(self.id.clone()),
            "MCP preset route must match its server ID"
        );
        ensure!(self.revision > 0, "Invalid preset revision");
        validate_persisted_endpoint(&self.endpoint)
    }
}
fn invisible(c: char) -> bool {
    matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
}
// Deliberately conservative. No generic text classifier can prove arbitrary
// owner data contains no secrets. The UI must explicitly explain plaintext
// device storage and never pass credential fields to this module.
fn looks_credential(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    [
        "bearer ",
        "authorization:",
        "-----begin",
        "password=",
        "password:",
        "secret=",
        "secret:",
        "api_key=",
        "apikey=",
        "api key:",
        "access_token=",
        "refresh_token=",
        "token=",
        "token:",
        "sk-",
        "ghp_",
        "github_pat_",
        "eyj",
        "x-amz-signature",
    ]
    .iter()
    .any(|p| lower.contains(p))
}
fn validate_persisted_endpoint(raw: &str) -> Result<()> {
    let url = parse_endpoint_locator(raw)?;
    // No silent rewrite: review/save exactly the canonical transport locator.
    ensure!(
        url.as_str() == raw,
        "Preset endpoint must use its canonical exact HTTPS/loopback URL"
    );
    let host = url.host_str().context("Preset endpoint host missing")?;
    let unbracket = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = unbracket.parse::<IpAddr>() {
        ensure!(
            ip.is_loopback() || (url.scheme() == "https" && public_ip(ip)),
            "Preset endpoint address denied"
        );
        ensure!(
            !matches!(ip,IpAddr::V6(v) if v.to_ipv4_mapped().is_some()),
            "Mapped MCP address refused"
        );
    } else if !host.eq_ignore_ascii_case("localhost") {
        ensure!(
            url.scheme() == "https"
                && host.contains('.')
                && !host.ends_with('.')
                && ![
                    "local",
                    "localhost",
                    "internal",
                    "intranet",
                    "lan",
                    "home",
                    "corp",
                    "onion",
                    "arpa"
                ]
                .contains(&host.rsplit('.').next().unwrap_or("")),
            "Remote preset requires public HTTPS syntax"
        );
    }
    // A transport URL may itself contain a bearer-like opaque path. Saved
    // presets are intentionally narrower than manual unsaved connections:
    // no URL-encoded, query, fragment, userinfo, opaque tokens or long path
    // segments. Conventional service paths remain supported.
    let path = url.path();
    ensure!(
        path.len() <= 256
            && !path.contains('%')
            && !looks_credential(host)
            && !host.split('.').any(|s| s.len() >= 40
                && s.bytes().any(|b| b.is_ascii_digit())
                && s.bytes().any(|b| b.is_ascii_alphabetic())),
        "Invalid or credential-like persisted MCP locator"
    );
    let segments = path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    ensure!(segments.len() <= 8, "Preset endpoint path exceeds bounds");
    for segment in segments {
        let lower = segment.to_ascii_lowercase();
        let opaque = segment.len() >= 24
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        let marker = [
            "token",
            "secret",
            "credential",
            "password",
            "bearer",
            "apikey",
            "api-key",
            "api_key",
            "signature",
            "session",
            "auth",
            "authorization",
        ]
        .iter()
        .any(|s| lower.contains(s));
        ensure!(
            !segment.is_empty()
                && segment.len() <= 48
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~'))
                && !opaque
                && !marker
                && !looks_credential(segment),
            "Credential-like or unsupported persisted MCP path"
        );
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredPreset {
    server_id: String,
    name: String,
    endpoint: String,
    protocol: String,
    route_target: ProxyTarget,
    revision: u64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRegistry {
    format_version: u32,
    presets: Vec<StoredPreset>,
}
fn stored(p: &McpPreset) -> StoredPreset {
    StoredPreset {
        server_id: p.id.clone(),
        name: p.name.clone(),
        endpoint: p.endpoint.clone(),
        protocol: p.protocol.version().into(),
        route_target: p.route_target.clone(),
        revision: p.revision,
    }
}
fn validate_all(presets: &[McpPreset]) -> Result<()> {
    ensure!(
        presets.len() <= MAX_PRESETS,
        "MCP preset count exceeds limit"
    );
    let mut ids = BTreeSet::new();
    for preset in presets {
        preset.validate()?;
        ensure!(ids.insert(preset.id.as_str()), "Duplicate MCP preset ID");
    }
    Ok(())
}
fn decode(bytes: &[u8]) -> Result<Vec<McpPreset>> {
    let data: StoredRegistry =
        serde_json::from_slice(bytes).map_err(|_| anyhow!("Invalid MCP preset configuration"))?;
    ensure!(
        data.format_version == FORMAT && data.presets.len() <= MAX_PRESETS,
        "Unsupported MCP preset configuration"
    );
    let presets = data
        .presets
        .into_iter()
        .map(|row| {
            let protocol = match row.protocol.as_str() {
                "2026-07-28" => McpProtocol::V2026_07_28,
                "2025-11-25" => McpProtocol::V2025_11_25,
                _ => return Err(anyhow!("Unsupported MCP preset protocol")),
            };
            Ok(McpPreset {
                id: row.server_id,
                name: row.name,
                endpoint: row.endpoint,
                protocol,
                route_target: row.route_target,
                revision: row.revision,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    validate_all(&presets)?;
    Ok(presets)
}
fn encode(presets: &[McpPreset]) -> Result<Vec<u8>> {
    validate_all(presets)?;
    let bytes = serde_json::to_vec_pretty(&StoredRegistry {
        format_version: FORMAT,
        presets: presets.iter().map(stored).collect(),
    })?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "MCP preset configuration too large"
    );
    Ok(bytes)
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn digest_string(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn default_presets_path() -> Result<PathBuf> {
    Ok(litshop_network::default_settings_path()?.with_file_name(FILENAME))
}
fn parent(path: &Path) -> Result<&Path> {
    ensure!(
        path.is_absolute() && path.file_name().is_some(),
        "MCP preset path must be absolute"
    );
    path.parent().context("MCP preset directory unavailable")
}
fn is_reparse(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct DirectoryIdentity(u64, u64);
// The inbound authorization DB has a separate private store. These
// non-secret presets still need local single-host atomic file/lock behavior;
// decline known remote/FUSE mounts rather than misrepresenting durability.
fn validate_local_directory(path: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let name = CString::new(path.as_os_str().as_bytes())?;
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        ensure!(
            unsafe { libc::statfs(name.as_ptr(), info.as_mut_ptr()) } == 0,
            "MCP preset volume unavailable"
        );
        let magic = unsafe { info.assume_init().f_type } as u64 & 0xffff_ffff;
        ensure!(
            !matches!(
                magic,
                0x00006969
                    | 0xff534d42
                    | 0xfe534d42
                    | 0x65735546
                    | 0x01021997
                    | 0x5346414f
                    | 0x00c36400
                    | 0x564c
            ),
            "MCP presets require a device-local filesystem"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
        let wide = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let mut volume = vec![0u16; 32768];
        ensure!(
            unsafe { GetVolumePathNameW(wide.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) }
                != 0,
            "MCP preset volume unavailable"
        );
        ensure!(
            matches!(unsafe { GetDriveTypeW(volume.as_ptr()) }, 2 | 3 | 6),
            "MCP presets require a device-local volume"
        );
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = path;
    Ok(())
}
fn directory_identity(path: &Path) -> Result<Option<DirectoryIdentity>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        m.is_dir() && !is_reparse(&m),
        "MCP preset directory is not ordinary"
    );
    validate_local_directory(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            m.uid() == unsafe { libc::geteuid() },
            "MCP preset directory is not user-owned"
        );
        Ok(Some(DirectoryIdentity(m.dev(), m.ino())))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let info = win_info(&f)?;
        ensure!(
            info.dwFileAttributes & 0x400 == 0 && info.dwFileAttributes & 0x10 != 0,
            "MCP preset directory changed"
        );
        Ok(Some(DirectoryIdentity(
            info.dwVolumeSerialNumber as u64,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        )))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(anyhow!("MCP preset directory identity unavailable"))
    }
}
#[cfg(windows)]
fn win_info(
    f: &File,
) -> Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    ensure!(
        unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) } != 0,
        "MCP preset file identity unavailable"
    );
    Ok(info)
}
fn checked_file(f: &File) -> Result<()> {
    let m = f.metadata()?;
    ensure!(
        m.is_file() && !is_reparse(&m),
        "MCP preset file is not ordinary"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() },
            "Linked or non-user-owned MCP preset file denied"
        );
    }
    #[cfg(windows)]
    {
        let info = win_info(f)?;
        ensure!(
            info.nNumberOfLinks == 1 && info.dwFileAttributes & 0x400 == 0,
            "Linked MCP preset file denied"
        );
    }
    Ok(())
}
fn nofollow(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
}
fn read_raw(path: &Path) -> Result<Option<Vec<u8>>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        m.is_file() && !is_reparse(&m) && m.len() <= MAX_FILE,
        "Invalid or oversized MCP preset file"
    );
    let mut opts = OpenOptions::new();
    opts.read(true);
    nofollow(&mut opts);
    let f = opts.open(path)?;
    checked_file(&f)?;
    ensure!(f.metadata()?.len() <= MAX_FILE, "MCP preset file too large");
    let mut bytes = Vec::new();
    f.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_FILE, "MCP preset file too large");
    Ok(Some(bytes))
}
fn lock_path(path: &Path) -> Result<PathBuf> {
    let mut name = path
        .file_name()
        .context("MCP preset name unavailable")?
        .to_os_string();
    name.push(".lock");
    Ok(parent(path)?.join(name))
}
fn lock(path: &Path) -> Result<File> {
    let path = lock_path(path)?;
    match fs::symlink_metadata(&path) {
        Ok(m) => ensure!(m.is_file() && !is_reparse(&m), "Invalid MCP preset lock"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    nofollow(&mut opts);
    let file = opts.open(path)?;
    checked_file(&file)?;
    FileExt::try_lock_exclusive(&file)
        .context("MCP preset configuration busy; reload and retry")?;
    Ok(file)
}
fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(parent(path)?)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = parent(path)?;
    }
    Ok(())
}
fn atomic_write(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(parent(path)?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let source = temp.into_temp_path();
        let from = source
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        let to = path
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>();
        ensure!(
            unsafe {
                MoveFileExW(
                    from.as_ptr(),
                    to.as_ptr(),
                    MOVEFILE_WRITE_THROUGH
                        | if replace {
                            MOVEFILE_REPLACE_EXISTING
                        } else {
                            0
                        },
                )
            } != 0,
            "Could not durably replace MCP preset file"
        );
    }
    #[cfg(not(windows))]
    {
        let result = if replace {
            temp.persist(path)
        } else {
            temp.persist_noclobber(path)
        };
        result
            .map_err(|e| e.error)
            .context("Could not atomically publish MCP preset file")?;
    }
    sync_parent(path)
}
fn verify_parent(path: &Path, expected: Option<DirectoryIdentity>) -> Result<()> {
    ensure!(
        directory_identity(parent(path)?)? == expected,
        "MCP preset configuration directory changed; reload"
    );
    Ok(())
}

/// Bound to one local device path and one loaded digest. Never serialize this
/// store to a literature package, sync remote, or connection-manager state.
#[derive(Clone)]
pub struct McpPresetStore {
    path: PathBuf,
    parent_id: Option<DirectoryIdentity>,
    loaded_digest: Option<[u8; 32]>,
    presets: Vec<McpPreset>,
}
impl McpPresetStore {
    pub fn load_device() -> Result<Self> {
        Self::load(&default_presets_path()?)
    }
    pub fn load(path: &Path) -> Result<Self> {
        let parent_id = directory_identity(parent(path)?)?;
        let raw = read_raw(path)?;
        verify_parent(path, parent_id)?;
        let presets = match raw.as_deref() {
            Some(bytes) => decode(bytes)?,
            None => Vec::new(),
        };
        Ok(Self {
            path: path.to_owned(),
            parent_id,
            loaded_digest: raw.as_deref().map(digest),
            presets,
        })
    }
    pub fn presets(&self) -> &[McpPreset] {
        &self.presets
    }
    pub fn insert(&mut self, preset: McpPreset) -> Result<()> {
        preset.validate()?;
        ensure!(
            preset.revision == 1
                && self.presets.len() < MAX_PRESETS
                && !self.presets.iter().any(|p| p.id == preset.id),
            "Duplicate or invalid new MCP preset"
        );
        self.presets.push(preset);
        Ok(())
    }
    pub fn update(
        &mut self,
        id: &str,
        expected_revision: u64,
        name: &str,
        endpoint: &str,
        protocol: McpProtocol,
    ) -> Result<()> {
        let p = self
            .presets
            .iter_mut()
            .find(|p| p.id == id)
            .context("MCP preset missing")?;
        ensure!(
            p.revision == expected_revision,
            "MCP preset revision changed; reload"
        );
        let mut next = McpPreset::new(id, name, endpoint, protocol)?;
        next.revision = expected_revision
            .checked_add(1)
            .context("MCP preset revision exhausted")?;
        *p = next;
        Ok(())
    }
    pub fn remove(&mut self, id: &str, expected_revision: u64) -> Result<()> {
        let idx = self
            .presets
            .iter()
            .position(|p| p.id == id)
            .context("MCP preset missing")?;
        ensure!(
            self.presets[idx].revision == expected_revision,
            "MCP preset revision changed; reload"
        );
        self.presets.remove(idx);
        Ok(())
    }
    pub fn save(&mut self) -> Result<()> {
        let bytes = encode(&self.presets)?;
        let dir = parent(&self.path)?;
        if self.parent_id.is_some() {
            verify_parent(&self.path, self.parent_id)?;
        }
        fs::create_dir_all(dir)?;
        let parent_id = directory_identity(dir)?.context("MCP preset directory unavailable")?;
        ensure!(
            self.parent_id.is_none_or(|id| id == parent_id),
            "MCP preset directory changed; reload"
        );
        let _lock = lock(&self.path)?;
        verify_parent(&self.path, Some(parent_id))?;
        let raw = read_raw(&self.path)?;
        ensure!(
            raw.as_deref().map(digest) == self.loaded_digest,
            "MCP preset configuration changed; reload"
        );
        // Corruption can never become an empty/default store.
        if let Some(raw) = raw.as_deref() {
            decode(raw)?;
        }
        verify_parent(&self.path, Some(parent_id))?;
        atomic_write(&self.path, &bytes, self.loaded_digest.is_some())?;
        verify_parent(&self.path, Some(parent_id))?;
        self.parent_id = Some(parent_id);
        self.loaded_digest = Some(digest(&bytes));
        Ok(())
    }
    /// Explicit local owner click only; existing connection review may
    /// resolve public DNS for exact pinning, but no HTTP until approval.
    pub fn prepare_reconnect(
        &self,
        id: &str,
        revision: u64,
        manager: &McpConnectionManager,
        auth: McpAuthentication,
        timeout: Duration,
    ) -> Result<PresetConnectReview> {
        let preset = self
            .presets
            .iter()
            .find(|p| p.id == id && p.revision == revision)
            .context("MCP preset changed; reload")?
            .clone();
        let persisted = self
            .loaded_digest
            .context("Save the MCP preset before reconnecting")?;
        let parent_id = self.parent_id.context("MCP preset directory unavailable")?;
        let fence = PresetFence {
            path: self.path.clone(),
            parent_id,
            digest: persisted,
            preset,
        };
        fence.check()?;
        let review = manager.prepare_connect(
            fence.preset.id.clone(),
            &fence.preset.endpoint,
            fence.preset.protocol,
            auth,
            timeout,
        )?;
        fence.check()?;
        ensure!(
            review.review().endpoint().as_str() == fence.preset.endpoint,
            "MCP preset connection identity changed"
        );
        Ok(PresetConnectReview { fence, review })
    }
}
struct PresetFence {
    path: PathBuf,
    parent_id: DirectoryIdentity,
    digest: [u8; 32],
    preset: McpPreset,
}
impl PresetFence {
    fn check(&self) -> Result<()> {
        verify_parent(&self.path, Some(self.parent_id))?;
        let raw = read_raw(&self.path)?.context("MCP preset configuration missing")?;
        ensure!(
            digest(&raw) == self.digest,
            "MCP preset configuration changed; review again"
        );
        ensure!(
            decode(&raw)?.iter().any(|p| p == &self.preset),
            "MCP preset changed; review again"
        );
        verify_parent(&self.path, Some(self.parent_id))
    }
}
pub struct PresetConnectReview {
    fence: PresetFence,
    review: ConnectionReview,
}
impl PresetConnectReview {
    pub fn preset(&self) -> &McpPreset {
        &self.fence.preset
    }
    pub fn connection_review(&self) -> &ConnectionReview {
        &self.review
    }
    pub fn approve(
        self,
        manager: &McpConnectionManager,
        approved: bool,
        bearer: Option<String>,
        current: &dyn Fn() -> bool,
    ) -> Result<ConnectionId> {
        ensure!(
            approved && current(),
            "Explicit current preset reconnect approval required"
        );
        self.fence.check()?;
        let fence = &self.fence;
        manager.approve_connect_guarded(self.review, true, bearer, &|| {
            current() && fence.check().is_ok()
        })
    }
}

/// Explicit owner recovery for a malformed *bounded ordinary* configuration.
/// The exact raw corrupt bytes are retained in a unique device-local backup,
/// not shown in a review, sent to a server or silently discarded.
pub struct McpPresetRecoveryReview {
    path: PathBuf,
    parent_id: DirectoryIdentity,
    digest: [u8; 32],
    sha256: String,
    size: u64,
    deadline: Instant,
}
impl McpPresetRecoveryReview {
    pub fn prepare_device() -> Result<Self> {
        Self::prepare(&default_presets_path()?)
    }
    pub fn prepare(path: &Path) -> Result<Self> {
        let parent_id =
            directory_identity(parent(path)?)?.context("MCP preset directory unavailable")?;
        let raw = read_raw(path)?.context("MCP preset configuration missing")?;
        ensure!(
            decode(&raw).is_err(),
            "MCP preset configuration is valid; recovery denied"
        );
        verify_parent(path, Some(parent_id))?;
        Ok(Self {
            path: path.to_owned(),
            parent_id,
            digest: digest(&raw),
            sha256: digest_string(&raw),
            size: raw.len() as u64,
            deadline: Instant::now() + Duration::from_secs(180),
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn recover(self, approved: bool) -> Result<PathBuf> {
        ensure!(
            approved && Instant::now() < self.deadline,
            "Explicit current preset recovery approval required"
        );
        verify_parent(&self.path, Some(self.parent_id))?;
        let _lock = lock(&self.path)?;
        verify_parent(&self.path, Some(self.parent_id))?;
        let raw = read_raw(&self.path)?.context("MCP preset configuration missing")?;
        ensure!(
            digest(&raw) == self.digest && raw.len() as u64 == self.size && decode(&raw).is_err(),
            "MCP preset file changed; review again"
        );
        let backup = parent(&self.path)?.join(format!(
            "outbound-mcp-presets.corrupt-{}.json",
            uuid::Uuid::new_v4()
        ));
        // Never clobber an existing backup. The corrupt source remains
        // authoritative until exact backup bytes have been atomically and
        // durably published, including Windows WRITE_THROUGH.
        atomic_write(&backup, &raw, false)?;
        verify_parent(&self.path, Some(self.parent_id))?;
        ensure!(
            read_raw(&backup)?.as_deref() == Some(raw.as_slice()),
            "MCP preset recovery backup did not verify"
        );
        ensure!(
            read_raw(&self.path)?.as_deref() == Some(raw.as_slice()),
            "MCP preset configuration changed during recovery"
        );
        atomic_write(&self.path, &encode(&[])?, true)?;
        verify_parent(&self.path, Some(self.parent_id))?;
        Ok(backup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_client::tests::{fixture, modern_steps};
    use std::{io::ErrorKind, net::TcpListener};
    const PROTOCOL: McpProtocol = McpProtocol::V2026_07_28;
    fn preset(id: &str, endpoint: &str) -> Result<McpPreset> {
        McpPreset::new(id, "Reviewed provider", endpoint, PROTOCOL)
    }
    #[test]
    fn mcp_presets_roundtrip_no_automatic_network_and_strict_fields() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("device").join(FILENAME);
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let endpoint = format!("http://{}/mcp", listener.local_addr()?);
        let mut store = McpPresetStore::load(&path)?;
        assert!(!path.exists() && !path.parent().unwrap().exists());
        store.insert(preset("fixture", &endpoint)?)?;
        store.insert(preset("remote", "https://example.invalid/api/v1/mcp")?)?;
        assert!(store.insert(preset("fixture", &endpoint)?).is_err());
        store.save()?;
        let mut loaded = McpPresetStore::load(&path)?;
        assert!(loaded.presets() == store.presets());
        assert_eq!(
            loaded.presets()[0].route_target(),
            &ProxyTarget::Mcp("fixture".into())
        );
        let raw = fs::read(&path)?;
        let json: serde_json::Value = serde_json::from_slice(&raw)?;
        let row = json["presets"][0].as_object().unwrap();
        assert_eq!(
            row.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "server_id",
                "name",
                "endpoint",
                "protocol",
                "route_target",
                "revision"
            ])
        );
        assert!(!String::from_utf8(raw.clone())?.contains("authentication"));
        let manager = McpConnectionManager::default();
        assert!(manager.connections().is_empty());
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        let review = loaded.prepare_reconnect(
            "fixture",
            1,
            &manager,
            McpAuthentication::None,
            Duration::from_secs(2),
        )?;
        assert_eq!(
            review.connection_review().review().endpoint().as_str(),
            endpoint
        );
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert!(review.approve(&manager, false, None, &|| true).is_err());
        let stale = loaded.prepare_reconnect(
            "fixture",
            1,
            &manager,
            McpAuthentication::None,
            Duration::from_secs(2),
        )?;
        loaded.update("fixture", 1, "Renamed", &endpoint, PROTOCOL)?;
        loaded.save()?;
        assert!(stale.approve(&manager, true, None, &|| true).is_err());
        assert!(loaded.remove("fixture", 1).is_err());
        assert!(manager.connections().is_empty());
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert!(store.save().is_err());
        loaded.remove("fixture", 2)?;
        loaded.save()?;
        assert_eq!(McpPresetStore::load(&path)?.presets().len(), 1);
        Ok(())
    }
    #[test]
    fn mcp_presets_actual_manual_reconnect_fresh_manager() -> Result<()> {
        let (temp, path) = {
            let temp = tempfile::tempdir()?;
            let path = temp.path().join(FILENAME);
            (temp, path)
        };
        let (endpoint, join) = fixture(modern_steps());
        let mut saved = McpPresetStore::load(&path)?;
        saved.insert(preset("fixture", &endpoint)?)?;
        saved.save()?;
        let bytes = fs::read(&path)?;
        drop(saved);
        let reopened = McpPresetStore::load(&path)?;
        let manager = McpConnectionManager::default();
        let other = McpConnectionManager::default();
        assert!(manager.connections().is_empty() && other.connections().is_empty());
        let request = reopened.prepare_reconnect(
            "fixture",
            1,
            &manager,
            McpAuthentication::None,
            Duration::from_secs(2),
        )?;
        assert!(request.approve(&other, true, None, &|| true).is_err());
        let request = reopened.prepare_reconnect(
            "fixture",
            1,
            &manager,
            McpAuthentication::None,
            Duration::from_secs(2),
        )?;
        let id = request.connection_review().connection_id();
        assert_eq!(request.approve(&manager, true, None, &|| true)?, id);
        assert_eq!(manager.connections().len(), 1);
        assert_eq!(manager.connections()[0].endpoint.as_str(), endpoint);
        assert_eq!(fs::read(&path)?, bytes); // no live ID/session/catalog/grants persisted
        manager.disconnect(id, true)?;
        join.join().unwrap();
        let fresh = McpConnectionManager::default();
        assert!(fresh.connections().is_empty());
        assert_eq!(McpPresetStore::load(&path)?.presets().len(), 1);
        drop(temp);
        Ok(())
    }
    #[test]
    fn mcp_presets_corruption_backup_exact_and_no_secret_diagnostics() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join(FILENAME);
        let corrupt = br#"{"format_version":1,"presets":[],"token":"synthetic-private-fixture"}"#;
        fs::write(&path, corrupt)?;
        let err = match McpPresetStore::load(&path) {
            Ok(_) => panic!("corruption accepted"),
            Err(e) => e,
        };
        assert!(!format!("{e:?}", e = err).contains("synthetic-private-fixture"));
        let review = McpPresetRecoveryReview::prepare(&path)?;
        assert_eq!(review.sha256(), digest_string(corrupt));
        assert_eq!(review.size(), corrupt.len() as u64);
        assert!(review.recover(false).is_err());
        assert_eq!(fs::read(&path)?, corrupt);
        let stale = McpPresetRecoveryReview::prepare(&path)?;
        let changed = b"malformed changed bytes";
        fs::write(&path, changed)?;
        assert!(stale.recover(true).is_err());
        assert_eq!(fs::read(&path)?, changed);
        let backup = McpPresetRecoveryReview::prepare(&path)?.recover(true)?;
        assert_eq!(fs::read(&backup)?, changed);
        assert!(backup != path);
        assert!(McpPresetStore::load(&path)?.presets().is_empty());
        assert!(McpPresetRecoveryReview::prepare(&path).is_err());
        Ok(())
    }
    #[test]
    fn mcp_presets_denies_credentials_duplicate_fields_and_linked_files() -> Result<()> {
        for endpoint in [
            "https://user:secret@example.org/mcp",
            "https://example.org/mcp?token=dummy",
            "https://example.org/mcp#fragment",
            "https://example.org/mcp/access_token",
            "https://example.org/mcp/%73ecret",
            "https://example.org/mcp/abcdef0123456789abcdef0123456789",
            "http://example.org/mcp",
            "https://10.0.0.1/mcp",
            "https://example.org:443/mcp",
            "https://example.org/a/../mcp",
        ] {
            assert!(preset("test", endpoint).is_err(), "bad endpoint accepted");
        }
        assert!(
            McpPreset::new("test", "Bearer dummy", "https://example.org/mcp", PROTOCOL).is_err()
        );
        let temp = tempfile::tempdir()?;
        let path = temp.path().join(FILENAME);
        let mut store = McpPresetStore::load(&path)?;
        store.insert(preset("test", "https://example.org/mcp")?)?;
        store.save()?;
        let original = fs::read(&path)?;
        assert!(atomic_write(&path, b"must not replace", false).is_err());
        assert_eq!(fs::read(&path)?, original);
        let duplicate = br#"{"format_version":1,"format_version":1,"presets":[]}"#;
        assert!(decode(duplicate).is_err());
        let mut changed: serde_json::Value = serde_json::from_slice(&original)?;
        changed["presets"][0]["route_target"] = serde_json::json!({"module":"mcp","id":"other"});
        assert!(decode(&serde_json::to_vec(&changed)?).is_err());
        changed = serde_json::from_slice(&original)?;
        changed["presets"][0]["auth"] = serde_json::json!("bearer");
        assert!(decode(&serde_json::to_vec(&changed)?).is_err());
        let held = lock(&path)?;
        assert!(store.save().is_err());
        drop(held);
        assert_eq!(fs::read(&path)?, original);
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let hard = temp.path().join("hard");
            fs::hard_link(&path, &hard)?;
            assert!(McpPresetStore::load(&path).is_err());
            assert!(store.save().is_err());
            fs::remove_file(hard)?;
            let other = temp.path().join("other");
            fs::rename(&path, &other)?;
            symlink(&other, &path)?;
            assert!(McpPresetStore::load(&path).is_err());
            assert!(McpPresetRecoveryReview::prepare(&path).is_err());
            assert_eq!(fs::read(other)?, original);
        }
        Ok(())
    }
}
