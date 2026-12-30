//! Capability-gated, out-of-process JavaScript/TypeScript compatibility host.
//! The VM is an API adapter, NOT the security boundary. Untrusted execution
//! requires an OS sandbox; trusted fallback is an explicit, separate policy.
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::{Library, LibraryReader, Metadata, UnitManifest};
mod compat;
mod schema;
mod preferences;
mod menu;
pub use menu::{MenuCatalog, MenuEntry, MenuReview, MenuReviewUnit, UiBatchResult, UiValueRow};
#[cfg(windows)]
mod windows_sandbox;
pub use compat::{LibraryBridge, ResourceGrant, PluginUiTab, PluginUiTarget, PluginUiEvent, PluginUiAction, PluginOutputGrant, PluginOutput, HttpResponseGrant};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use zip::ZipArchive;

pub const HOST_API_VERSION: u32 = 1;
const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const MAX_EXPANDED: u64 = 128 * 1024 * 1024;
const MAX_ENTRY: u64 = 32 * 1024 * 1024;
const HARD_EXPANDED: u64 = 256 * 1024 * 1024;
const HARD_ENTRY: u64 = 64 * 1024 * 1024;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PackageQuota {
    pub max_expanded: u64,
    pub max_member: u64,
}
impl Default for PackageQuota {
    fn default() -> Self { Self { max_expanded: MAX_EXPANDED, max_member: MAX_ENTRY } }
}
impl PackageQuota {
    fn validate(self) -> Result<()> {
        ensure!(self.max_expanded > 0 && self.max_expanded <= HARD_EXPANDED
            && self.max_member > 0 && self.max_member <= HARD_ENTRY
            && self.max_member <= self.max_expanded, "invalid package quota");
        Ok(())
    }
    fn extended(self) -> bool { self.max_expanded > MAX_EXPANDED || self.max_member > MAX_ENTRY }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageInspection {
    pub manifest: PluginManifest,
    pub sha256: String,
    pub archive_bytes: u64,
    pub expanded_bytes: u64,
    pub largest_member: u64,
    pub entry_count: usize,
    pub default_quota_fits: bool,
}

const MAX_ENTRIES: usize = 4096;
const MAX_LINE: usize = 1024 * 1024;
const MAX_CALLS: usize = 1000;
const READ: &str = "bibliography:read";
const WRITE: &str = "bibliography:write";
const RESOURCE: &str = "resource:read";
pub const CITATION_EXPORT: &str = "citation:export";
pub const UI_CONTEXT: &str = "ui:context";
pub const UI_REGISTER: &str = "ui:register";
pub const OUTPUT_PROPOSE: &str = "output:propose";
pub const HTTP_RESPONSE: &str = "http:response";
const WORKER: &str = include_str!("worker.cjs");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub manifest_version: u32,
    pub host_api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub entry: String,
    pub compatibility: String,
    pub requested_permissions: BTreeSet<String>,
}
#[derive(Debug, Clone)]
pub struct InstalledPlugin {
    pub manifest: PluginManifest,
    pub directory: PathBuf,
    file_hashes: std::collections::BTreeMap<String, String>,
    quota: PackageQuota,
}
impl InstalledPlugin{
    /// Exact installed payload authority reviewed by a trusted native caller.
    /// Does not include mutable filesystem path or private preference state;
    /// canonical manifest, reviewed quota and all sorted file hashes are
    /// sufficient to bind the executable snapshot. No unverified archive
    /// or mutable registry name is trusted for this confirmation.
    pub fn authority_sha256(&self)->String{
        let encoded=serde_json::to_vec(&(&self.manifest,self.quota,&self.file_hashes))
            .expect("primitive plugin authority fields serialize");
        let mut h=Sha256::new();h.update(b"lit-installed-plugin-authority-v1\0");h.update(encoded);
        h.finalize().iter().map(|b|format!("{b:02x}")).collect()
    }
}
pub struct PluginRegistry {
    root: PathBuf,
}
fn valid_component(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@' | b'+'))
        && !s.ends_with('.')
}
fn safe_relative(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty()
            && name.len() <= 1024
            && !name.starts_with('/')
            && !name.contains('\\')
            && !name.contains(':')
            && !name.contains('\0'),
        "unsafe package path"
    );
    let mut out = PathBuf::new();
    for c in name.split('/') {
        ensure!(
            !c.is_empty()
                && c != "."
                && c != ".."
                && !c.ends_with('.')
                && !c.ends_with(' ')
                && !c.chars().any(char::is_control),
            "unsafe package component"
        );
        let stem = c.split('.').next().unwrap_or("").to_ascii_uppercase();
        ensure!(
            !matches!(
                stem.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ),
            "Windows reserved package path"
        );
        ensure!(
            !c.contains(['<', '>', '"', '|', '?', '*']),
            "invalid package filename"
        );
        out.push(c);
    }
    Ok(out)
}
fn digest(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn file_digest(path: &Path) -> Result<String> {
    let mut f = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
#[derive(Debug, Serialize, Deserialize)]
struct RegistryRecord {
    manifest: PluginManifest,
    archive_sha256: String,
    #[serde(default)]
    quota: PackageQuota,
    files: std::collections::BTreeMap<String, String>,
}
fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() <= max,
        "plugin file missing, linked or too large"
    );
    let mut v = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut v)?;
    ensure!(v.len() as u64 <= max, "plugin file grew during read");
    Ok(v)
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("manifest requires {k}"))
}
fn parse_manifest(bytes: &[u8]) -> Result<PluginManifest> {
    let v: Value = serde_json::from_slice(bytes)?;
    let name = field(&v, "name")?.to_owned();
    let version = field(&v, "version")?.to_owned();
    let manifest_version = v
        .get("manifest_version")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    let lit = v.get("lit_plugin");
    let (id, entry, compatibility, host_api_version, requested_permissions) =
        if let Some(spec) = lit {
            let id = field(spec, "id")?.to_owned();
            let entry = field(spec, "entry")?.to_owned();
            let api = spec
                .get("host_api_version")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32;
            ensure!(
                api == HOST_API_VERSION,
                "unsupported plugin host API version"
            );
            let permissions = spec
                .get("permissions")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("lit_plugin.permissions must be an array"))?;
            ensure!(permissions.len() <= 8, "unsupported permissions");
            let mut out = BTreeSet::new();
            for p in permissions {
                let p = p.as_str().ok_or_else(|| anyhow!("invalid permission"))?;
                ensure!(
                    matches!(p, READ | WRITE | RESOURCE | CITATION_EXPORT | UI_CONTEXT | UI_REGISTER | OUTPUT_PROPOSE | HTTP_RESPONSE),
                    "unsupported/unsafe permission {p}"
                );
                out.insert(p.to_owned());
            }
            (id, entry, "lit-native-ts-v1".to_owned(), api, out)
        } else {
            ensure!(
                manifest_version == 2 || manifest_version == 3,
                "unsupported XPI manifest version"
            );
            let id = v
                .pointer("/applications/zotero/id")
                .or_else(|| v.pointer("/browser_specific_settings/zotero/id"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("not a recognized Zotero XPI manifest"))?
                .to_owned();
            // No implicit access to powerful legacy globals. Read-only adapter only.
            (
                id,
                "bootstrap.js".to_owned(),
                "zotero-bootstrap-subset-v1".to_owned(),
                HOST_API_VERSION,
                BTreeSet::from([READ.to_owned(), WRITE.to_owned(), RESOURCE.to_owned(), CITATION_EXPORT.to_owned(), UI_CONTEXT.to_owned(), OUTPUT_PROPOSE.to_owned(), HTTP_RESPONSE.to_owned(), UI_REGISTER.to_owned()]),
            )
        };
    ensure!(
        valid_component(&id, 128) && valid_component(&version, 96),
        "invalid plugin identity/version"
    );
    ensure!(
        !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control),
        "invalid plugin name"
    );
    let entry_path = safe_relative(&entry)?;
    ensure!(
        matches!(
            entry_path.extension().and_then(|x| x.to_str()),
            Some("js") | Some("ts")
        ),
        "entry must be JS or TS bootstrap script"
    );
    Ok(PluginManifest {
        manifest_version,
        host_api_version,
        id,
        name,
        version,
        description: v
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(4096)
            .collect(),
        entry,
        compatibility,
        requested_permissions,
    })
}
fn tree_files(
    root: &Path,
    relative: &Path,
    files: &mut std::collections::BTreeMap<String, String>,
    quota: PackageQuota,
    total: &mut u64,
) -> Result<()> {
    for ent in fs::read_dir(root.join(relative))? {
        let ent = ent?;
        let rel = relative.join(ent.file_name());
        let ft = ent.file_type()?;
        ensure!(!ft.is_symlink(), "symlink forbidden in plugin tree");
        if ft.is_dir() {
            tree_files(root, &rel, files, quota, total)?;
        } else if ft.is_file() {
            let path = rel
                .to_str()
                .ok_or_else(|| anyhow!("non-UTF8 plugin path"))?
                .replace('\\', "/");
            ensure!(files.len() < MAX_ENTRIES, "too many plugin files");
            ensure!(
                ent.metadata()?.len() <= quota.max_member,
                "plugin member too large"
            );
            *total = total.checked_add(ent.metadata()?.len()).ok_or_else(|| anyhow!("plugin tree size overflow"))?;
            ensure!(*total <= quota.max_expanded, "plugin tree expanded quota exceeded");
            files.insert(path, file_digest(&ent.path())?);
        } else {
            bail!("unsupported plugin tree member")
        }
    }
    Ok(())
}
/// Inspect archive metadata/manifest without extraction, registration or execution.
pub fn inspect_package(archive: &Path) -> Result<PackageInspection> {
    let meta = fs::symlink_metadata(archive)?;
    ensure!(meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_ARCHIVE, "invalid or oversized XPI");
    let sha256 = file_digest(archive)?;
    let mut z = ZipArchive::new(File::open(archive)?)?;
    ensure!(!z.is_empty() && z.len() <= MAX_ENTRIES, "invalid XPI entry count");
    let mut expanded = 0u64;
    let mut largest = 0u64;
    let mut paths = HashSet::new();
    let mut prefixes = std::collections::BTreeMap::<String,String>::new();
    let mut regular_files = HashSet::new();
    let mut manifest_bytes = None;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let raw = f.name().trim_end_matches('/').to_owned();
        safe_relative(&raw)?;
        ensure!(paths.insert(raw.to_lowercase()), "duplicate/case-insensitive XPI member");
        let mut prefix = String::new();
        for component in raw.split('/') {
            if !prefix.is_empty() { prefix.push('/'); }
            prefix.push_str(component);
            if let Some(old) = prefixes.insert(prefix.to_lowercase(), prefix.clone()) {
                ensure!(old == prefix, "case-colliding XPI path");
            }
        }
        let mode = f.unix_mode().unwrap_or(0) & 0o170000;
        ensure!(matches!(mode, 0 | 0o100000 | 0o040000), "links/special files forbidden");
        if f.is_dir() { ensure!(f.size() == 0, "invalid directory member"); continue; }
        regular_files.insert(raw.clone());
        let size = f.size();
        largest = largest.max(size);
        expanded = expanded.checked_add(size).ok_or_else(|| anyhow!("XPI size overflow"))?;
        ensure!(size <= HARD_ENTRY && expanded <= HARD_EXPANDED, "XPI exceeds immutable hard limit");
        // A compression ratio check complements the absolute extraction limit.
        // Small members are exempt; large all-zero/repeated expansion is rejected.
        ensure!(size <= 1024*1024 || size <= f.compressed_size().saturating_mul(1000), "XPI compression ratio exceeds hard limit");
        if raw == "manifest.json" {
            ensure!(size <= MAX_LINE as u64, "manifest exceeds budget");
            let mut bytes = Vec::new();
            f.by_ref().take(MAX_LINE as u64 + 1).read_to_end(&mut bytes)?;
            ensure!(bytes.len() as u64 == size, "manifest size mismatch");
            manifest_bytes = Some(bytes);
        }
    }
    for path in &regular_files {
        let mut rest = path.as_str();
        while let Some((parent,_)) = rest.rsplit_once('/') {
            ensure!(!regular_files.contains(parent), "XPI member has file as parent");
            rest = parent;
        }
    }
    let manifest = parse_manifest(&manifest_bytes.ok_or_else(|| anyhow!("root manifest missing"))?)?;
    ensure!(regular_files.contains(&manifest.entry), "plugin bootstrap entry absent");
    ensure!(file_digest(archive)? == sha256, "XPI changed during inspection");
    Ok(PackageInspection { manifest, sha256, archive_bytes: meta.len(), expanded_bytes: expanded,
        largest_member: largest, entry_count: z.len(), default_quota_fits: expanded <= MAX_EXPANDED && largest <= MAX_ENTRY })
}
impl PluginRegistry {
    /// Registry path must be device-local (not under the library or synced archive).
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(path.as_ref())?;
        let root = fs::canonicalize(path.as_ref())?;
        ensure!(root.is_dir(), "invalid plugin registry directory");
        Ok(Self { root })
    }
    fn version_dir(&self, id: &str, version: &str) -> Result<PathBuf> {
        ensure!(
            valid_component(id, 128) && valid_component(version, 96),
            "invalid plugin identifier"
        );
        Ok(self.root.join(digest(id)).join(version))
    }
    pub fn install_xpi(&self, archive: &Path) -> Result<InstalledPlugin> {
        self.install_reviewed_xpi(archive, None, PackageQuota::default())
    }
    /// Caller must explicitly approve this exact inspected SHA-256 before supplying
    /// extended quota. Extended packages may only run in strict OS isolation.
    pub fn install_xpi_with_quota(&self, archive: &Path, approved_sha256: &str, quota: PackageQuota) -> Result<InstalledPlugin> {
        self.install_reviewed_xpi(archive, Some(approved_sha256), quota)
    }
    fn install_reviewed_xpi(&self, archive: &Path, approved_sha256: Option<&str>, quota: PackageQuota) -> Result<InstalledPlugin> {
        quota.validate()?;
        let inspection = inspect_package(archive)?;
        if let Some(expected) = approved_sha256 {
            ensure!(expected == inspection.sha256, "reviewed XPI digest mismatch");
        } else {
            ensure!(!quota.extended(), "extended quota requires explicit package review");
        }
        ensure!(inspection.expanded_bytes <= quota.max_expanded && inspection.largest_member <= quota.max_member, "XPI exceeds approved quota");
        let archive_sha256 = inspection.sha256;
        let mut z = ZipArchive::new(File::open(archive)?)?;
        ensure!(
            z.len() > 0 && z.len() <= MAX_ENTRIES,
            "invalid XPI entry count"
        );
        let stage = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&self.root)?;
        let payload = stage.path().join("payload");
        fs::create_dir(&payload)?;
        let mut provided = HashSet::new();
        let mut spelling = std::collections::BTreeMap::<String, String>::new();
        let mut expanded = 0u64;
        for i in 0..z.len() {
            let mut f = z.by_index(i)?;
            let raw = f.name().trim_end_matches('/');
            let rel = safe_relative(raw)?;
            let mut prefix = String::new();
            for component in raw.split('/') {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(component);
                let lower = prefix.to_lowercase();
                if let Some(previous) = spelling.insert(lower, prefix.clone()) {
                    ensure!(previous == prefix, "case-colliding XPI directory/file path");
                }
            }
            ensure!(
                provided.insert(raw.to_lowercase()),
                "duplicate/case-insensitive XPI member"
            );
            let mode = f.unix_mode().unwrap_or(0) & 0o170000;
            ensure!(
                matches!(mode, 0 | 0o100000 | 0o040000),
                "links/special files in XPI forbidden"
            );
            let out = payload.join(rel);
            if f.is_dir() {
                fs::create_dir_all(&out)?;
                continue;
            }
            let size = f.size();
            ensure!(size <= quota.max_member, "individual XPI member too large");
            expanded = expanded
                .checked_add(size)
                .ok_or_else(|| anyhow!("XPI size overflow"))?;
            ensure!(expanded <= quota.max_expanded, "expanded XPI exceeds budget");
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut dest = OpenOptions::new().create_new(true).write(true).open(&out)?;
            let n = io::copy(&mut f.by_ref().take(quota.max_member + 1), &mut dest)?;
            ensure!(n == size && n <= quota.max_member, "XPI member size mismatch");
            dest.sync_all()?;
        }
        ensure!(
            file_digest(archive)? == archive_sha256,
            "XPI changed while reading"
        );
        let manifest = parse_manifest(&read_bounded(
            &payload.join("manifest.json"),
            MAX_LINE as u64,
        )?)?;
        let entry = payload.join(safe_relative(&manifest.entry)?);
        ensure!(entry.is_file(), "plugin bootstrap entry absent");
        let mut files = std::collections::BTreeMap::new();
        tree_files(&payload, Path::new(""), &mut files, quota, &mut 0)?;
        let record = RegistryRecord {
            manifest: manifest.clone(),
            archive_sha256,
            quota,
            files,
        };
        let mut rec = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(stage.path().join("record.json"))?;
        serde_json::to_writer_pretty(&mut rec, &record)?;
        rec.sync_all()?;
        let dest = self.version_dir(&manifest.id, &manifest.version)?;
        fs::create_dir_all(dest.parent().unwrap())?;
        ensure!(
            !dest.exists(),
            "plugin version already installed; uninstall before replacing"
        );
        let staged = stage.keep();
        if let Err(e) = fs::rename(&staged, &dest) {
            let _ = fs::remove_dir_all(&staged);
            return Err(e.into());
        }
        self.get(&manifest.id, &manifest.version)
    }
    pub fn get(&self, id: &str, version: &str) -> Result<InstalledPlugin> {
        let dir = self.version_dir(id, version)?;
        let m = fs::symlink_metadata(&dir)?;
        ensure!(
            m.is_dir() && !m.file_type().is_symlink(),
            "invalid installed plugin directory"
        );
        let canonical = fs::canonicalize(&dir)?;
        ensure!(canonical.starts_with(&self.root), "registry path escape");
        let record: RegistryRecord =
            serde_json::from_slice(&read_bounded(&dir.join("record.json"), 4 * 1024 * 1024)?)?;
        ensure!(
            record.manifest.id == id && record.manifest.version == version,
            "registry identity mismatch"
        );
        let payload = dir.join("payload");
        let pm = fs::symlink_metadata(&payload)?;
        ensure!(
            pm.is_dir() && !pm.file_type().is_symlink(),
            "invalid installed payload"
        );
        let mut files = std::collections::BTreeMap::new();
        record.quota.validate()?;
        tree_files(&payload, Path::new(""), &mut files, record.quota, &mut 0)?;
        ensure!(
            files == record.files,
            "installed plugin files modified; reinstall before executing"
        );
        let verified = parse_manifest(&read_bounded(
            &payload.join("manifest.json"),
            MAX_LINE as u64,
        )?)?;
        let mut recorded_manifest = record.manifest.clone();
        // Previous legacy adapter versions inferred exactly these three potential
        // capabilities. Newly supported capabilities are still explicit run grants.
        if recorded_manifest.compatibility == "zotero-bootstrap-subset-v1" {
            let original = BTreeSet::from([READ.to_owned(),WRITE.to_owned(),RESOURCE.to_owned()]);
            let prior = BTreeSet::from([READ.to_owned(),WRITE.to_owned(),RESOURCE.to_owned(),CITATION_EXPORT.to_owned(),UI_CONTEXT.to_owned()]);
            let previous = BTreeSet::from([READ.to_owned(),WRITE.to_owned(),RESOURCE.to_owned(),CITATION_EXPORT.to_owned(),UI_CONTEXT.to_owned(),OUTPUT_PROPOSE.to_owned(),HTTP_RESPONSE.to_owned()]);
            if recorded_manifest.requested_permissions == original || recorded_manifest.requested_permissions == prior || recorded_manifest.requested_permissions == previous {
                recorded_manifest.requested_permissions.extend([CITATION_EXPORT.to_owned(),UI_CONTEXT.to_owned(),OUTPUT_PROPOSE.to_owned(),HTTP_RESPONSE.to_owned(),UI_REGISTER.to_owned()]);
            }
        }
        ensure!(
            serde_json::to_value(&verified)? == serde_json::to_value(&recorded_manifest)?,
            "manifest record mismatch"
        );
        Ok(InstalledPlugin {
            manifest: verified,
            directory: payload,
            file_hashes: record.files,
            quota: record.quota,
        })
    }
    pub fn list(&self) -> Result<Vec<PluginManifest>> {
        let mut out = Vec::new();
        for d in fs::read_dir(&self.root)? {
            let d = d?;
            if !d.file_type()?.is_dir() || d.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            for v in fs::read_dir(d.path())? {
                let v = v?;
                if !v.file_type()?.is_dir() {
                    continue;
                }
                if let Ok(bytes) = read_bounded(&v.path().join("record.json"), 4 * 1024 * 1024) {
                    if let Ok(r) = serde_json::from_slice::<RegistryRecord>(&bytes) {
                        if let Ok(p) = self.get(&r.manifest.id, &r.manifest.version) {
                            out.push(p.manifest)
                        }
                    }
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id).then(a.version.cmp(&b.version)));
        Ok(out)
    }
    pub fn uninstall(&self, id: &str, version: &str) -> Result<()> {
        let dir = self.version_dir(id, version)?;
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            meta.is_dir() && !meta.file_type().is_symlink(),
            "invalid uninstall location"
        );
        ensure!(
            fs::canonicalize(&dir)?.starts_with(&self.root),
            "uninstall path escapes registry"
        );
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    pub fn run_readonly(
        &self,
        id: &str,
        version: &str,
        library: &Path,
        options: &RunOptions,
    ) -> Result<RunReport> {
        let mut bridge = LibraryBridge::readonly(library)?;
        let root = bridge.root();
        // Native device/plugins is explicitly excluded from unit sync/export.
        // Reject arbitrary roots under shared units or ancestors of the library.
        ensure!(
            !root.starts_with(&self.root)
                && (!self.root.starts_with(root)
                    || self.root.starts_with(root.join("device/plugins"))),
            "plugin registry must be device-local"
        );

        self.run(id, version, &mut bridge, options)
    }
    pub fn run(
        &self,
        id: &str,
        version: &str,
        bridge: &mut impl Bridge,
        options: &RunOptions,
    ) -> Result<RunReport> {
        let plugin = self.get(id, version)?;
        ensure!(
            options
                .permissions
                .is_subset(&plugin.manifest.requested_permissions),
            "requested execution permissions not declared in manifest"
        );
        run_worker(
            &plugin,
            bridge,
            options,
            LifecycleInvocation::Startup,
            None,
            Some(preferences::PreferenceTxn::open(&self.root, id)?),
        )
    }
    /// Execute the exact verified installed authority presented in a native
    /// review. A changed same-version payload/quota is not an approval. The
    /// same verified object is passed into the existing worker which copies
    /// and rehashes every file before launch; no second unchecked lookup.
    pub fn run_reviewed(
        &self,id:&str,version:&str,expected_sha256:&str,
        bridge:&mut impl Bridge,options:&RunOptions,
    )->Result<RunReport>{
        let plugin=self.get(id,version)?;
        ensure!(expected_sha256.len()==64&&plugin.authority_sha256()==expected_sha256,
            "installed plugin authority changed since native review");
        ensure!(options.permissions.is_subset(&plugin.manifest.requested_permissions),
            "requested execution permissions not declared in manifest");
        ensure!(options.policy==RuntimePolicy::SandboxRequired,
            "reviewed native plugin action requires strict OS isolation");
        run_worker(&plugin,bridge,options,LifecycleInvocation::Startup,None,
            Some(preferences::PreferenceTxn::open(&self.root,id)?))
    }
    pub fn run_lifecycle(
        &self,
        id: &str,
        version: &str,
        bridge: &mut impl Bridge,
        options: &RunOptions,
        action: LifecycleInvocation,
    ) -> Result<RunReport> {
        let plugin = self.get(id, version)?;
        ensure!(
            options
                .permissions
                .is_subset(&plugin.manifest.requested_permissions),
            "execution permissions not declared/available"
        );
        if let LifecycleInvocation::Notification {
            action,
            event_type,
            item_ids,
        } = &action
        {
            ensure!(
                matches!(action.as_str(), "add" | "modify" | "delete" | "remove")
                    && matches!(
                        event_type.as_str(),
                        "item" | "note" | "attachment" | "annotation" | "collection" | "tag"
                    )
                    && !item_ids.is_empty() && item_ids.len() <= 100
                    && item_ids.iter().all(|id|!id.is_empty()&&id.len()<=4096&&!id.chars().any(char::is_control)),
                "invalid native event"
            );
        }
        run_worker(
            &plugin,
            bridge,
            options,
            action,
            None,
            Some(preferences::PreferenceTxn::open(&self.root, id)?),
        )
    }
}

/// Explicit native lifecycle invocation; install/uninstall never auto-execute unknown code.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LifecycleInvocation {
    Startup,
    InstallHook,
    UninstallHook,
    Notification {
        action: String,
        event_type: String,
        item_ids: Vec<String>,
    },
}
impl Default for LifecycleInvocation {
    fn default() -> Self {
        Self::Startup
    }
}
/// Known credential parameter names are denied at the host URL boundary,
/// independently of Capture's typed DTO validation. We make no claim that
/// arbitrary raw document text or already-supplied response bodies lack secrets.
fn credential_url_name(name:&str,deny_generic_key:bool)->bool{
    let lower=name.to_ascii_lowercase();
    let key=lower.strip_prefix("data-").unwrap_or(&lower);
    (deny_generic_key&&key=="key")||key.starts_with("x-amz-")||key.starts_with("x-goog-")||
        matches!(key,"access_token"|"refresh_token"|"id_token"|"token"|"sessionid"|"session_id"|"session"|"sid"|
          "auth"|"authorization"|"password"|"secret"|"api_key"|"api-key"|"apikey"|"signature"|"sig"|
          "oauth_verifier"|"oauth_token"|"csrf-token"|"csrf_token"|"xsrf-token"|"xsrf_token"|"auth-token")
}
pub(crate) fn checked_offline_url(raw:&str,https_only:bool,allow_fragment:bool,deny_generic_key:bool)->Result<url::Url>{
    ensure!(!raw.is_empty()&&raw.len()<=8192,"offline URL outside size budget");
    let u=url::Url::parse(raw).map_err(|_|anyhow!("invalid offline URL"))?;
    ensure!((if https_only{u.scheme()=="https"}else{matches!(u.scheme(),"http"|"https")})
        &&u.host().is_some()&&u.username().is_empty()&&u.password().is_none()
        &&(allow_fragment||u.fragment().is_none()),"offline URL requires credential-free HTTP(S) resource");
    ensure!(!u.query_pairs().any(|(k,_)|credential_url_name(&k,deny_generic_key)),"credential parameter denied in offline URL");
    if let Some(fragment)=u.fragment(){
        ensure!(!url::form_urlencoded::parse(fragment.as_bytes()).any(|(k,_)|credential_url_name(&k,deny_generic_key)),"credential fragment denied in offline URL");
    }
    Ok(u)
}
fn validate_translator_urls(input:&Value,kind:&str)->Result<()>{
    match input.get("url"){
        Some(Value::String(raw)) if !raw.is_empty()=>{checked_offline_url(raw,false,true,false)?;},
        None|Some(Value::Null)|Some(Value::String(_)) if kind=="import"=>{},
        _=>bail!("offline web translator requires a credential-free HTTP(S) URL")
    }
    if let Some(value)=input.get("responses").filter(|v|!v.is_null()){
        let map=value.as_object().context("offline response map must be an object")?;
        ensure!(map.len()<=32,"offline response map exceeds budget");
        for key in map.keys(){
            let u=checked_offline_url(key,true,false,true)?;
            ensure!(u.as_str()==key,"offline response URL must be canonical");
        }
    }
    Ok(())
}
/// Offline translator preview. Source is explicitly supplied by native caller,
/// no direct access to library, arbitrary paths or network. Returned JSON drafts
/// need independent capture-layer validation and explicit apply confirmation.
pub fn preview_translator(source: &Path, input: Value, options: &RunOptions) -> Result<Value> {
    let text = read_bounded(source, MAX_ENTRY)?;
    let text = String::from_utf8(text)?;
    let (metadata, script) = translator_header(&text)?;
    ensure!(
        serde_json::to_vec(&input)?.len() < MAX_LINE - 32 * 1024,
        "translator input exceeds host protocol budget"
    );
    let kind = input
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("translator input kind required"))?;
    ensure!(
        matches!(kind, "web" | "import"),
        "unsupported translator input kind"
    );
    validate_translator_urls(&input,kind)?;
    if let Some(meta) = metadata.as_ref() {
        if let Some(types) = meta.get("translatorType").and_then(Value::as_u64) {
            let bit = if kind == "import" { 1 } else { 4 };
            ensure!(
                types & bit != 0,
                "translator does not declare requested mode"
            );
        }
    }
    let td = tempfile::tempdir()?;
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("js");
    ensure!(
        matches!(ext, "js" | "ts"),
        "translator source must be JS/TS"
    );
    let entry = format!("translator.{ext}");
    fs::write(td.path().join(&entry), script.as_bytes())?;
    let id = metadata
        .as_ref()
        .and_then(|v| v.get("translatorID"))
        .and_then(Value::as_str)
        .filter(|s| valid_component(s, 128))
        .unwrap_or("offline-translator")
        .to_owned();
    let name = metadata
        .as_ref()
        .and_then(|v| v.get("label"))
        .and_then(Value::as_str)
        .unwrap_or("Offline translator")
        .chars()
        .take(256)
        .collect();
    let manifest = PluginManifest {
        manifest_version: 1,
        host_api_version: HOST_API_VERSION,
        id,
        name,
        version: "preview".into(),
        description: "Explicit offline translator preview".into(),
        entry: entry.clone(),
        compatibility: "zotero-translator-subset-v1".into(),
        requested_permissions: BTreeSet::new(),
    };
    let directory = fs::canonicalize(td.path())?;
    let hash = file_digest(&directory.join(&entry))?;
    let plugin = InstalledPlugin {
        manifest,
        directory,
        file_hashes: std::collections::BTreeMap::from([(entry, hash)]),
        quota: PackageQuota::default(),
    };
    struct NoLibrary;
    impl Bridge for NoLibrary {
        fn invoke(&mut self, _: &str, _: Value) -> Result<Value> {
            bail!("translator preview cannot access library or arbitrary resources")
        }
    }
    let mut options = options.clone();
    options.permissions.clear();
    let report = run_worker(
        &plugin,
        &mut NoLibrary,
        &options,
        LifecycleInvocation::Startup,
        Some(input),
        None,
    )?;
    Ok(report.startup_result)
}
fn translator_header(text: &str) -> Result<(Option<Value>, &str)> {
    let trimmed = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if !trimmed.starts_with('{') {
        return Ok((None, text));
    }
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in trimmed.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                quoted = false;
            }
            continue;
        }
        if c == '"' {
            quoted = true;
        } else if c == '{' {
            depth += 1;
        } else if c == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                let end = i + c.len_utf8();
                if let Ok(v) = serde_json::from_str::<Value>(&trimmed[..end]) {
                    if v.get("translatorID").is_some() && v.get("label").is_some() {
                        return Ok((Some(v), &trimmed[end..]));
                    }
                }
                return Ok((None, text));
            }
        }
        if i > 256 * 1024 {
            break;
        }
    }
    Ok((None, text))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimePolicy {
    /// Real OS sandbox required; no implicit fallback on any platform.
    SandboxRequired,
    /// Human explicitly trusts the specific installed code. Node permissions and
    /// API restrictions remain, but there is no OS network isolation. Never use
    /// this as an untrusted-code sandbox.
    TrustedUnsandboxed,
}
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub node: PathBuf,
    pub policy: RuntimePolicy,
    pub permissions: BTreeSet<String>,
    pub timeout: Duration,
}
impl Default for RunOptions {
    fn default() -> Self {
        Self {
            node: PathBuf::from("node"),
            policy: RuntimePolicy::SandboxRequired,
            permissions: BTreeSet::from([READ.to_owned()]),
            timeout: Duration::from_secs(15),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunReport {
    pub id: String,
    pub version: String,
    pub calls: usize,
    pub sandboxed: bool,
    pub startup_result: Value,
    pub shutdown_complete: bool,
    #[serde(default)]
    pub proposed_outputs: Vec<PluginOutput>,
}
/// Bridge accepts only versioned, typed host methods. There is deliberately no
/// arbitrary database, network, filesystem, process or code execution endpoint.
pub trait Bridge {
    fn begin_run(&mut self) {}
    fn finish_run(&mut self, _success: bool) -> Vec<PluginOutput> { vec![] }
    fn invoke(&mut self, method: &str, params: Value) -> Result<Value>;
    /// Host-native notification projection. A bridge that does not implement
    /// scoped event authority must never pass caller-supplied identities
    /// through to a worker. Returned pairs are native and synthetic numeric IDs.
    fn project_notification(&mut self,_event_type:&str,_item_ids:&[String])->Result<Vec<(String,u64)>> {
        bail!("native notification authority unavailable")
    }
    fn bootstrap_context(&mut self, _permissions: &BTreeSet<String>) -> Result<Value> {
        Ok(json!({}))
    }
}
pub(crate) fn bounded_field(v: &Value, name: &str, max: usize) -> Result<Option<String>> {
    let Some(value) = v.get(name) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let s = value.as_str().ok_or_else(|| anyhow!("invalid {name}"))?;
    ensure!(s.len() <= max, "{name} too long");
    Ok(Some(s.to_owned()))
}
fn permission(method: &str) -> Option<&'static str> {
    match method {
        "citation.export" | "citation.quickCopy" => Some(CITATION_EXPORT),
        "items.get"
        | "items.versions"
        | "items.children"
        | "items.parent"
        | "items.topLevel"
        | "items.key"
        | "items.uri"
        | "tags.list"
        | "tags.items"
        | "items.search"
        | "items.page"
        | "items.searchConditions"
        | "collections.list"
        | "collections.items"
        | "collections.itemsExact"
        | "collections.containingItems"
        | "collections.hasItem"
        | "collections.key"
        | "collections.children"
        | "notes.document"
        | "annotations.count"
        | "annotations.list"
        | "attachments.best" => Some(READ),
        "items.create"
        | "items.updateMetadata"
        | "items.addNote"
        | "notes.create"
        | "notes.update" => Some(WRITE),
        "resources.read" | "resources.available" => Some(RESOURCE),
        "outputs.stage" | "outputs.read" => Some(OUTPUT_PROPOSE),
        "http.response" => Some(HTTP_RESPONSE),
        _ => None,
    }
}
fn find_node(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() || path.components().count() > 1 {
        return Ok(fs::canonicalize(path)?);
    }
    let name = path.as_os_str();
    for p in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = p.join(name);
        if candidate.is_file() {
            return Ok(fs::canonicalize(candidate)?);
        }
        #[cfg(windows)]
        {
            let candidate = p.join(name).with_extension("exe");
            if candidate.is_file() {
                return Ok(fs::canonicalize(candidate)?);
            }
        }
    }
    bail!("Node 22.13+ runtime not found")
}
fn sandbox_command(node: &Path, worker: &Path, plugin: &Path) -> Result<Command> {
    #[cfg(target_os = "linux")]
    {
        let bwrap = ["/usr/bin/bwrap", "/bin/bwrap"]
            .iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .ok_or_else(|| {
                anyhow!("bubblewrap unavailable: refusing untrusted plugin execution")
            })?;
        let mut c = Command::new(bwrap);
        c.args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "PATH",
            "/usr/bin",
            "--ro-bind",
            "/usr",
            "/usr",
        ]);
        for p in ["/lib", "/lib64", "/lib32"] {
            if Path::new(p).exists() {
                c.args(["--ro-bind", p, p]);
            }
        }
        c.args([
            "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--dir", "/runner",
        ]);
        c.arg("--ro-bind").arg(node).arg("/runner/node");
        c.arg("--ro-bind").arg(worker).arg("/runner/worker.cjs");
        c.arg("--ro-bind").arg(plugin).arg("/plugin");
        c.args([
            "--chdir",
            "/tmp",
            "/runner/node",
            "--permission",
            "--allow-fs-read=/runner",
            "--allow-fs-read=/plugin",
            "--max-old-space-size=128",
            "/runner/worker.cjs",
        ]);
        Ok(c)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (node, worker, plugin);
        bail!("OS plugin sandbox unavailable on this platform; explicit trusted mode is required")
    }
}
enum ChildGuard {
    Command(Child),
    #[cfg(windows)]
    Sandbox(windows_sandbox::SandboxedChild),
}
impl ChildGuard {
    fn stop(&mut self) {
        match self {
            Self::Command(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            #[cfg(windows)]
            Self::Sandbox(child) => child.stop(),
        }
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.stop()
    }
}
type WorkerStreams = (
    ChildGuard,
    Box<dyn Write + Send>,
    Box<dyn Read + Send>,
    Box<dyn Read + Send>,
);
fn launch_worker(
    node: &Path,
    worker: &Path,
    plugin: &Path,
    stage: &Path,
    sandboxed: bool,
) -> Result<WorkerStreams> {
    #[cfg(windows)]
    if sandboxed {
        let (child,input,output,errors)=windows_sandbox::spawn(node,worker,plugin,stage).context("mandatory Windows AppContainer/Job sandbox unavailable or denied; no unsandboxed fallback")?;
        return Ok((
            ChildGuard::Sandbox(child),
            Box::new(input),
            Box::new(output),
            Box::new(errors),
        ));
    }
    let mut command = if sandboxed {
        sandbox_command(node, worker, plugin)?
    } else {
        let mut c = Command::new(node);
        c.env_clear();
        #[cfg(windows)]
        for key in ["SystemRoot", "WINDIR"] {
            if let Some(v) = std::env::var_os(key) {
                c.env(key, v);
            }
        }
        c.current_dir(stage);
        c.arg("--permission")
            .arg(format!("--allow-fs-read={}", worker.display()))
            .arg(format!("--allow-fs-read={}", plugin.display()))
            .arg("--max-old-space-size=128")
            .arg(worker);
        c
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW; worker uses pipes
    }
    let mut process = command
        .spawn()
        .context("starting controlled Node plugin process")?;
    let input = process.stdin.take().context("missing plugin stdin")?;
    let output = process.stdout.take().context("missing plugin stdout")?;
    let errors = process.stderr.take().context("missing plugin stderr")?;
    Ok((
        ChildGuard::Command(process),
        Box::new(input),
        Box::new(output),
        Box::new(errors),
    ))
}
fn run_worker(
    plugin: &InstalledPlugin,
    bridge: &mut impl Bridge,
    options: &RunOptions,
    lifecycle: LifecycleInvocation,
    translator_input: Option<Value>,
    preferences: Option<preferences::PreferenceTxn>,
) -> Result<RunReport> {
    run_worker_plan(plugin,bridge,options,lifecycle,translator_input,preferences,None)
}
fn run_worker_plan(
    plugin: &InstalledPlugin,
    bridge: &mut impl Bridge,
    options: &RunOptions,
    lifecycle: LifecycleInvocation,
    translator_input: Option<Value>,
    mut preferences: Option<preferences::PreferenceTxn>,
    menu_plan: Option<&menu::WorkerPlan>,
) -> Result<RunReport> {
    ensure!(
        options.timeout >= Duration::from_millis(100)
            && options.timeout <= Duration::from_secs(120),
        "invalid plugin timeout"
    );
    plugin.quota.validate()?;
    ensure!(!plugin.quota.extended() || options.policy == RuntimePolicy::SandboxRequired, "extended package requires strict OS sandbox");
    let node = find_node(&options.node)?;
    let stage = tempfile::tempdir()?;
    let worker = stage.path().join("worker.cjs");
    // Embed the *same* pinned structural JSON used by Rust, as data
    // into the trusted worker script. No runtime filesystem/network schema
    // lookup, and no executable third-party schema source.
    let schema_marker="/*__LIT_ZOTERO_SCHEMA__*/null";
    ensure!(WORKER.matches(schema_marker).count()==1,"worker schema marker mismatch");
    fs::write(&worker,WORKER.replacen(schema_marker,schema::JSON.trim(),1))?;
    let immutable = stage.path().join("plugin");
    fs::create_dir(&immutable)?;
    let mut total = 0u64;
    for (relative, expected) in &plugin.file_hashes {
        let rel = safe_relative(relative)?;
        let source = plugin.directory.join(&rel);
        let canonical = fs::canonicalize(&source)?;
        ensure!(
            canonical.starts_with(&plugin.directory) && fs::symlink_metadata(&source)?.is_file(),
            "installed plugin file escaped its root"
        );
        let data = read_bounded(&source, plugin.quota.max_member)?;
        total = total
            .checked_add(data.len() as u64)
            .ok_or_else(|| anyhow!("execution snapshot size overflow"))?;
        ensure!(total <= plugin.quota.max_expanded, "execution snapshot exceeds budget");
        let actual: String = Sha256::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        ensure!(
            &actual == expected,
            "installed plugin file changed during launch"
        );
        let target = immutable.join(rel);
        fs::create_dir_all(target.parent().unwrap())?;
        fs::write(target, data)?;
    }
    bridge.begin_run();
    let mut host_context = bridge.bootstrap_context(&options.permissions)?;
    if !options.permissions.contains(READ) {
        if let Some(context) = host_context.as_object_mut() { context.remove("collectionItemsSnapshot"); }
    }

    // The native runner, not a custom bootstrap provider, owns this
    // synchronous disclosure gate; styles/results cannot enter a worker
    // with partial citation permissions.
    if !options.permissions.contains(READ)||!options.permissions.contains(CITATION_EXPORT){
        if let Some(context)=host_context.as_object_mut(){
            context.remove("citationStyles");context.remove("quickCopySnapshot");
        }
    }

    let (lifecycle,native_notification)=match lifecycle {
        LifecycleInvocation::Notification{action,event_type,item_ids}=>{
            ensure!(options.permissions.contains(READ),"native notification requires read permission");
            let rows=bridge.project_notification(&event_type,&item_ids)?;
            ensure!(!rows.is_empty()&&rows.len()<=item_ids.len(),"no current scoped notification targets");
            let mut seen=BTreeSet::new();let mut numeric=BTreeSet::new();
            ensure!(rows.iter().all(|(id,n)|!id.is_empty()&&id.len()<=4096&&!id.chars().any(char::is_control)&&*n>0&&*n<=9_007_199_254_740_991&&seen.insert(id.clone())&&numeric.insert(*n)),"invalid or ambiguous native notification projection");
            let projected=json!({"action":action,"type":event_type,"ids":rows.iter().map(|(id,_)|id).collect::<Vec<_>>(),"numericIds":rows.iter().map(|(_,n)|n).collect::<Vec<_>>()});
            // No raw unapproved input identity survives into the worker's
            // transport payload, including lifecycle metadata.
            (json!({"kind":"notification"}),Some(projected))
        },
        other=>(serde_json::to_value(other)?,None),
    };
    if let Some(prefs) = &preferences { host_context["privatePrefs"] = prefs.context(); }
    let sandboxed = options.policy == RuntimePolicy::SandboxRequired;
    let (mut child, mut input, stdout, stderr) =
        launch_worker(&node, &worker, &immutable, stage.path(), sandboxed)?;
    // Writes to a full pipe must not defeat the host's absolute deadline.
    // Main thread can kill the worker while the dedicated writer is blocked.
    type PendingWrite = (Vec<u8>, mpsc::SyncSender<io::Result<()>>);
    let (write_tx, write_rx)=mpsc::sync_channel::<PendingWrite>(1);
    let input_writer=thread::spawn(move || {
        while let Ok((data,ack))=write_rx.recv() {
            let result=input.write_all(&data).and_then(|_|input.flush());
            let failed=result.is_err();
            let _=ack.send(result);
            if failed {break;}
        }
    });
    let (tx, rx) = mpsc::sync_channel(16);
    let output = thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            match (&mut r)
                .take((MAX_LINE + 1) as u64)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => break,
                Ok(n) if n > MAX_LINE => {
                    let _ = tx.send(Err(anyhow!("plugin RPC line exceeded budget")));
                    break;
                }
                Ok(_) => {
                    if tx
                        .send(
                            serde_json::from_slice::<Value>(&line)
                                .map_err(|e| anyhow!("invalid worker protocol: {e}")),
                        )
                        .is_err()
                    {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e.into()));
                    break;
                }
            }
        }
    });
    let diagnostics = thread::spawn(move || {
        let mut s = stderr;
        let mut out = Vec::new();
        let _ = (&mut s).take(16 * 1024).read_to_end(&mut out);
        let _ = io::copy(&mut s, &mut io::sink());
        String::from_utf8_lossy(&out).into_owned()
    });
    let deadline = Instant::now() + options.timeout;
    let mut calls = 0;
    let mut startup_result = Value::Null;
    let mut complete = false;
    let mut menu_invoked = false;
    let root_path = if sandboxed && cfg!(target_os = "linux") {
        "/plugin".to_owned()
    } else {
        immutable.to_string_lossy().into_owned()
    };
    let init = json!({"jsonrpc":"2.0","id":"host-init","method":"host.start","params":{"apiVersion":HOST_API_VERSION,"manifest":plugin.manifest,"root":root_path,"hostContext":host_context,"lifecycle":lifecycle,"nativeNotification":native_notification,"translatorInput":translator_input,"menuMode":menu_plan.map(|_|true).unwrap_or(false)}});
    let process_result: Result<()> = (|| {
        send_line_deadline(&write_tx, &init, deadline)?;
        let mut initialized = false;
        let mut last_request_id=0u64;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "plugin deadline exceeded");
            let msg = match rx.recv_timeout(remaining) {
                Ok(x) => x?,
                Err(mpsc::RecvTimeoutError::Timeout) => bail!("plugin deadline exceeded"),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("plugin exited before shutdown acknowledgement")
                }
            };
            ensure!(
                msg.get("jsonrpc").and_then(Value::as_str) == Some("2.0"),
                "invalid JSON-RPC version"
            );
            if let Some(method) = msg.get("method").and_then(Value::as_str) {
                let id = msg
                    .get("id")
                    .cloned()
                    .ok_or_else(|| anyhow!("plugin bridge requires request ID"))?;
                let request_id=id.as_u64().ok_or_else(||anyhow!("invalid plugin bridge request ID"))?;
                ensure!(request_id>last_request_id, "duplicate or reordered bridge request ID");
                last_request_id=request_id;
                calls += 1;
                ensure!(calls <= MAX_CALLS, "plugin bridge call budget exhausted");
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                let result = if permission(method)
                    .map(|p| options.permissions.contains(p))
                    .unwrap_or(false)
                    && (!matches!(method,"citation.export"|"citation.quickCopy") || options.permissions.contains(READ))
                {
                    bridge.invoke(method, params)
                } else {
                    Err(anyhow!(
                        "permission denied: unsupported or unauthorized capability"
                    ))
                };
                let response = match result {
                    Ok(v) => json!({"jsonrpc":"2.0","id":id,"result":v}),
                    Err(e) => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":e.to_string().chars().take(2048).collect::<String>()}})
                    }
                };
                send_line_deadline(&write_tx, &response, deadline)?;
            } else if msg.get("id").and_then(Value::as_str) == Some("host-init") {
                ensure!(!initialized, "duplicate startup response");
                initialized = true;
                if let Some(e) = msg.get("error") {
                    bail!("plugin startup failed: {}", e)
                }
                startup_result = msg.get("result").cloned().unwrap_or(Value::Null);
                if let Some(plan)=menu_plan {
                    let catalog=menu::MenuCatalog::from_worker(plugin,&startup_result)?;
                    if let menu::WorkerPlan::Invoke{expected,entry_id}=plan {
                        ensure!(&catalog==expected,"plugin menu registration changed since native review");
                        send_line_deadline(&write_tx,&json!({"jsonrpc":"2.0","id":"host-menu","method":"host.menu.invoke","params":{"entryId":entry_id}}),deadline)?;
                        continue;
                    }
                    startup_result=serde_json::to_value(catalog)?;
                }
                send_line_deadline(&write_tx,&json!({"jsonrpc":"2.0","id":"host-stop","method":"host.stop","params":{}}),deadline)?;
            } else if msg.get("id").and_then(Value::as_str) == Some("host-menu") {
                ensure!(initialized&&!menu_invoked&&matches!(menu_plan,Some(menu::WorkerPlan::Invoke{..})),"unexpected menu invocation response");
                ensure!(msg.get("error").is_none(),"plugin menu command failed");
                menu_invoked=true;
                let raw_result=msg.get("result").cloned().unwrap_or(Value::Null);
                startup_result=menu::bind_result(menu_plan.context("missing reviewed UI plan")?,raw_result,&host_context)?;
                send_line_deadline(&write_tx,&json!({"jsonrpc":"2.0","id":"host-stop","method":"host.stop","params":{}}),deadline)?;
            } else if msg.get("id").and_then(Value::as_str) == Some("host-stop") {
                ensure!(initialized && (!matches!(menu_plan,Some(menu::WorkerPlan::Invoke{..})) || menu_invoked), "shutdown response before startup/menu completion");
                ensure!(msg.get("error").is_none(), "plugin shutdown failed");
                if let Some(prefs) = &mut preferences {
                    let value = msg
                        .pointer("/result/privatePrefs")
                        .context("worker omitted private preferences state")?;
                    if menu_plan.is_none() {prefs.commit(value)?;}
                }
                complete = true;
                break;
            } else {
                bail!("unexpected plugin RPC response")
            }
        }
        Ok(())
    })();
    child.stop();
    drop(write_tx);
    let _=input_writer.join();
    drop(rx);
    let _ = output.join();
    let diag = diagnostics.join().unwrap_or_default();
    let proposed_outputs=bridge.finish_run(process_result.is_ok() && complete);
    // Worker/process/pipe cleanup and native bridge finalization are finished.
    // Release explicitly before reporting completion; another concurrently
    // forking process may temporarily retain our CLOEXEC open-file description.
    // A release error returns Err below, so no proposals are published.
    let release_result=preferences.as_mut().map(preferences::PreferenceTxn::release).transpose();
    if let Err(e) = process_result {
        let context = if sandboxed {
            "OS sandbox or plugin execution failed (no trusted fallback)"
        } else {
            "explicitly trusted Node process failed"
        };
        return Err(e.context(format!(
            "{context}: {}",
            diag.chars().take(2048).collect::<String>()
        )));
    }
    let _=release_result?;
    Ok(RunReport {
        id: plugin.manifest.id.clone(),
        version: plugin.manifest.version.clone(),
        calls,
        sandboxed,
        startup_result,
        shutdown_complete: complete,
        proposed_outputs,
    })
}
fn send_line_deadline(
    tx:&mpsc::SyncSender<(Vec<u8>,mpsc::SyncSender<io::Result<()>>)>,
    v:&Value, deadline:Instant,
)->Result<()> {
    let mut data=serde_json::to_vec(v)?;
    ensure!(data.len()+1<=MAX_LINE,"host response exceeded RPC budget");
    data.push(b'\n');
    let remaining=deadline.saturating_duration_since(Instant::now());
    ensure!(!remaining.is_zero(),"plugin deadline exceeded");
    let (ack_tx,ack_rx)=mpsc::sync_channel(1);
    tx.try_send((data,ack_tx)).map_err(|_|anyhow!("plugin writer closed or stalled"))?;
    ack_rx.recv_timeout(remaining).map_err(|_|anyhow!("plugin write deadline exceeded or worker exited"))??;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    mod best_attachments { include!("tests/best_attachments.rs"); }
    mod child_collections { include!("tests/child_collections.rs"); }
    mod direct_children { include!("tests/direct_children.rs"); }
    mod exact_top_level { include!("tests/exact_top_level.rs"); }
    mod exact_parent { include!("tests/exact_parent.rs"); }
    mod exact_key { include!("tests/exact_key.rs"); }
    mod exact_uri { include!("tests/exact_uri.rs"); }
    mod membership_predicate { include!("tests/membership_predicate.rs"); }
    mod containing_items { include!("tests/containing_items.rs"); }
    mod exact_annotations { include!("tests/exact_annotations.rs"); }
    mod quick_copy { include!("tests/quick_copy.rs"); }
    mod collection_items { include!("tests/collection_items.rs"); }
    use zip::{write::SimpleFileOptions, ZipWriter};
    fn package(path: &Path, manifest: &str, entry: (&str, &str)) -> Result<()> {
        let mut zip = ZipWriter::new(File::create(path)?);
        zip.start_file("manifest.json", SimpleFileOptions::default())?;
        zip.write_all(manifest.as_bytes())?;
        zip.start_file(entry.0, SimpleFileOptions::default())?;
        zip.write_all(entry.1.as_bytes())?;
        zip.finish()?;
        Ok(())
    }
    #[test]
    fn install_roundtrip_and_traversal() {
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("demo.xpi");
        package(
            &xpi,
            include_str!("../examples/manifest.json"),
            ("bootstrap.ts", include_str!("../examples/bootstrap.ts")),
        )
        .unwrap();
        let plugin = registry.install_xpi(&xpi).unwrap();
        assert_eq!(plugin.manifest.id, "demo@lit.local");
        assert_eq!(registry.list().unwrap().len(), 1);
        assert!(registry.install_xpi(&xpi).is_err());
        fs::write(plugin.directory.join("bootstrap.ts"), "tampered").unwrap();
        assert!(registry.get("demo@lit.local", "1.0.0").is_err());
        let evil = d.path().join("evil.xpi");
        package(
            &evil,
            include_str!("../examples/manifest.json"),
            ("../outside.ts", "bad"),
        )
        .unwrap();
        assert!(registry.install_xpi(&evil).is_err());
        assert!(!d.path().join("outside.ts").exists());
    }
    #[test]
    fn inspected_digest_quota_review_and_extended_trust_denial() {
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("review.xpi");
        package(&xpi, include_str!("../examples/manifest.json"), ("bootstrap.ts", "function startup(){return 1}")).unwrap();
        let info = inspect_package(&xpi).unwrap();
        assert!(info.default_quota_fits);
        assert_eq!(info.manifest.id, "demo@lit.local");
        assert!(registry.list().unwrap().is_empty());
        let quota = PackageQuota { max_expanded: HARD_EXPANDED, max_member: HARD_ENTRY };
        assert!(registry.install_xpi_with_quota(&xpi, "wrong-hash", quota).is_err());
        assert!(registry.install_xpi_with_quota(&xpi, &info.sha256, PackageQuota {max_expanded:HARD_EXPANDED+1,max_member:HARD_ENTRY}).is_err());
        let plugin = registry.install_xpi_with_quota(&xpi, &info.sha256, quota).unwrap();
        assert_eq!(plugin.quota, quota);
        let lib = Library::open(d.path().join("library")).unwrap();
        let mut bridge = LibraryBridge::readonly(lib.root()).unwrap();
        let opts=RunOptions {policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        assert!(registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut bridge,&opts).unwrap_err().to_string().contains("strict OS sandbox"));
    }

    #[test]
    fn scoped_constructor_alias_collision_and_private_manifest_absence_owned_node(){
        let node=find_node(Path::new("node")).expect("owned Node fixture needs actual Node");
        let d=tempfile::tempdir().unwrap();let root=d.path().join("library");
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let mut lib=Library::open(&root).unwrap();
        // Independently generated SHA-256 40-bit truncated key collision
        // among canonical synthetic UUIDs; two genuine native units.
        let allowed="00000000-0000-4000-8000-00000000cad3";
        let private="00000000-0000-4000-8000-00000017192e";
        let key=compat::key_alias(&format!("item:{allowed}"));
        assert_eq!(key,compat::key_alias(&format!("item:{private}")));
        lib.create_with_metadata_and_id("Allowed scoped fixture",litshop_core::Metadata::default(),allowed).unwrap();
        lib.create_with_metadata_and_id("Private scoped fixture",litshop_core::Metadata::default(),private).unwrap();
        lib.add_note(allowed,"Owned scoped note").unwrap();let note=lib.load(allowed).unwrap().notes[0].id.clone();
        let mut all=LibraryBridge::readonly(&root).unwrap();
        assert!(all.invoke("items.get",json!({"id":key})).is_err(),"whole-library alias ambiguity must deny");
        let mut narrowed=all.with_read_scope(vec![allowed.into()]).unwrap();
        let projected=narrowed.invoke("items.get",json!({"id":key})).unwrap();
        assert_eq!(projected["nativeID"],allowed,"legacy narrowing must remove private colliding alias");
        drop(narrowed);drop(lib);
        let db=root.join("library.sqlite");assert!(db.is_file());fs::remove_file(&db).unwrap();
        let private_original=root.join("units").join(private);let withheld=d.path().join("withheld-private");
        fs::rename(&private_original,&withheld).unwrap();
        let mut bridge=LibraryBridge::readonly_scoped(&root,vec![allowed.into()]).unwrap()
            .with_selection(vec![allowed.into(),private.into()],None).unwrap();
        let xpi=d.path().join("scope-alias.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Owned scoped identity collision fixture","version":"1.0","applications":{"zotero":{"id":"scope-alias@lit.local"}}}"#;
        let source=r#"
        async function startup(){
            const selected=Zotero.getActiveZoteroPane().getSelectedItems();
            if(selected.length!==1||selected[0].nativeID!=='__ALLOWED__')throw Error('scope selection');
            const got=await Zotero.Items.getAsync('__KEY__');
            if(got.nativeID!=='__ALLOWED__')throw Error('private collision suppressed alias');
            const matches=await Zotero.Items.search('scoped fixture');
            if(matches.length!==1||matches[0].nativeID!==got.nativeID)throw Error('private or missing projection scope');
            const child=await Zotero.Items.getAsync(got.getNotes()[0]);
            if(child.getNote()!=='Owned scoped note')throw Error('child lookup');
            let denied=false;try{await Zotero.Items.getAsync('__PRIVATE__');}catch(e){denied=true;}
            if(!denied)throw Error('private identity succeeded');
            return {found:got.nativeID,note:child.nativeID,count:matches.length};
        }
        function shutdown(){}
        "#.replace("__ALLOWED__",allowed).replace("__PRIVATE__",private).replace("__KEY__",&key);
        package(&xpi,manifest,("bootstrap.js",&source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let out=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
        assert_eq!(out,json!({"found":allowed,"note":note,"count":1}));
        assert!(!db.exists(),"scoped discovery rehydrated private library index");
        fs::rename(withheld,private_original).unwrap();
    }

    #[test]
    fn owned_node_typed_citation_fields_preserve_clear_and_source_aliases(){
        use litshop_citations::{BibliographicField,apply_bibliographic_field_overrides,bibliographic_field_value};
        let node=find_node(Path::new("node")).expect("owned Node fixture needs actual Node");
        let d=tempfile::tempdir().unwrap();let root=d.path().join("library");
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let mut lib=Library::open(&root).unwrap();
        let mut metadata=litshop_core::Metadata::default();metadata.item_type=Some("journalArticle".into());
        metadata.extra.insert("pages".into(),"LegacyPageAliasNeedle".into());
        let source_csl=json!({"type":"article-journal","page":"RawPageSourceNeedle","volume":"17"}).to_string();
        metadata.extra.insert("csl_json".into(),source_csl.clone());
        apply_bibliographic_field_overrides(&mut metadata,&std::collections::BTreeMap::from([(BibliographicField::Page,None)])).unwrap();
        let id=lib.create_with_metadata("Canonical citation fixture",metadata).unwrap();
        let xpi=d.path().join("native-citation-fields.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Owned typed citation fixture","version":"1.0","applications":{"zotero":{"id":"typed-citation@lit.local"}}}"#;
        let source=r#"
        async function exportBib(item){
            const t=new Zotero.Translate.Export();t.setItems([item]);t.setTranslator('lit-bibtex');await t.translate();return t.string;
        }
        async function startup(){
            const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
            if(item.getField('pages')!==''||item.getField('volume')!=='17')throw Error('native clear/effective source not respected');
            for(const needle of ['LegacyPageAliasNeedle','RawPageSourceNeedle']){
                if((await Zotero.Items.search(needle)).length)throw Error('cleared raw alias searchable');
                const s=new Zotero.Search();s.libraryID=1;s.addCondition('pages','contains',needle);
                if((await s.search()).length)throw Error('typed search resurrected cleared alias');
            }
            const before=await exportBib(item);
            if(before.includes('PageAliasNeedle')||before.includes('PageSourceNeedle'))throw Error('stale export pages');
            item.setField('pages','101–105');await item.saveTx();
            if(item.getField('pages')!=='101–105'||!(await exportBib(item)).includes('101'))throw Error('typed canonical pages update');
            item.setField('pages','');await item.saveTx();
            if(item.getField('pages')!==''||(await exportBib(item)).includes('101'))throw Error('typed canonical explicit clear');
            return {cleared:true,volume:item.getField('volume')};
        }
        function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut bridge=LibraryBridge::with_writer_scoped(&mut lib,vec![id.clone()]).unwrap()
            .with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone()],None).unwrap();
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into(),CITATION_EXPORT.into()]),..Default::default()};
        let out=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
        assert_eq!(out,json!({"cleared":true,"volume":"17"}));drop(bridge);
        let m=lib.load(&id).unwrap();
        assert!(bibliographic_field_value(&m,BibliographicField::Page).is_none());
        assert!(!m.metadata.extra.contains_key("page"));
        assert_eq!(m.metadata.extra["pages"],"LegacyPageAliasNeedle");
        assert_eq!(m.metadata.extra["csl_json"],source_csl);
        assert!(m.metadata.extra["lit_citation_field_overrides_v1"].contains("page"));
    }

    #[test]
    fn owned_node_public_schema_type_alias_role_and_provenance(){
        let node=find_node(Path::new("node")).expect("actual owned Node fixture");
        let td=tempfile::tempdir().unwrap();let root=td.path().join("library");
        let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let mut lib=Library::open(&root).unwrap();
        let mut meta=Metadata::default();meta.item_type=Some("case".into());meta.date=Some("2024-01-02".into());
        meta.creators=vec!["Native author".into()];
        meta.extra.insert("caseName".into(),"Old raw case source".into());
        meta.extra.insert("dateDecided".into(),"Old raw date source".into());
        meta.extra.insert("zotero_source".into(),"owned-source-provenance".into());
        meta.extra.insert("zotero_base_type".into(),"case".into());
        meta.extra.insert("zotero_base_fields".into(),json!({"title":"caseName","date":"dateDecided","volume":"reporterVolume","pages":"firstPage"}).to_string());
        let id=lib.create_with_metadata("Native case title",meta).unwrap();
        let revision=lib.load(&id).unwrap().revision;
        let xpi=td.path().join("schema.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Owned exact public schema fixture","version":"1.0","applications":{"zotero":{"id":"public-schema@lit.local"}}}"#;
        let source=r#"
        async function startup(){
            const [item]=Zotero.getActiveZoteroPane().getSelectedItems();
            const F=Zotero.ItemFields,T=Zotero.ItemTypes,C=Zotero.CreatorTypes;const kind=T.getID('case');
            if(!F.isValidForType(F.getID('caseName'),kind)||F.isValidForType(F.getID('title'),kind)||F.isValidForType(F.getID('ISBN'),kind))throw Error('exact actual type fields');
            if(F.getFieldIDFromTypeAndBase(kind,F.getID('title'))!==F.getID('caseName')||F.getBaseIDFromTypeAndField(kind,F.getID('caseName'))!==F.getID('title'))throw Error('base alias IDs');
            if(!C.isValidForItemType(C.getID('counsel'),kind)||C.isValidForItemType(C.getID('director'),kind)||!C.getTypesForItemType(kind).some(c=>c.name==='counsel'))throw Error('exact creator roles');
            if(item.getField('caseName')!=='Native case title'||item.getField('title',false,true)!=='Native case title'||item.getField('dateDecided')!=='2024-01-02')throw Error('canonical alias authority');
            if(!item.getUsedFields(true).includes('caseName')||item.getUsedFields(true).includes('title'))throw Error('used actual schema fields');
            const api=item.toAPIJSON();
            if(api.caseName!=='Native case title'||api.title!==undefined||api.dateDecided!=='2024-01-02')throw Error('official field projection');
            for(const invalid of [
                ()=>item.setField('ISBN','9780306406157'),
                ()=>item.setCreators([{firstName:'X',lastName:'Y',creatorType:'director'}]),
                ()=>item.setType('madeUpType'),
                ()=>new Zotero.Item('madeUpType'),
                ()=>item.fromJSON({...api,title:'duplicate alias',caseName:'duplicate'}),
                ()=>item.fromJSON({...api,ISBN:'9780306406157'}),
                ()=>Zotero.Utilities.itemFromCSLJSON(item,{type:'document',title:'Partial conversion',volume:'invalid document volume'})
            ]){
                let denied=false;try{invalid();}catch(e){denied=true;}
                if(!denied||item.getField('caseName')!=='Native case title'||item.itemType!=='case')throw Error('invalid schema mutation not atomic');
            }
            item.setField('caseName','Updated case title');
            item.setField('dateDecided','2025-03-04');
            item.setField('reporterVolume','123');
            item.setField('firstPage','17');
            item.setCreators([{firstName:'Ada',lastName:'Lovelace',creatorType:'counsel'}]);
            await item.saveTx();
            const after=item.toAPIJSON();
            if(after.caseName!=='Updated case title'||after.dateDecided!=='2025-03-04'||after.reporterVolume!=='123'||after.firstPage!=='17'||after.title!==undefined||after.volume!==undefined)throw Error('mapped write receipt');
            item.setType('computerProgram');
            let denied=false;try{await item.saveTx();}catch(e){denied=true;}
            if(!denied)throw Error('invalid retained role conversion accepted');
            item.setCreators([{firstName:'Ada',lastName:'Lovelace',creatorType:'programmer'}]);
            item.setField('company','Owned publisher');
            await item.saveTx();
            const converted=item.toAPIJSON();
            if(converted.itemType!=='computerProgram'||converted.company!=='Owned publisher'||converted.caseName!==undefined||converted.reporterVolume!==undefined||converted.creators[0].creatorType!=='programmer')throw Error('explicit valid type conversion');
            return {converted,revision:item.version,schemaFields:F.getItemTypeFields(kind).length};
        } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();let p=registry.install_xpi(&xpi).unwrap();
        let mut bridge=LibraryBridge::with_writer_scoped(&mut lib,vec![id.clone()]).unwrap()
            .with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone()],None).unwrap();
        for bad in [json!({"ISBN":"9780306406157"}),json!({"creators":[{"creatorType":"director","firstName":"X","lastName":"Y"}]}),json!({"itemType":"madeUpType"}),json!({"reporterVolume":"7","volume":"8"})]{
            assert!(bridge.invoke("items.updateMetadata",json!({"id":id,"revision":revision,"metadata":bad})).is_err());
        }
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into()]),..Default::default()};
        let result=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;drop(bridge);
        assert_eq!(result["revision"],revision+2);
        let m=lib.load(&id).unwrap();assert_eq!(m.revision,revision+2);
        assert_eq!(m.title,"Updated case title");assert_eq!(m.metadata.date.as_deref(),Some("2025-03-04"));
        assert_eq!(m.metadata.item_type.as_deref(),Some("computerProgram"));
        assert_eq!(m.metadata.extra["caseName"],"Old raw case source");
        assert_eq!(m.metadata.extra["dateDecided"],"Old raw date source");
        assert_eq!(m.metadata.extra["zotero_source"],"owned-source-provenance");
        assert_eq!(m.metadata.extra["volume"],"123");assert_eq!(m.metadata.extra["page"],"17");
        assert_eq!(m.metadata.extra["publisher"],"Owned publisher");
    }

    #[test]
    fn owned_rich_scoped_native_citation_export_all_formats() -> Result<()> {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let mut md=Metadata{item_type:Some("journalArticle".into()),date:Some("2025-03-14".into()),publication:Some("Owned Journal".into()),creators:vec!["Ada Lovelace".into(),"Editorial Group".into(),"Grace Hopper".into()],url:Some("https://example.invalid/paper?access_token=HIDDEN_URL".into()),..Default::default()};
        md.extra.insert("lit.compat.creators.v1".into(),json!([
            {"firstName":"Ada","lastName":"Lovelace","creatorType":"author","fieldMode":0},
            {"lastName":"Editorial Group","creatorType":"editor","fieldMode":1},
            {"firstName":"Grace","lastName":"Hopper","creatorType":"translator","fieldMode":0}
        ]).to_string());
        md.extra.insert("csl_json".into(),json!({"original-title":"HIDDEN_RAW_TITLE","archive_location":"/private/HIDDEN_PATH","URL":"https://example.invalid/?token=HIDDEN_SOURCE","editor":[{"literal":"HIDDEN_SOURCE_EDITOR"}]}).to_string());
        md.extra.insert("ISSN".into(),"1234-5678".into());
        md.extra.insert("pages".into(),"HIDDEN_OLD_PAGES".into());
        md.extra.insert("citationKey".into(),"Owned2025".into());
        litshop_citations::apply_bibliographic_field_overrides(&mut md,&std::collections::BTreeMap::from([(litshop_citations::BibliographicField::Page,None)]))?;
        let journal=lib.create_with_metadata("Owned, journal",md)?;
        let book=lib.create_with_metadata("=Owned Book",Metadata{item_type:Some("book".into()),date:Some("2024-02".into()),extra:std::collections::BTreeMap::from([("edition".into(),"2".into()),("publisher".into(),"Owned Press".into()),("place".into(),"Paris".into())]),..Default::default()})?;
        let report=lib.create_with_metadata("Owned report",Metadata{item_type:Some("report".into()),extra:std::collections::BTreeMap::from([("publisher".into(),"Owned Institute".into()),("place".into(),"London".into())]),..Default::default()})?;
        let private=lib.create("HIDDEN_PRIVATE")?;
        let duplicate=lib.create_with_metadata("Duplicate",Metadata{extra:std::collections::BTreeMap::from([("citationKey".into(),"Owned2025".into())]),..Default::default()})?;
        let registry=PluginRegistry::open(lib.root().join("device/plugins"))?;
        let xpi=td.path().join("rich-export.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Owned rich export","version":"1","lit_plugin":{"id":"rich-export@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read","citation:export"]}}"#;
        let script=r#"
        async function startup(){
          const items=Zotero.getActiveZoteroPane().getSelectedItems();
          const out:Record<string,string>={};
          for(const id of ['lit-csl-json','lit-bibtex','lit-ris','lit-csv']){
            const exporter=new Zotero.Translate.Export();exporter.setItems(items);exporter.setTranslator(id);
            await exporter.translate();out[id]=exporter.string;
          }
          return out;
        }
        function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.ts",script))?;
        let p=registry.install_xpi(&xpi)?;
        let ids=vec![journal.clone(),book.clone(),report.clone()];
        let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![journal.clone(),book.clone(),report.clone(),duplicate.clone()])?.with_selection(ids.clone(),None)?;
        assert!(bridge.invoke("citation.export",json!({"ids":[journal,private],"format":"bibtex"})).is_err());
        assert!(bridge.invoke("citation.export",json!({"ids":[journal,journal],"format":"csl-json"})).is_err());
        assert!(bridge.invoke("citation.export",json!({"ids":[journal,duplicate],"format":"ris"})).is_err());
        let opts=RunOptions{node:find_node(Path::new("node"))?,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),CITATION_EXPORT.into()]),..Default::default()};
        let result=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts)?.startup_result;
        let csl:Vec<Value>=serde_json::from_str(result["lit-csl-json"].as_str().context("missing CSL output")?)?;
        assert_eq!(csl[0]["id"],"Owned2025");assert_eq!(csl[0]["issued"]["date-parts"],json!([[2025,3,14]]));
        assert_eq!(csl[0]["editor"][0]["literal"],"Editorial Group");
        assert_eq!(csl[0]["translator"][0]["family"],"Hopper");
        assert_eq!(csl[0]["ISSN"],"1234-5678");assert!(csl[0].get("page").is_none());
        assert_eq!(csl[1]["edition"],"2");assert_eq!(csl[1]["publisher-place"],"Paris");
        assert_eq!(csl[2]["publisher"],"Owned Institute");
        for key in ["lit-csl-json","lit-ris","lit-bibtex","lit-csv"]{
            let text=result[key].as_str().unwrap();
            assert!(!text.contains("HIDDEN_"),"hidden material in {key}");
            assert!(text.contains("Owned Institute")&&text.contains("Editorial Group"));
        }
        assert!(result["lit-bibtex"].as_str().unwrap().contains("institution = {Owned Institute}"));
        assert!(result["lit-bibtex"].as_str().unwrap().contains("date = {2025-03-14}"));
        assert!(result["lit-ris"].as_str().unwrap().contains("ED  - Editorial Group"));
        assert!(result["lit-csv"].as_str().unwrap().contains("\"'=Owned Book\""));
        // Existing native shared renderer is the same exact eligible DTO
        // formatter (not a second shallow renderer).
        for (key,format) in [("lit-csl-json",litshop_citations::BibliographyFormat::CslJson),("lit-ris",litshop_citations::BibliographyFormat::Ris),("lit-bibtex",litshop_citations::BibliographyFormat::BibTex),("lit-csv",litshop_citations::BibliographyFormat::Csv)]{
            assert_eq!(result[key].as_str().unwrap(),litshop_citations::export_projected_bibliography(&csl,format,384*1024)?);
        }
        assert!(litshop_citations::export_projected_bibliography(&csl,litshop_citations::BibliographyFormat::Csv,10).is_err());
        // Authorization of a whole batch is completed before reading the first
        // record. Corrupt owned selected manifest after alias scope construction.
        let dir=lib.unit_path(&journal)?;
        let pack=dir.join("unit.meta");
        if pack.is_file(){fs::write(&pack,b"damaged owned fixture")?;}else{fs::write(dir.join("unit.json"),b"damaged owned fixture")?;}
        let denied=bridge.invoke("citation.export",json!({"ids":[journal,private],"format":"bibtex"})).unwrap_err();
        assert!(format!("{denied:#}").contains("known parent identity"));
        Ok(())
    }

    #[test]
    fn reviewed_authority_binds_same_version_payload_and_requires_strict_policy(){
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("review.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Owned native review fixture","version":"1.0","applications":{"zotero":{"id":"reviewed@lit.local"}}}"#;
        package(&xpi,manifest,("bootstrap.js","function startup(){return 'first';}")).unwrap();
        let first=registry.install_xpi(&xpi).unwrap();let digest=first.authority_sha256();
        assert_eq!(digest.len(),64);
        let lib=Library::open(td.path().join("library")).unwrap();
        let mut bridge=LibraryBridge::readonly_scoped(lib.root(),vec![]).unwrap();
        let strict=RunOptions::default();
        assert!(registry.run_reviewed(&first.manifest.id,&first.manifest.version,&"0".repeat(64),&mut bridge,&strict).unwrap_err().to_string().contains("authority changed"));
        registry.uninstall(&first.manifest.id,&first.manifest.version).unwrap();
        std::fs::remove_file(&xpi).unwrap();
        package(&xpi,manifest,("bootstrap.js","function startup(){return 'replaced';}")).unwrap();
        let second=registry.install_xpi(&xpi).unwrap();
        assert_ne!(digest,second.authority_sha256());
        assert!(registry.run_reviewed(&second.manifest.id,&second.manifest.version,&digest,&mut bridge,&strict).unwrap_err().to_string().contains("authority changed"));
        let trusted=RunOptions{policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        assert!(registry.run_reviewed(&second.manifest.id,&second.manifest.version,&second.authority_sha256(),&mut bridge,&trusted).unwrap_err().to_string().contains("strict OS isolation"));
    }

    #[test]
    fn native_citation_key_and_export_with_scope_permissions() {
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("citations.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native citation fixture","version":"1.0","applications":{"zotero":{"id":"citation-fixture@lit.local"}}}"#;
        let source=r#"
            async function startup(){
              const [item]=Zotero.getActiveZoteroPane().getSelectedItems();
              const before=item.getField('citationKey');if(!before.startsWith('lit-')&&before!=='Research2026')throw Error('missing default citation key');
              let saved=false;try{item.setField('citationKey','Research2026');item.setCreators([{firstName:'Ada',lastName:'Lovelace',creatorType:'author'}]);await item.saveTx();saved=true;}catch(e){}
              const t=new Zotero.Translate.Export();t.setItems([item]);t.setTranslator('lit-bibtex');let output=null;
              try{await t.translate();output=t.string;}catch(e){}
              const c=new Zotero.Translate.Export();c.setItems([item]);c.setTranslator('lit-csl-json');let csl=null;
              try{await c.translate();csl=JSON.parse(c.string);}catch(e){}
              let denied=false;try{t.setLocation('/tmp/blocked');}catch(e){denied=true;}
              return {before,saved,output,csl,denied};
            } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(d.path().join("library")).unwrap();
        let id=lib.create("Cite & test").unwrap();
        let private=lib.create("Unapproved private record").unwrap();
        let mut opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        {
            let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone()],None).unwrap();
            let r=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
            assert_eq!(r["saved"],false);assert!(r["output"].is_null());assert_eq!(r["denied"],true);
            assert!(bridge.invoke("citation.export",json!({"ids":[private],"format":"bibtex"})).is_err());
        }
        opts.permissions.extend([WRITE.into(),CITATION_EXPORT.into()]);
        {
            let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone()],None).unwrap();
            let r=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
            assert_eq!(r["saved"],true);
            assert!(r["output"].as_str().unwrap().contains("@misc{Research2026,"));
            assert!(r["output"].as_str().unwrap().contains(r"Cite \& test"));
            assert_eq!(r["csl"][0]["id"],"Research2026");
            assert_eq!(r["csl"][0]["author"][0]["family"],"Lovelace");
        }
        assert_eq!(lib.load(&id).unwrap().metadata.extra["citationKey"],"Research2026");
    }

    #[test]
    fn native_reader_note_tab_snapshot_and_events_without_scope_widening() {
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("ui.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native UI fixture","version":"1.0","applications":{"zotero":{"id":"ui-fixture@lit.local"}}}"#;
        let source=r#"
            let seen=[];
            async function startup(data){
              const r=Zotero.Reader.getByTabID('reader-1'), n=Zotero.Notes.getByTabID('note-1');
              if(Zotero.Notes.getByTabID('private-1')||Zotero_Tabs.getTab('private-1'))throw Error('private tab leaked');
              let blocked=false;try{Zotero.Reader.registerEventListener('renderToolbar',()=>{},data.id);}catch(e){blocked=true;}
              if(!r||!n)return {visible:false,blocked};
              if(Zotero_Tabs.selectedID!=='reader-1'||r.page!==2)throw Error('bad native tab state');
              Zotero.Reader.registerEventListener('readerStateChanged', e=>{if(e.reader.tabID!=='reader-1'||e.action!=='change')throw Error('bad event');seen.push('reader');},data.id);
              Zotero.Notifier.registerObserver({notify(action,type,ids){if(type==='tab'){seen.push(ids[0]+':'+action);}}},['tab']);
              return {visible:true,blocked,note:(await n.getNoteItem()).getNote()};
            }
            function shutdown(){if(seen.length&&seen.join(',')!=='reader,reader-1:modify,note-1:select')throw Error('bad native event delivery');}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(d.path().join("library")).unwrap();
        let id=lib.create("Allowed").unwrap();let private=lib.create("Private").unwrap();
        let pdf=d.path().join("sample.pdf");fs::write(&pdf,b"%PDF-1.4 fixture").unwrap();
        lib.add_attachment(&id,&pdf).unwrap();lib.add_note(&id,"Permitted text").unwrap();lib.add_note(&private,"Private text").unwrap();
        let m=lib.load(&id).unwrap();
        let tabs=vec![
            PluginUiTab{id:"reader-1".into(),unit_id:id.clone(),target:PluginUiTarget::Reader{attachment_id:m.attachments[0].id.clone(),version:m.attachments[0].version,page:2}},
            PluginUiTab{id:"note-1".into(),unit_id:id.clone(),target:PluginUiTarget::Note{note_id:m.notes[0].id.clone()}},
            PluginUiTab{id:"private-1".into(),unit_id:private.clone(),target:PluginUiTarget::Note{note_id:lib.load(&private).unwrap().notes[0].id.clone()}},
        ];
        let events=vec![
            PluginUiEvent{tab_id:"reader-1".into(),action:PluginUiAction::Change},
            PluginUiEvent{tab_id:"private-1".into(),action:PluginUiAction::Select},
            PluginUiEvent{tab_id:"note-1".into(),action:PluginUiAction::Select},
        ];
        let mut bridge=LibraryBridge::readonly(lib.root()).unwrap().with_read_scope(vec![id]).unwrap().with_ui_tabs(tabs,Some("reader-1".into()),events).unwrap();
        let mut opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let r=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(r.startup_result["visible"],false);assert_eq!(r.startup_result["blocked"],true);
        opts.permissions.insert(UI_CONTEXT.into());
        let r=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(r.startup_result["startup"]["visible"],true);
        assert_eq!(r.startup_result["startup"]["note"],"Permitted text");
        assert_eq!(r.startup_result["uiNotified"],3);
    }

    #[test]
    fn managed_attachment_resource_api_revokes_removed_source_during_worker(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("attachment-capability.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native attachment capability fixture","version":"1.0","applications":{"zotero":{"id":"native-attachment-capability@lit.local"}}}"#;
        let source=r#"
        async function startup(){
           const parent=Zotero.getActiveZoteroPane().getSelectedItems()[0];
           const attachments=parent.getAttachments().map(id=>Zotero.Items.get(id));
           const granted=attachments.find(a=>a.getFilename()==='granted.txt');
           const ungranted=attachments.find(a=>a.getFilename()==='other.txt');
           if(!granted.isFileAttachment()||granted.isPDFAttachment()||granted.attachmentFilename!=='granted.txt'||ungranted.getFilePath()!==false||await ungranted.fileExists())throw Error('scoped attachment metadata or implicit grant');
           const uri=await granted.getFilePathAsync();
           if(!uri||!uri.startsWith('lit-resource://')||await Zotero.File.getContentsAsync(uri)!=='Explicit snapshot text')throw Error('explicit resource access failed');
           // Native caller deletes the attachment before the next live check.
           if(await granted.fileExists()||await granted.getFilePathAsync()!==false)throw Error('removed attachment retained live grant');
           let denied=false;try{await Zotero.File.getContentsAsync(uri);}catch(e){denied=true;}
           if(!denied)throw Error('stale grant bytes leaked');
           return {metadata:granted.attachmentFilename,revoked:true};
        } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let installed=registry.install_xpi(&xpi).unwrap();
        let mut library=Library::open(td.path().join("library")).unwrap();
        let id=library.create("Scoped attachment parent").unwrap();
        let file=td.path().join("granted.txt");fs::write(&file,"Explicit snapshot text").unwrap();
        let other=td.path().join("other.txt");fs::write(&other,"Never granted").unwrap();
        library.add_attachment(&id,&file).unwrap();library.add_attachment(&id,&other).unwrap();
        let m=library.load(&id).unwrap();
        let attachment=m.attachments.iter().find(|a|a.file_name=="granted.txt").unwrap().id.clone();
        let mut bridge=LibraryBridge::readonly(library.root()).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_selection(vec![id.clone()],None).unwrap();
        bridge.grant_resource(ResourceGrant{id:"owned-attachment".into(),name:"granted.txt".into(),mime:"text/plain".into(),bytes:b"Explicit snapshot text".to_vec(),attachment:Some((id.clone(),attachment.clone()))}).unwrap();
        struct Remove<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,attachment:String,checks:usize}
        impl Bridge for Remove<'_>{
            fn bootstrap_context(&mut self,perms:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(perms)}
            fn invoke(&mut self,method:&str,params:Value)->Result<Value>{
                if method=="resources.available"{
                    self.checks+=1;
                    if self.checks==2{self.writer.remove_attachment(&self.id,&self.attachment,false)?;}
                }
                self.inner.invoke(method,params)
            }
        }
        let mut bridge=Remove{inner:bridge,writer:&mut library,id:id.clone(),attachment:attachment.clone(),checks:0};
        let options=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),RESOURCE.into()]),..Default::default()};
        let result=registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&options).unwrap();
        assert_eq!(result.startup_result,json!({"metadata":"granted.txt","revoked":true}));
        assert_eq!(bridge.checks,3);
        let context=bridge.inner.bootstrap_context(&options.permissions).unwrap();
        assert_eq!(context["resources"],json!([]));
        drop(bridge);
        assert!(!library.load(&id).unwrap().attachments.iter().any(|a|a.id==attachment));
    }

    #[test]
    fn legacy_bibliographic_api_json_roundtrip_preserves_hidden_relations(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("api-json.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native API JSON fixture","version":"1.0","applications":{"zotero":{"id":"native-api-json@lit.local"}}}"#;
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let related=lib.create("Visible related").unwrap();
        let hidden=lib.create("Private unrelated visibility").unwrap();
        let col=lib.create_collection(lib.organization().unwrap().revision,"API scope",None).unwrap();
        let mut meta=Metadata::default();
        meta.item_type=Some("journalArticle".into());meta.tags=vec!["old tag".into()];
        meta.extra.insert("shortTitle".into(),"Removed optional field".into());
        meta.extra.insert("lit.compat.relations.v1".into(),json!({"dc:relation":[format!("lit://items/{related}"),format!("lit://items/{hidden}")],"legacy:opaque":["https://example.invalid/provenance"]}).to_string());
        let id=lib.create_with_metadata("Original title",meta).unwrap();
        lib.set_collection_membership(&id,lib.load(&id).unwrap().revision,&col,true).unwrap();
        let initial_revision=lib.load(&id).unwrap().revision;
        let source=r#"
        async function startup(){
          const [item,related]=Zotero.getActiveZoteroPane().getSelectedItems();
          if(typeof item.id!=='number'||!item.key||!related.key)throw Error('legacy fixture identity');
          const hidden='__PRIVATE_ID__';
          const api=item.toJSON();
          if(api.key!==item.key||api.version!==item.version||api.itemType!=='journalArticle'||api.title!=='Original title'||api.nativeID!==undefined||api.revision!==undefined||api.shortTitle!=='Removed optional field')throw Error('API JSON shape');
          if(api.collections.length!==1||api.collections[0].length!==8||api.tags[0].tag!=='old tag'||api.tags[0].type!==undefined||api.relations['dc:relation'].length!==1||api.relations['dc:relation'][0]!=='lit://items/'+related.nativeID||JSON.stringify(api).includes(hidden))throw Error('API JSON scope projection');
          const detached=item.toNativeJSON();detached.tags[0].tag='modified detached';
          const separate=item.toJSON();separate.tags[0].tag='modified detached API';
          if(item.getTags()[0].tag!=='old tag')throw Error('snapshot alias mutated cached item');
          const change={...api,title:'Converted bibliography',creators:[{creatorType:'author',firstName:'Ada',lastName:'Lovelace'},{creatorType:'editor',name:'Native research group'}],tags:[{tag:'checked',type:1}],relations:{'dc:relation':[]}};
          delete change.shortTitle;
          // Imported opaque predicate is intentionally outside typed writes.
          const oldVersion=item.version;
          for(const bad of [
             {...change,version:oldVersion+1},
             {...change,key:'ZZZZZZZZ'},
             {...change,path:'/native/path'},
             new Date(),
             Object.create({title:'Non-JSON inherited title'}),
             {...change,creators:[{creatorType:'author',fieldMode:1,firstName:'Conflicting',lastName:'Literal'}]},

             {...change,collections:['ZZZZZZZZ']},
             {...change,relations:{'dc:relation':['lit://items/'+hidden]}},
          ]){
            let denied=false;try{item.fromJSON(bad,{strict:true});}catch(e){denied=true;}
            if(!denied||item.version!==oldVersion||item.getField('title')!=='Original title'||item.getTags()[0].tag!=='old tag')throw Error('invalid JSON partially mutated draft');
          }
          const draft=new Zotero.Item('document');
          draft.fromJSON({...change,title:'Independent imported draft'},{strict:true});
          if(draft.key!==undefined||draft.nativeID!==undefined||draft.version!==0||draft.getField('title')!=='Independent imported draft')throw Error('source identity adopted into draft');
          item.fromJSON(change,{strict:true});
          if(item.version!==oldVersion||item.getField('title')!=='Converted bibliography'||item.getField('shortTitle')!==''||item.getCreatorJSON(1).fieldMode!==1)throw Error('local prepared replacement');
          await item.saveTx();
          const updated=item.toJSON();
          if(item.version!==oldVersion+1||updated.shortTitle!==undefined||updated.creators[1].name!=='Native research group'||updated.tags[0].type!==1||JSON.stringify(updated).includes(hidden))throw Error('committed API JSON');
          let patchDenied=false;try{item.toJSON({mode:'patch'});}catch(e){patchDenied=true;}if(!patchDenied)throw Error('fake remote patch export');
          return updated;
        } function shutdown(){}
        "#.replace("__PRIVATE_ID__",&hidden);
        package(&xpi,manifest,("bootstrap.js",&source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![id.clone(),related.clone()]).unwrap().with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone(),related.clone()],None).unwrap();
        // Even a direct typed native call cannot create a relation to a guessed
        // private item. This must fail before consuming the expected revision.
        assert!(bridge.invoke("items.updateMetadata",json!({"id":id,"revision":initial_revision,"metadata":{"relations":{"dc:relation":[format!("lit://items/{hidden}")]}}})).is_err());
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into()]),..Default::default()};
        let result=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
        drop(bridge);
        let m=lib.load(&id).unwrap();
        assert_eq!(m.revision,initial_revision+1);assert_eq!(m.title,"Converted bibliography");
        assert!(!m.metadata.extra.contains_key("shortTitle"));
        let relations:Value=serde_json::from_str(&m.metadata.extra["lit.compat.relations.v1"]).unwrap();
        assert_eq!(relations["dc:relation"],json!([format!("lit://items/{hidden}")]));
        assert_eq!(relations["legacy:opaque"],json!(["https://example.invalid/provenance"]));
        assert!(!result.to_string().contains(&hidden));
        assert_eq!(lib.load(&hidden).unwrap().title,"Private unrelated visibility");
        assert_eq!(lib.load(&related).unwrap().title,"Visible related");
        assert_eq!(m.metadata.tags,vec!["checked"]);
    }

    #[test]
    fn native_cache_reload_replaces_removed_field_and_protects_dirty_revision(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let d=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("cache-refresh.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native refresh fixture","version":"1.0","applications":{"zotero":{"id":"native-cache-refresh@lit.local"}}}"#;
        let source=r#"
        async function startup(){
          const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
          if(item.getField('shortTitle')!=='Old optional value')throw Error('initial field missing');
          const initial=item.version;
          await Zotero.Items.reload([item.id],['itemData'],true);
          if(item.getField('shortTitle')!==''||item.version<=initial||Zotero.Items.get(item.id)!==item)throw Error('stale removed field/cache identity');
          item.setField('title','Unsaved local draft');
          const dirtyRevision=item.version;
          await Zotero.Items.getAsync(item.id);
          if(item.getField('title')!=='Unsaved local draft'||item.version!==dirtyRevision)throw Error('dirty revision advanced without conflict review');
          let rejected=false;try{await Zotero.Items.reload(item.id,['itemData'],true);}catch(e){rejected=true;}
          if(!rejected||item.getField('title')!=='Unsaved local draft'||item.version!==dirtyRevision)throw Error('partial dirty reload discarded/advanced draft');
          await item.reload(null,true);
          if(item.getField('title')!=='Original title'||item.getField('shortTitle')!=='External replacement'||item.version<=dirtyRevision||Zotero.Items.get(item.id)!==item)throw Error('explicit full reload did not replace draft');
          return {version:item.version,title:item.getField('title'),shortTitle:item.getField('shortTitle')};
        } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(d.path().join("library")).unwrap();
        let mut metadata=Metadata::default();metadata.extra.insert("shortTitle".into(),"Old optional value".into());
        let id=lib.create_with_metadata("Original title",metadata).unwrap();
        let inner=LibraryBridge::readonly(lib.root()).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_selection(vec![id.clone()],None).unwrap();
        struct ExternalEdit<'a>{inner:LibraryBridge<'a>,writer:&'a mut Library,id:String,reads:usize}
        impl Bridge for ExternalEdit<'_>{
            fn bootstrap_context(&mut self,permissions:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(permissions)}
            fn invoke(&mut self,method:&str,params:Value)->Result<Value>{
                if method=="items.get"{
                    self.reads+=1;
                    if self.reads<=2{
                        let mut meta=self.writer.load(&self.id)?.metadata;
                        if self.reads==1{meta.extra.remove("shortTitle");}
                        else{meta.extra.insert("shortTitle".into(),"External replacement".into());}
                        self.writer.set_metadata(&self.id,meta)?;
                    }
                }
                self.inner.invoke(method,params)
            }
        }
        let mut bridge=ExternalEdit{inner,writer:&mut lib,id:id.clone(),reads:0};
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let report=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(bridge.reads,3);drop(bridge);
        let m=lib.load(&id).unwrap();
        assert_eq!(m.title,"Original title");assert_eq!(m.metadata.extra["shortTitle"],"External replacement");
        assert_eq!(report.startup_result["version"],m.revision);
        assert_eq!(report.startup_result["shortTitle"],"External replacement");
    }

    #[test]
    fn packed_rich_note_annotation_and_csl_data_compatibility_scoped(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("data-v2.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native checked data fixture","version":"1.0","applications":{"zotero":{"id":"native-data-v2@lit.local"}}}"#;
        let source=r#"
          async function startup(){
            const item=Zotero.getActiveZoteroPane().getSelectedItems()[0];
            if(Zotero.Items.getIDFromLibraryAndKey(1,item.key)!==item.id)throw Error('cached identity');
            if(await Zotero.Items.getIDFromLibraryAndKeyAsync(1,item.key)!==item.id)throw Error('async identity');
            if(Zotero.Libraries.getAll().length!==1)throw Error('local library contract');
            if(item.getExtraField(' archive reference ')!=='A-42'||item.getExtraField('Citation Key')!=='FixtureKey2026'||item.getExtraField('missing')!=='')throw Error('bounded extra field projection');
            const manualID=Zotero.Tags.getID('manual evidence');
            if(!Number.isSafeInteger(manualID)||Zotero.Tags.getName(manualID)!=='manual evidence')throw Error('scoped cached tag identity');
            const tags=await Zotero.Tags.getAll(1);
            if(tags.length!==2||tags.find(t=>t.tag==='manual evidence').type!==undefined||tags.find(t=>t.tag==='automatic evidence').type!==1)throw Error('typed tag catalog');
            const auto=await Zotero.Tags.getAll(1,[1]);if(auto.length!==1||auto[0].tag!=='automatic evidence')throw Error('automatic tag filter');
            const one=await Zotero.Tags.getAllWithin({libraryID:1,tagIDs:[manualID]});if(one.length!==1||one[0].tag!=='manual evidence')throw Error('synthetic tag id filter');
            if((await Zotero.Tags.search('AUTOMATIC'))[0].tag!=='automatic evidence'||(await Zotero.Tags.search('private hidden')).length!==0||Zotero.Tags.getID('private hidden tag')!==false)throw Error('scoped tag search');
            const parents=await Zotero.Tags.getTagItems(1,manualID);
            if(parents.length!==1||parents[0]!==item.id)throw Error('tag item membership widened');
            let tableDenied=false;try{await Zotero.Tags.getAllWithin({tmpTable:'items'});}catch(e){tableDenied=true;}if(!tableDenied)throw Error('arbitrary tag table accepted');

            const localVersions=await Zotero.Items.getObjectVersions(1,[item.key]);
            if(!Number.isSafeInteger(item.version)||localVersions[item.key]!==item.version||item.getField('version')!==item.version)throw Error('native local revision map');
            const allVersions=await Zotero.Items.getObjectVersions(1);
            if(allVersions[item.key]!==item.version||Object.keys(allVersions).length!==5)throw Error('scoped local object revisions');

            await Zotero.Items.loadDataTypes([item],['primaryData','itemData','creators','tags','collections','relations','childItems']);
            if(item.getID()!==item.id||item.getType()!==item.itemTypeID||item.getField('id')!==item.id||!item.getUsedFields(true).includes('DOI')||!item.getUsedFields().includes(Zotero.ItemFields.getID('DOI')))throw Error('typed hydration and used fields');
            let unsupportedData=false;try{await Zotero.Items.loadDataTypes([item],['annotationDeferred']);}catch(e){unsupportedData=true;}if(!unsupportedData)throw Error('unsupported deferred geometry silently accepted');
            let forged=false;try{await Zotero.Items.loadDataTypes([new Zotero.Item('document')]);}catch(e){forged=true;}if(!forged)throw Error('draft hydration accepted');

            const cols=await Zotero.Collections.getAll();
            if(Zotero.Collections.getByLibrary(1).length!==2)throw Error('collection scope');
            const root=cols.find(c=>c.name==='Parent');if(Zotero.Collections.getByParent(root.id)[0].name!=='Child')throw Error('parent contract');
            const itemCsl=Zotero.Utilities.itemToCSLJSON(item);
            if(itemCsl.type!=='article-journal'||itemCsl.DOI!=='10.1234/example')throw Error('native CSL projection');
            const draft=new Zotero.Item('document');
            Zotero.Utilities.itemFromCSLJSON(draft,{type:'article-journal',title:'CSL draft','container-title':'Journal',issued:{'date-parts':[[2026,12,25]]},author:[{family:'Lovelace',given:'Ada'}],editor:[{literal:'Research Group'}],'citation-key':'Lovelace2026'});
            const round=Zotero.Utilities.itemToCSLJSON(draft);
            if(round.author[0].family!=='Lovelace'||round.editor[0].literal!=='Research Group'||draft.getField('date')!=='2026-12-25'||round.id!=='Lovelace2026')throw Error('CSL roundtrip subset');
            if(Zotero.Utilities.cleanDOI('https://doi.org/10.1234/example.')!=='10.1234/example'||Zotero.Utilities.cleanISBN('ISBN 978-0-306-40615-7')!=='9780306406157')throw Error('bibliographic utilities');
            let denied=false;try{await draft.saveTx();}catch(e){denied=true;}if(!denied)throw Error('pure conversion saved automatically');
            const note=await Zotero.Items.getAsync(item.getNotes()[0]);
            await Zotero.Items.loadDataTypes([note],['note']);
            if(note.parentItemID!==item.id||note.parentItem!==item||await note.getParentItemAsync()!==item||note.getField('title')!=='Structured fixture')throw Error('native parent/note field');
            const doc=await note.getNoteDocumentAsync();
            if(!doc.projection||doc.title!=='Structured fixture'||doc.blocks[0].content.content[0].text!=='Allowed prose')throw Error('packed note projection');
            const ref=doc.blocks[0].content.content[1].source;
            if(!ref.unavailable||ref.unit_id!==undefined||ref.attachment_id!==undefined)throw Error('linked private scope leaked');
            if(!doc.blocks[0].content.content[2].linkUnavailable||doc.blocks[0].content.content[2].url!==undefined)throw Error('file link leaked');
            if(!doc.blocks[0].content.content[3].linkUnavailable||doc.blocks[0].content.content[3].url!==undefined)throw Error('credential URL leaked');
            if(doc.blocks[0].content.content[4].url!=='https://example.invalid/#ref')throw Error('ordinary anchor incorrectly hidden');

            if((await Zotero.Notes.getDocumentAsync(note.id)).note_id!==doc.note_id)throw Error('typed Notes read');
            const att=await Zotero.Items.getAsync(item.getAttachments()[0]);
            let unloaded=false;try{att.getAnnotations();}catch(e){unloaded=true;}if(!unloaded)throw Error('unloaded annotations silently faked');
            const page=await att.getAnnotationsPage(null,1);
            if(page.items.length!==1||!page.next)throw Error('bounded markup pagination');
            const next=await att.getAnnotationsPage(page.next,1);
            if(next.items.length!==1||next.next!==null)throw Error('annotation cursor');
            const annotations=await att.getAnnotationsAsync();
            if(annotations.length!==2||att.getAnnotations()[0]!==annotations[0])throw Error('annotation cache identity');
            const ann=annotations.find(a=>a.annotationText==='Independent quote');
            if(!ann||!ann.isAnnotation()||ann.isRegularItem()||ann.parentID!==att.id||ann.annotationComment!=='Independent comment'||ann.annotationPageLabel!=='3'||JSON.parse(ann.annotationPosition).pageIndex!==2||JSON.parse(ann.annotationPosition).rects!==undefined||ann.annotationPositionPrecision!=='page_only')throw Error('annotation DTO or coordinates');
            let writeDenied=false;try{await ann.saveTx();}catch(e){writeDenied=true;}if(!writeDenied)throw Error('annotation write unexpectedly granted');
            const reader=Zotero.Reader.getByTabID('reader-1');
            if(!reader||(await reader.getAnnotationsAsync()).length!==2)throw Error('native reader annotations');
            return {round,doc,annotation:ann.toJSON(),count:annotations.length};
          } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();
        let p=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(d.path().join("library")).unwrap();
        let parent=lib.create_collection(lib.organization().unwrap().revision,"Parent",None).unwrap();
        let child=lib.create_collection(lib.organization().unwrap().revision,"Child",Some(&parent)).unwrap();
        let hidden=lib.create_collection(lib.organization().unwrap().revision,"Private folder",None).unwrap();
        let mut meta=Metadata::default();meta.item_type=Some("journalArticle".into());meta.doi=Some("10.1234/example".into());
        meta.tags=vec!["manual evidence".into(),"automatic evidence".into()];
        meta.extra.insert("lit.compat.tags.v1".into(),json!([{"tag":"manual evidence","type":0},{"tag":"automatic evidence","type":1}]).to_string());
        meta.extra.insert("extra".into(),"Archive Reference: A-42\nUnparsed prose".into());meta.extra.insert("citationKey".into(),"FixtureKey2026".into());
        let id=lib.create_with_metadata("Native article",meta).unwrap();
        let mut private_meta=Metadata::default();private_meta.tags=vec!["private hidden tag".into(),"manual evidence".into()];
        let private=lib.create_with_metadata("Private unit",private_meta).unwrap();
        lib.set_collection_membership(&id,lib.load(&id).unwrap().revision,&parent,true).unwrap();
        lib.set_collection_membership(&id,lib.load(&id).unwrap().revision,&child,true).unwrap();
        lib.set_collection_membership(&private,lib.load(&private).unwrap().revision,&hidden,true).unwrap();
        let pdf=d.path().join("source.pdf");fs::write(&pdf,b"%PDF-1.4 independent fixture").unwrap();
        lib.add_attachment(&id,&pdf).unwrap();lib.add_attachment(&private,&pdf).unwrap();
        let att=lib.load(&id).unwrap().attachments[0].clone();
        let private_att=lib.load(&private).unwrap().attachments[0].id.clone();
        let add_ann=|lib:&mut Library,unit:&str,attachment:&str,text:&str,page:u32|{
            lib.add_annotation(unit,litshop_core::AnnotationInput{attachment_id:attachment.into(),kind:"highlight".into(),text:text.into(),comment:"Independent comment".into(),page:Some(page),timestamp_ms:None,anchor:json!({"private_path":"synthetic-only-secret","rects":[[1,2,3,4]]}),color:Some("#ffff00".into())}).unwrap()
        };
        add_ann(&mut lib,&id,&att.id,"Independent quote",3);add_ann(&mut lib,&id,&att.id,"Second quote",4);add_ann(&mut lib,&private,&private_att,"Private quote",1);
        let private_annotation=lib.load(&private).unwrap().annotations[0].id.clone();
        let note_id="11111111-1111-4111-8111-111111111111";
        let doc=json!({"format_version":1,"note_id":note_id,"revision":1,"title":"Structured fixture","blocks":[{"id":"22222222-2222-4222-8222-222222222222","content":{"kind":"paragraph","content":[{"kind":"text","text":"Allowed prose"},{"kind":"citation","source":{"unit_id":private,"attachment_id":private_att,"label":"Visible link label","anchor":{"path":"never expose"}}},{"kind":"link","text":"Visible file link","url":"file:///synthetic/private/path"},{"kind":"link","text":"Visible token link","url":"https://example.invalid/?refresh_token=synthetic-secret"},{"kind":"link","text":"Ordinary anchor","url":"https://example.invalid/#ref"}]}}]});
        lib.add_structured_note(&id,&doc,"# Structured fixture\nAllowed prose",&[]).unwrap();
        lib.migrate_unit_to_pack(&id).unwrap();
        let mut bridge=LibraryBridge::readonly(lib.root()).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_selection(vec![id.clone()],None).unwrap().with_ui_tabs(vec![PluginUiTab{id:"reader-1".into(),unit_id:id.clone(),target:PluginUiTarget::Reader{attachment_id:att.id.clone(),version:att.version,page:3}}],Some("reader-1".into()),vec![]).unwrap();
        assert!(bridge.invoke("items.get",json!({"id":private_annotation})).is_err());
        let mut all_bridge=LibraryBridge::readonly(lib.root()).unwrap();
        let private_dto=all_bridge.invoke("items.get",json!({"id":private})).unwrap();
        let own_dto=bridge.invoke("items.get",json!({"id":id})).unwrap();
        let versions=bridge.invoke("items.versions",json!({"keys":[private_dto["key"],own_dto["key"]]})).unwrap();
        assert_eq!(versions.as_object().unwrap().len(),1);
        assert_eq!(versions[own_dto["key"].as_str().unwrap()],own_dto["revision"]);
        assert!(versions.get(private_dto["key"].as_str().unwrap()).is_none());
        let guessed=compat::numeric_alias("tag:private hidden tag");
        assert_eq!(bridge.invoke("tags.items",json!({"tagID":guessed})).unwrap(),json!([]));
        assert_eq!(bridge.invoke("tags.list",json!({"tagIDs":[guessed]})).unwrap(),json!([]));
        assert!(bridge.invoke("tags.list",json!({"tmpTable":"items"})).is_err());
        assert_eq!(permission("tags.list"),Some(READ));assert_eq!(permission("tags.items"),Some(READ));


        let mut opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};opts.permissions.insert(UI_CONTEXT.into());
        let result=registry.run(&p.manifest.id,&p.manifest.version,&mut bridge,&opts).unwrap().startup_result;
        assert_eq!(result["count"],2);assert_eq!(result["round"]["id"],"Lovelace2026");
        let serialized=result.to_string();assert!(!serialized.contains("synthetic-only-secret")&&!serialized.contains("file:///synthetic/private/path")&&!serialized.contains("synthetic-secret")&&!serialized.contains(&private));
        assert_eq!(lib.load(&id).unwrap().annotations.len(),2);
    }

    #[test]
    fn native_collection_uuid_alias_survives_rename_and_empty_definition() {
        let d=tempfile::tempdir().unwrap();
        let mut lib=Library::open(d.path()).unwrap();
        let parent=lib.create_collection(lib.organization().unwrap().revision,"Parent",None).unwrap();
        let child=lib.create_collection(lib.organization().unwrap().revision,"Before",Some(&parent)).unwrap();
        let empty=lib.create_collection(lib.organization().unwrap().revision,"Empty",None).unwrap();
        let allowed=lib.create("Allowed").unwrap();
        let other=lib.create("Other").unwrap();
        lib.set_collection_membership(&allowed,lib.load(&allowed).unwrap().revision,&child,true).unwrap();
        {
            let mut bridge=LibraryBridge::readonly(lib.root()).unwrap().with_read_scope(vec![allowed.clone()]).unwrap();
            let cols=bridge.invoke("collections.list",json!({})).unwrap();
            assert_eq!(cols.as_array().unwrap().len(),1);
            assert_eq!(cols[0]["id"],child);
            assert_eq!(cols[0]["path"],"Parent/Before");
            assert_eq!(cols[0]["parentID"],parent);
        }
        lib.rename_collection(lib.organization().unwrap().revision,&child,"After").unwrap();
        let mut bridge=LibraryBridge::readonly(lib.root()).unwrap();
        let cols=bridge.invoke("collections.list",json!({})).unwrap();
        assert!(cols.as_array().unwrap().iter().any(|c|c["id"]==empty));
        let dto=cols.as_array().unwrap().iter().find(|c|c["id"]==child).unwrap();
        assert_eq!(dto["path"],"Parent/After");
        assert_eq!(dto["name"],"After");
        let members=bridge.invoke("collections.items",json!({"collection":dto["numericId"]})).unwrap();
        assert_eq!(members.as_array().unwrap().len(),1);
        assert_eq!(members[0]["id"],allowed);
        assert_ne!(members[0]["id"],other);
    }

    #[test]
    fn owned_chrome_package_loader_captured_http_and_output_proposals() {
        let node=match find_node(Path::new("node")) { Ok(n)=>n,Err(e)=>{eprintln!("Node unavailable: {e}");return;} };
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("mediated.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native mediated package fixture","version":"1.0","applications":{"zotero":{"id":"mediated@lit.local"}}}"#;
        let source=r#"
          let chrome;
          async function startup(data){
            await Zotero.initializationPromise;
            const svc=Components.classes['@mozilla.org/addons/addon-manager-startup;1'].getService(Components.interfaces.amIAddonManagerStartup);
            chrome=svc.registerChrome(Services.io.newURI(data.rootURI+'manifest.json'),[['content','fixture',data.rootURI+'chrome/content/']]);
            const scope={rootURI:data.rootURI};scope._globalThis=scope;
            Services.scriptloader.loadSubScript(data.rootURI+'/chrome/content/lib.js',scope);
            if(scope.answer!==42||scope.resource!=='own package data')throw Error('own package loader failed');
            const text=await Zotero.File.getContentsAsync('chrome://fixture/content/resource.txt');
            let blocked=[];
            for(const uri of ['file:///etc/passwd','lit-plugin://other/chrome/content/resource.txt',data.rootURI+'%2e%2e/outside.txt','chrome://unknown/content/resource.txt']) {
              try{Zotero.File.getContents(uri);blocked.push(false);}catch(e){blocked.push(true);}
            }
            try{Services.io.newURI('https://example.invalid/');blocked.push(false);}catch(e){blocked.push(true);}
            try{Zotero.getMainWindow().document;blocked.push(false);}catch(e){blocked.push(true);}
            let network=null;
            try{const r=await Zotero.HTTP.request('GET','https://example.invalid/approved',{responseType:'json'});network=r.response.answer;}catch(e){}
            try{await Zotero.HTTP.request('GET','https://example.invalid/not-approved');blocked.push(false);}catch(e){blocked.push(true);}
            try{await Zotero.HTTP.request('POST','https://example.invalid/approved',{body:'secret'});blocked.push(false);}catch(e){blocked.push(true);}
            try{await Zotero.File.putContentsAsync('/tmp/escape.txt','bad');blocked.push(false);}catch(e){blocked.push(true);}
            let staged=null;
            if(data.outputGrants.length){
              const out=data.outputGrants[0];
              const t=new Zotero.Translate.Export();t.setItems(Zotero.getActiveZoteroPane().getSelectedItems());t.setTranslator('lit-bibtex');
              t.setLocation(Zotero.File.pathToFile(out.uri));await t.translate();staged=await Zotero.File.getContentsAsync(out.uri);
            }
            return {text,answer:scope.answer,network,blocked,staged};
          }
          function shutdown(){if(chrome)chrome.destruct();}
        "#;
        let mut z=ZipWriter::new(File::create(&xpi).unwrap());
        for (name,data) in [("manifest.json",manifest),("bootstrap.js",source),("chrome/content/lib.js","_globalThis.answer=42;_globalThis.resource=Zotero.File.getResource('chrome://fixture/content/resource.txt');"),("chrome/content/resource.txt","own package data")]{
            z.start_file(name,SimpleFileOptions::default()).unwrap();z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let plugin=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(d.path().join("library")).unwrap();
        let id=lib.create("Proposed native export").unwrap();
        let mut bridge=LibraryBridge::readonly(lib.root()).unwrap().with_selection(vec![id],None).unwrap();
        bridge.grant_http_response(HttpResponseGrant{url:"https://example.invalid/approved".into(),status:200,content_type:"application/json".into(),body:r#"{"answer":37}"#.into()}).unwrap();
        bridge.grant_output(PluginOutputGrant{id:"save-bib".into(),name:"review.bib".into(),max_bytes:32*1024}).unwrap();
        assert!(bridge.grant_http_response(HttpResponseGrant{url:"https://user:secret@example.invalid/".into(),status:200,content_type:"text/plain".into(),body:"bad".into()}).is_err());
        assert!(bridge.grant_http_response(HttpResponseGrant{url:"https://example.invalid/?session_id=synthetic-secret".into(),status:200,content_type:"text/plain".into(),body:"bad".into()}).is_err());
        assert!(bridge.grant_http_response(HttpResponseGrant{url:"https://example.invalid/?X-Amz-Signature=synthetic-secret".into(),status:200,content_type:"text/plain".into(),body:"bad".into()}).is_err());

        let mut opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let denied=registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(denied.startup_result["text"],"own package data");
        assert!(denied.startup_result["network"].is_null());
        assert!(denied.proposed_outputs.is_empty());
        opts.permissions.extend([CITATION_EXPORT.into(),OUTPUT_PROPOSE.into(),HTTP_RESPONSE.into()]);
        let run=registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(run.startup_result["answer"],42);
        assert_eq!(run.startup_result["network"],37);
        assert!(run.startup_result["blocked"].as_array().unwrap().iter().all(|v|v==true));
        assert_eq!(run.proposed_outputs.len(),1);
        assert_eq!(run.proposed_outputs[0].name,"review.bib");
        assert_eq!(run.proposed_outputs[0].text,run.startup_result["staged"].as_str().unwrap());
        assert!(run.proposed_outputs[0].text.contains("Proposed native export"));
        assert_eq!(run.proposed_outputs[0].sha256.len(),64);
        assert!(!d.path().join("review.bib").exists());
    }

    #[test]
    fn worker_timeout_discards_outputs_and_prefs_but_preserves_acknowledged_core_commit() {
        let node=match find_node(Path::new("node")) { Ok(n)=>n,Err(e)=>{eprintln!("Node unavailable: {e}");return;} };
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let make=|ver:&str, source:&str|{
            let xpi=d.path().join(format!("fault-{ver}.xpi"));
            let manifest=json!({"manifest_version":2,"name":"Native fault fixture","version":ver,"applications":{"zotero":{"id":"fault@lit.local"}}}).to_string();
            package(&xpi,&manifest,("bootstrap.js",source)).unwrap();registry.install_xpi(&xpi).unwrap()
        };
        let one=make("1.0","function startup(){Zotero.Prefs.set('counter',1);return 'committed'} function shutdown(){}");
        let two=make("2.0",r#"async function startup(data){Zotero.Prefs.set('counter',2);const i=Zotero.getActiveZoteroPane().getSelectedItems()[0];await i.addNote('Durable acknowledged note');await Zotero.File.putContentsAsync(data.outputGrants[0].uri,'unapproved after failure');await new Promise(()=>{});} function shutdown(){}"#);
        let three=make("3.0","function startup(){return Zotero.Prefs.get('counter')} function shutdown(){}");
        let four=make("4.0",r#"async function startup(data){Zotero.Prefs.set('counter',4);await Zotero.File.putContentsAsync(data.outputGrants[0].uri,'discard after shutdown fault');return 'started'} function shutdown(){throw Error('synthetic shutdown fault')}"#);
        let mut lib=Library::open(d.path().join("library")).unwrap();let id=lib.create("Fault recovery").unwrap();
        let mut opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        opts.permissions.extend([WRITE.into(),OUTPUT_PROPOSE.into()]);
        {
            let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_selection(vec![id.clone()],None).unwrap();
            bridge.grant_output(PluginOutputGrant{id:"draft".into(),name:"draft.txt".into(),max_bytes:4096}).unwrap();
            let r=registry.run(&one.manifest.id,&one.manifest.version,&mut bridge,&opts).unwrap();assert_eq!(r.startup_result,"committed");
            // Leave enough startup time under parallel test/build contention
            // for the fixture to acknowledge its tiny Core write before hanging.
            opts.timeout=Duration::from_secs(5);
            let before=Instant::now();
            let error=registry.run(&two.manifest.id,&two.manifest.version,&mut bridge,&opts).unwrap_err();
            assert!(error.to_string().contains("failed"));
            assert!(before.elapsed()<Duration::from_secs(15),"host deadline did not terminate worker");
            assert!(bridge.invoke("outputs.read",json!({"uri":"lit-output://draft"})).is_err());
            opts.timeout=Duration::from_secs(10);
            let r=registry.run(&three.manifest.id,&three.manifest.version,&mut bridge,&opts).unwrap();
            assert_eq!(r.startup_result,1);assert!(r.proposed_outputs.is_empty());
            assert!(registry.run(&four.manifest.id,&four.manifest.version,&mut bridge,&opts).is_err());
            assert!(bridge.invoke("outputs.read",json!({"uri":"lit-output://draft"})).is_err());
            let r=registry.run(&three.manifest.id,&three.manifest.version,&mut bridge,&opts).unwrap();
            assert_eq!(r.startup_result,1);assert!(r.proposed_outputs.is_empty());
        }
        let m=lib.load(&id).unwrap();assert_eq!(m.notes.len(),1);assert_eq!(m.notes[0].text,"Durable acknowledged note");
    }

    #[cfg(unix)]
    #[test]
    fn host_write_deadline_recovers_from_nonreading_synthetic_worker() {
        use std::os::unix::fs::PermissionsExt;
        let d=tempfile::tempdir().unwrap();
        let registry=PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi=d.path().join("dead.xpi");
        package(&xpi,include_str!("../examples/manifest.json"),("bootstrap.ts","function startup(){return 1}")).unwrap();
        let plugin=registry.install_xpi(&xpi).unwrap();
        // Synthetic worker executable never reads stdin, simulating a filled IPC pipe.
        // No third-party code, subprocess tree, file or network access involved.
        let stuck=d.path().join("nonreading-node");
        fs::write(&stuck,"#!/bin/sh\nexec /bin/sleep 30\n").unwrap();
        fs::set_permissions(&stuck,fs::Permissions::from_mode(0o700)).unwrap();
        struct LargeContext;
        impl Bridge for LargeContext {
            fn invoke(&mut self,_:&str,_:Value)->Result<Value>{bail!("no worker calls expected")}
            fn bootstrap_context(&mut self,_:&BTreeSet<String>)->Result<Value>{Ok(json!({"padding":"x".repeat(128*1024)}))}
        }
        let opts=RunOptions{node:stuck,policy:RuntimePolicy::TrustedUnsandboxed,timeout:Duration::from_millis(500),..Default::default()};
        let before=Instant::now();let result=registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut LargeContext,&opts);
        assert!(result.is_err());assert!(before.elapsed()<Duration::from_secs(5),"blocked IPC write escaped deadline");
    }

    #[test]
    fn real_node_ts_and_permission_check() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Node integration fixture skipped: {e}");
                return;
            }
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("demo.xpi");
        let mut lib = Library::open(d.path().join("library")).unwrap();
        lib.create("Research evidence").unwrap();
        package(
            &xpi,
            include_str!("../examples/manifest.json"),
            ("bootstrap.ts", include_str!("../examples/bootstrap.ts")),
        )
        .unwrap();
        let plugin = registry.install_xpi(&xpi).unwrap();
        let mut options = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            ..RunOptions::default()
        };
        let report = registry
            .run_readonly(
                &plugin.manifest.id,
                &plugin.manifest.version,
                lib.root(),
                &options,
            )
            .unwrap();
        assert_eq!(
            report.startup_result["matches"][0]["title"],
            "Research evidence"
        );
        assert!(report.shutdown_complete);
        assert!(!report.sandboxed);
        options.permissions.insert(WRITE.into());
        assert!(registry
            .run_readonly(
                &plugin.manifest.id,
                &plugin.manifest.version,
                lib.root(),
                &options
            )
            .is_err());
        options.permissions = BTreeSet::new();
        assert!(registry
            .run_readonly(
                &plugin.manifest.id,
                &plugin.manifest.version,
                lib.root(),
                &options
            )
            .is_err());
    }
    #[test]
    fn owned_notifier_queue_buffers_only_acknowledged_native_commits(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("notifier-queue.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native notifier queue fixture","version":"1.0","applications":{"zotero":{"id":"native-notifier-queue@lit.local"}}}"#;
        let source=r#"
        async function startup(){
          const [a,b]=Zotero.getActiveZoteroPane().getSelectedItems();
          const events=[];
          Zotero.Notifier.registerObserver({notify(action,type,ids){events.push({action,type,ids:[...ids]});}},['item']);
          const q=new Zotero.Notifier.Queue();
          a.setField('title','Queue A committed');
          const pending=a.saveTx({notifierQueue:q});
          let busyCommit=false;try{await Zotero.Notifier.commit(q);}catch(e){busyCommit=true;}
          await pending;
          if(!busyCommit||events.length!==0)throw Error('queue delivered before acknowledgement/commit');
          b.setField('title','Queue B committed');await b.save({notifierQueue:q});
          a.setTags(['queued tag']);await a.saveTx({notifierQueue:q});
          if(events.length!==0)throw Error('native queue leaked event before commit');
          const count=await Zotero.Notifier.commit([q]);
          if(count!==1||events.length!==1||events[0].action!=='modify'||events[0].type!=='item'||events[0].ids.length!==2||events[0].ids[0]!==a.id||events[0].ids[1]!==b.id)throw Error('ordered adjacent event grouping/dedup');
          a.setField('shortTitle','Discarded notification not durable write');
          let reused=false;try{await a.saveTx({notifierQueue:q});}catch(e){reused=true;}
          let unsupported=false;try{await a.saveTx({skipNotifier:true});}catch(e){unsupported=true;}
          if(!reused||!unsupported||a.getField('shortTitle')!=='Discarded notification not durable write')throw Error('closed queue/save flag dropped draft');
          const q2=new Zotero.Notifier.Queue();
          await a.saveTx({notifierQueue:q2});
          Zotero.Notifier.reset(q2);
          if(events.length!==1)throw Error('reset emitted local notification');
          const q3=new Zotero.Notifier.Queue();
          b.setField('title','');
          const oldRev=b.version;
          let failed=false;try{await b.saveTx({notifierQueue:q3});}catch(e){failed=true;}
          if(!failed||b.version!==oldRev||events.length!==1)throw Error('failed write fabricated event or advanced revision');
          b.setField('title','Recovered B');await b.saveTx({notifierQueue:q3});
          await a.addNote('Queued child note',{notifierQueue:q3});
          if(events.length!==1)throw Error('append notification escaped queue');
          await Zotero.Notifier.commit(q3);
          if(events.length!==2||events[1].ids.length!==2||events[1].ids[0]!==b.id||events[1].ids[1]!==a.id)throw Error('failed reservation or append ordering');
          let synthetic=false;try{Zotero.Notifier.trigger('modify','item',[b.id]);}catch(e){synthetic=true;}
          let forged=false;try{await Zotero.Notifier.commit({events:[]});}catch(e){forged=true;}
          if(!synthetic||!forged||events.length!==2)throw Error('synthetic notification');
          const q4=new Zotero.Notifier.Queue(),q5=new Zotero.Notifier.Queue();
          a.addTag('first chronology');await a.saveTx({notifierQueue:q4});
          b.addTag('second chronology');await b.saveTx({notifierQueue:q5});
          await Zotero.Notifier.commit([q5,q4]);
          if(events.length!==3||events[2].ids.join(',')!==[a.id,b.id].join(','))throw Error('mixed queue order changed native acknowledgement order');
          return {events:events.length,notes:a.getNotes().length,a:a.version,b:b.version};
        } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();let installed=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let a=lib.create("A parent").unwrap();let b=lib.create("B parent").unwrap();
        let ra=lib.load(&a).unwrap().revision;let rb=lib.load(&b).unwrap().revision;
        let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![a.clone(),b.clone()]).unwrap().with_write_scope(vec![a.clone(),b.clone()],false).unwrap().with_selection(vec![a.clone(),b.clone()],None).unwrap();
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into()]),..Default::default()};
        let report=registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(report.startup_result,json!({"events":3,"notes":1,"a":ra+5,"b":rb+3}));
        drop(bridge);
        let ma=lib.load(&a).unwrap();let mb=lib.load(&b).unwrap();
        assert_eq!(ma.revision,ra+5);assert_eq!(mb.revision,rb+3);
        assert_eq!(ma.metadata.extra["shortTitle"],"Discarded notification not durable write");
        assert_eq!(ma.notes[0].text,"Queued child note");assert_eq!(mb.title,"Recovered B");
    }

    #[test]
    fn owned_plugin_redacts_credential_metadata_and_search_cannot_oracle_hidden_fields(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("visible-search.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Visible plugin search fixture","version":"1.0","applications":{"zotero":{"id":"visible-plugin-search@lit.local"}}}"#;
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let hidden=lib.create("Private target").unwrap();
        let mut meta=Metadata::default();
        meta.item_type=Some("journalArticle".into());
        let secret_url="https://example.invalid/paper?%61ccess_token=credentialURLneedle#ref";
        let unsafe_relation="https://example.invalid/ref#api_key=relationCredentialNeedle";
        meta.url=Some(secret_url.into());
        meta.extra.insert("privateOpaque".into(),"opaqueMetadataNeedle".into());
        meta.extra.insert("lit.compat.relations.v1".into(),json!({"dc:relation":[format!("lit://items/{hidden}"),unsafe_relation,"https://example.invalid/normal#ref"],"legacy:opaque":["https://example.invalid/opaquePredicateNeedle"]}).to_string());
        let id=lib.create_with_metadata("Visible protected metadata item",meta).unwrap();
        let mut ordinary=Metadata::default();ordinary.url=Some("https://example.invalid/?q=ordinaryVisibleNeedle#ref".into());
        let other=lib.create_with_metadata("Another visible item",ordinary).unwrap();
        lib.add_note(&other,"approved note text noteVisibleNeedle").unwrap();
        let file=td.path().join("attachment.txt");fs::write(&file,"attachmentOnlyNeedle").unwrap();lib.add_attachment(&other,&file).unwrap();
        let rev=lib.load(&id).unwrap().revision;
        let source=r#"
        async function startup(){
          const [item,other]=Zotero.getActiveZoteroPane().getSelectedItems();
          const protectedTarget='__HIDDEN_ID__';
          const api=item.toAPIJSON({mode:'full'}), native=item.toNativeJSON();
          if(item.getField('url')!==''||api.url!==undefined||native.url!==null||native.urlRedacted!==true)throw Error('credential URL projection');
          const encoded=JSON.stringify({api,native});
          for(const secret of ['credentialURLneedle','relationCredentialNeedle','opaqueMetadataNeedle','opaquePredicateNeedle',protectedTarget])if(encoded.includes(secret))throw Error('hidden projection leaked');
          if(item.getRelations()['dc:relation'].length!==1||item.getRelations()['dc:relation'][0]!=='https://example.invalid/normal#ref')throw Error('safe relation missing');
          for(const secret of ['credentialURLneedle','relationCredentialNeedle','opaqueMetadataNeedle','opaquePredicateNeedle',protectedTarget,'attachmentOnlyNeedle']){
            if((await Zotero.Items.search(secret)).length!==0)throw Error('visible search membership leaked '+secret);
            const search=new Zotero.Search();search.addCondition('quicksearch-everything','contains',secret);
            if((await search.search()).length!==0)throw Error('quick search leaked '+secret);
          }
          const urlSearch=new Zotero.Search();urlSearch.addCondition('url','contains','credentialURLneedle');
          if((await urlSearch.search()).length!==0)throw Error('explicit URL search leaked');
          if((await Zotero.Items.search('ordinaryVisibleNeedle'))[0]?.id!==other.id||(await Zotero.Items.search('noteVisibleNeedle'))[0]?.id!==other.id)throw Error('visible URL/note search regression');
          const exporter=new Zotero.Translate.Export();exporter.setItems([item,other]);exporter.setTranslator('lit-csl-json');await exporter.translate();
          if(exporter.string.includes('credentialURLneedle')||!exporter.string.includes('ordinaryVisibleNeedle'))throw Error('citation export URL privacy');
          let editDenied=false;try{item.setField('url','https://example.invalid/replacement');}catch(e){editDenied=true;}
          let jsonDenied=false;try{item.fromJSON({...api,url:''},{strict:true});}catch(e){jsonDenied=true;}
          if(!editDenied||!jsonDenied)throw Error('hidden URL overwrite');
          item.fromJSON({...api,title:'Visible title updated safely'},{strict:true});await item.saveTx();
          return {title:item.getField('title'),url:item.getField('url'),redacted:item.toNativeJSON().urlRedacted};
        } function shutdown(){}
        "#.replace("__HIDDEN_ID__",&hidden);
        package(&xpi,manifest,("bootstrap.js",&source)).unwrap();let installed=registry.install_xpi(&xpi).unwrap();
        let mut bridge=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![id.clone(),other.clone()]).unwrap().with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone(),other.clone()],None).unwrap();
        assert!(bridge.invoke("items.updateMetadata",json!({"id":id,"revision":rev,"metadata":{"url":null}})).is_err());
        assert!(bridge.invoke("items.updateMetadata",json!({"id":id,"revision":rev,"metadata":{"relations":{"dc:relation":[unsafe_relation]}}})).is_err());
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into(),CITATION_EXPORT.into()]),..Default::default()};
        let report=registry.run(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts).unwrap();
        assert_eq!(report.startup_result,json!({"title":"Visible title updated safely","url":"","redacted":true}));
        drop(bridge);
        let m=lib.load(&id).unwrap();assert_eq!(m.revision,rev+1);assert_eq!(m.metadata.url.as_deref(),Some(secret_url));
        let relations:Value=serde_json::from_str(&m.metadata.extra["lit.compat.relations.v1"]).unwrap();
        assert!(relations["dc:relation"].as_array().unwrap().iter().any(|v|v==unsafe_relation));
        assert!(relations["dc:relation"].as_array().unwrap().iter().any(|v|v==&format!("lit://items/{hidden}")));
        assert_eq!(relations["legacy:opaque"],json!(["https://example.invalid/opaquePredicateNeedle"]));
        assert_eq!(m.metadata.extra["privateOpaque"],"opaqueMetadataNeedle");
    }

    #[test]
    fn native_item_single_flight_and_note_parent_revision_preserve_pending_drafts(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("draft-flight.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Native single flight fixture","version":"1.0","applications":{"zotero":{"id":"native-draft-flight@lit.local"}}}"#;
        let source=r#"
        async function startup(){
            const parent=Zotero.getActiveZoteroPane().getSelectedItems()[0];
            const initial=parent.version;
            parent.setField('title','Durable first edit');
            let failed=false;try{await parent.saveTx();}catch(e){failed=true;}
            if(!failed||parent.version!==initial||parent.getField('title')!=='Durable first edit')throw Error('failed write lost local draft or changed revision');
            let notifyCount=0;
            Zotero.Notifier.registerObserver({notify(action,type,ids){if(action==='modify'&&type==='item'&&ids.includes(parent.id)&&++notifyCount===1){parent.setField('shortTitle','Notifier after durable receipt');}}},['item']);
            const save=parent.saveTx();
            let setterDenied=false;try{parent.setField('title','Lost concurrent edit');}catch(e){setterDenied=true;}
            const overlap=parent.saveTx().then(()=>false,()=>true);
            const reload=parent.reload(null,true).then(()=>false,()=>true);
            const append=parent.addNote('Should not commit').then(()=>false,()=>true);
            await save;
            if(!setterDenied||!await overlap||!await reload||!await append||parent.version!==initial+1||parent.getField('title')!=='Durable first edit'||parent.getField('shortTitle')!=='Notifier after durable receipt')throw Error('overlap or post-commit observer draft');
            let dirtyAppend=false;try{await parent.addNote('Dirty append should not commit');}catch(e){dirtyAppend=true;}
            if(!dirtyAppend)throw Error('dirty parent append');
            await parent.saveTx();
            if(parent.version!==initial+2)throw Error('second edit lost');
            const child=new Zotero.Item('note');child.parentID=parent.id;child.setNote('First child text');
            const childSave=child.saveTx();let childDenied=false;try{child.setNote('Concurrent lost text');}catch(e){childDenied=true;}
            await childSave;
            if(!childDenied||parent.version!==initial+3||!parent.getNotes().includes(child.id)||child.getNote()!=='First child text')throw Error('child commit did not reconcile clean parent');
            let unsupported=false;try{child.setTags(['unsupported child metadata']);}catch(e){unsupported=true;}
            if(!unsupported)throw Error('silent unsupported child metadata');
            child.setNote('Updated child text');await child.saveTx();
            if(parent.version!==initial+4||child.getNote()!=='Updated child text')throw Error('note update did not reconcile clean parent');
            await parent.addNote('Second child text');
            if(parent.version!==initial+5||parent.getNotes().length!==2)throw Error('bounded append receipt missing child revision');
            return {id:parent.nativeID,version:parent.version,notes:parent.getNotes().length};
        } function shutdown(){}
        "#;
        package(&xpi,manifest,("bootstrap.js",source)).unwrap();let plugin=registry.install_xpi(&xpi).unwrap();
        let mut lib=Library::open(td.path().join("library")).unwrap();
        let id=lib.create("Original").unwrap();let revision=lib.load(&id).unwrap().revision;
        let inner=LibraryBridge::with_writer(&mut lib).unwrap().with_read_scope(vec![id.clone()]).unwrap().with_write_scope(vec![id.clone()],false).unwrap().with_selection(vec![id.clone()],None).unwrap();
        struct FailOnce<'a>{inner:LibraryBridge<'a>,failed:bool}
        impl Bridge for FailOnce<'_>{
            fn bootstrap_context(&mut self,p:&BTreeSet<String>)->Result<Value>{self.inner.bootstrap_context(p)}
            fn invoke(&mut self,method:&str,p:Value)->Result<Value>{
                if method=="items.updateMetadata"&&!self.failed{self.failed=true;bail!("Owned fixture precommit failure");}
                self.inner.invoke(method,p)
            }
        }
        let mut bridge=FailOnce{inner,failed:false};
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([READ.into(),WRITE.into()]),..Default::default()};
        let result=registry.run(&plugin.manifest.id,&plugin.manifest.version,&mut bridge,&opts).unwrap();
        assert!(bridge.failed);assert_eq!(result.startup_result,json!({"id":id,"version":revision+5,"notes":2}));
        // Direct typed callers must supply a current revision too. No stale
        // append may bypass the worker's single-flight discipline.
        for method in ["items.addNote","notes.create"]{
            assert!(bridge.inner.invoke(method,json!({"id":id,"revision":revision,"text":"stale native append"})).is_err());
            assert!(bridge.inner.invoke(method,json!({"id":id,"text":"missing revision"})).is_err());
        }
        drop(bridge);
        let m=lib.load(&id).unwrap();assert_eq!(m.revision,revision+5);
        assert_eq!(m.title,"Durable first edit");assert_eq!(m.metadata.extra["shortTitle"],"Notifier after durable receipt");
        assert_eq!(m.notes.iter().map(|n|n.text.as_str()).collect::<Vec<_>>(),["Updated child text","Second child text"]);
    }

    #[test]
    fn native_write_requires_manifest_permission_and_native_writer() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Node fixture skipped: {e}");
                return;
            }
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("write.xpi");
        let manifest = r#"{"manifest_version":3,"name":"Write fixture","version":"1.0","lit_plugin":{"id":"write@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["bibliography:read","bibliography:write"]}}"#;
        let source = r#"async function startup():Promise<string>{const item=new Zotero.Item("journalArticle");item.setField("title","Plugin created");item.setField("DOI","10.0000/test");let notified=false;Zotero.Notifier.registerObserver({notify(e,t,ids){if(e==='add')notified=true;}},["item"]);const id=await item.saveTx();if(!notified)throw Error("Notifier missing");await item.addNote("test note");return id;} async function shutdown(){}"#;
        package(&xpi, manifest, ("bootstrap.ts", source)).unwrap();
        let p = registry.install_xpi(&xpi).unwrap();
        let mut lib = Library::open(d.path().join("library")).unwrap();
        let options = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            permissions: BTreeSet::from([READ.into(), WRITE.into()]),
            ..RunOptions::default()
        };
        assert!(registry
            .run_readonly(&p.manifest.id, &p.manifest.version, lib.root(), &options)
            .is_err());
        let mut bridge = LibraryBridge::with_writer(&mut lib).unwrap();
        let r = registry
            .run(&p.manifest.id, &p.manifest.version, &mut bridge, &options)
            .unwrap();
        drop(bridge);
        let m = lib.load(r.startup_result.as_str().unwrap()).unwrap();
        assert_eq!(m.title, "Plugin created");
        assert_eq!(m.metadata.doi.as_deref(), Some("10.0000/test"));
        assert_eq!(m.notes[0].text, "test note");
    }
    #[test]
    fn untrusted_mode_uses_real_sandbox_or_fails_closed() {
        let node = match find_node(Path::new("node")) {
            Ok(n) => n,
            Err(e) => {
                eprintln!("Node unavailable: {e}");
                return;
            }
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("demo.xpi");
        let source="async function startup(){return {safe:typeof require==='undefined'&&typeof process==='undefined'&&typeof fetch==='undefined'};} async function shutdown(){}";
        let manifest = r#"{"manifest_version":3,"name":"Untrusted fixture","version":"1.0","lit_plugin":{"id":"sandbox@lit.local","entry":"bootstrap.js","host_api_version":1,"permissions":["bibliography:read"]}}"#;
        package(&xpi, manifest, ("bootstrap.js", source)).unwrap();
        let p = registry.install_xpi(&xpi).unwrap();
        let lib = Library::open(d.path().join("library")).unwrap();
        let opt = RunOptions {
            node,
            ..RunOptions::default()
        };
        match registry.run_readonly(&p.manifest.id, &p.manifest.version, lib.root(), &opt) {
            Ok(r) => {
                assert!(r.sandboxed);
                assert_eq!(r.startup_result["safe"], true);
            }
            Err(e) => {
                eprintln!("Strict sandbox declined (no fallback): {e:#}");
                assert!(
                    format!("{e:#}").contains("sandbox") || format!("{e:#}").contains("trusted")
                );
            }
        }
    }
    #[test]
    fn legacy_data_plugin_alias_selection_relations_resources_and_scoped_writes() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Node fixture unavailable: {e}");
                return;
            }
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("legacy.xpi");
        let manifest = r#"{"manifest_version":2,"name":"Bibliography compatibility fixture","version":"1.2","applications":{"zotero":{"id":"compat@lit.local"}}}"#;
        let source = r#"
          async function startup(){
            const pane=Zotero.getActiveZoteroPane();
            const item=pane.getSelectedItems()[0];
            if(typeof item.id!=='number'||item.key.length!==8||!item.nativeID||Zotero.Items.get(item.id)!==item)throw Error('identity/selection not compatible');
            const again=await Zotero.Items.getAsync(item.key);
            if(again!==item||again.nativeID!==item.nativeID)throw Error('object identity lost');
            const note=Zotero.Items.get(item.getNotes()[0]);
            if(!note.isNote()||note.getNote()!=='Initial annotation note')throw Error('child note missing');
            const attachment=Zotero.Items.get(item.getAttachments()[0]);
            if(!attachment.isAttachment()||attachment.attachmentContentType!=='text/plain')throw Error('child attachment missing');
            if((await Zotero.File.getContentsAsync(await attachment.getFilePathAsync()))!=='explicit resource text')throw Error('resource mismatch');
            let blocked=false;try{await Zotero.File.getContentsAsync('/etc/passwd');}catch(e){blocked=true;}if(!blocked)throw Error('path leak');
            const c=pane.getSelectedCollection();
            const children=c.getChildItems(true),childObjects=c.getChildItems();if(!Array.isArray(children)||!children.includes(item.id)||!childObjects.includes(item))throw Error('synchronous collection membership missing');
            const liveChildren=await c.getChildItemsAsync(true);if(JSON.stringify(children)!==JSON.stringify(liveChildren))throw Error('live collection alias mismatch');
            const s=new Zotero.Search();s.libraryID=Zotero.Libraries.userLibraryID;s.addCondition('tag','is','review');
            const hits=await s.search();if(!hits.includes(item.id))throw Error('search alias mismatch');
            const other=(await Zotero.Items.search('Other evidence'))[0];
            let denied=false;other.setField('title','Forbidden write');try{await other.saveTx();}catch(e){denied=true;}if(!denied)throw Error('scope escape');
            let eventSeen=false;
            Zotero.Notifier.registerObserver({notify(action,type,ids){if(action==='modify'&&type==='item'&&ids.includes(item.id))eventSeen=true;}},['item']);
            item.setField('title','Reviewed evidence');item.setField('volume','42');item.setField('pages','10–20');item.setField('publisher','Academic press');
            item.setCreators([{firstName:'Ada',lastName:'Lovelace',creatorType:'author'},{lastName:'Research group',fieldMode:1,creatorType:'editor'}]);
            item.addTag('checked',0);item.removeTag('review');item.addRelatedItem(other);
            await item.saveTx();
            if(!eventSeen||item.getCreatorJSON(0).firstName!=='Ada'||item.getField('volume')!=='42'||!item.relatedItems.includes(other.key))throw Error('write or notifier compatibility failure');
            const refreshedNote=await Zotero.Items.getAsync(note.id);refreshedNote.setNote('Updated note');await refreshedNote.saveTx();
            const child=new Zotero.Item('note');child.parentID=item.id;child.setNote('Plugin created child note');await child.saveTx();
            return {nativeID:item.nativeID,numericID:item.id,key:item.key,related:other.nativeID,childID:child.id};
          }
          async function shutdown(){}
        "#;
        package(&xpi, manifest, ("bootstrap.js", source)).unwrap();
        let plugin = registry.install_xpi(&xpi).unwrap();
        let mut lib = Library::open(d.path().join("library")).unwrap();
        let mut meta = Metadata::default();
        // This fixture edits journal volume/pages; the pinned public
        // schema correctly rejects those fields on a generic document.
        meta.item_type=Some("journalArticle".into());
        meta.tags = vec!["review".into()];
        meta.collections = vec!["Papers".into()];
        let id = lib.create_with_metadata("Original evidence", meta).unwrap();
        let other = lib.create("Other evidence").unwrap();
        lib.add_note(&id, "Initial annotation note").unwrap();
        let input = d.path().join("resource.txt");
        fs::write(&input, "explicit resource text").unwrap();
        lib.add_attachment(&id, &input).unwrap();
        let attachment = lib.load(&id).unwrap().attachments[0].id.clone();
        let mut bridge = LibraryBridge::with_writer(&mut lib)
            .unwrap()
            .with_selection(vec![id.clone()], Some("Papers".into()))
            .unwrap()
            .with_write_scope(vec![id.clone()], false)
            .unwrap();
        bridge
            .grant_resource(ResourceGrant {
                id: "allowed-text".into(),
                name: "resource.txt".into(),
                mime: "text/plain".into(),
                bytes: b"explicit resource text".to_vec(),
                attachment: Some((id.clone(), attachment)),
            })
            .unwrap();
        let options = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            permissions: BTreeSet::from([READ.into(), WRITE.into(), RESOURCE.into()]),
            ..Default::default()
        };
        let report = registry
            .run(
                &plugin.manifest.id,
                &plugin.manifest.version,
                &mut bridge,
                &options,
            )
            .unwrap();
        assert_eq!(report.startup_result["nativeID"], id);
        assert!(report.startup_result["numericID"].as_u64().is_some());
        assert_eq!(report.startup_result["related"], other);
        drop(bridge);
        let m = lib.load(&id).unwrap();
        assert_eq!(m.title, "Reviewed evidence");
        assert_eq!(m.metadata.extra["volume"], "42");
        assert_eq!(m.metadata.creators, ["Ada Lovelace", "Research group"]);
        assert_eq!(m.metadata.tags, ["checked"]);
        assert_eq!(m.notes.len(), 2);
        assert_eq!(m.notes[0].text, "Updated note");
        assert_eq!(lib.load(&other).unwrap().title, "Other evidence");
        assert!(m.metadata.extra["lit.compat.relations.v1"].contains(&other));
        let mut b = LibraryBridge::readonly(lib.root()).unwrap();
        let r = b
            .invoke(
                "items.get",
                json!({"id":report.startup_result["numericID"]}),
            )
            .unwrap();
        assert_eq!(r["nativeID"], id);
        assert_eq!(r["key"], report.startup_result["key"]);
    }

    #[test]
    fn actual_offline_translator_import_and_web_preview() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Node fixture unavailable: {e}");
                return;
            }
        };
        let d = tempfile::tempdir().unwrap();
        let tr = d.path().join("import.js");
        let code = r#"{"translatorID":"fixture-import","label":"Offline line format","translatorType":1,"priority":100}
        function detectImport(){return Zotero.read()==="LIT-TEST";}
        function doImport(){let line;Zotero.read();while((line=Zotero.read())!==false){if(!line)continue;const [title,doi]=line.split("|");const item=new Zotero.Item("journalArticle");item.title=title;item.DOI=doi;item.creators=[{firstName:"Ada",lastName:"Lovelace",creatorType:"author"}];item.tags=["review"];item.notes=[{note:"Imported offline note"}];item.attachments=[{title:"Explicit PDF",path:"lit-resource://pdf-fixture",mimeType:"application/pdf"}];item.complete();}}"#;
        fs::write(&tr, code).unwrap();
        let opts = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            ..Default::default()
        };
        let result=preview_translator(&tr,json!({"kind":"import","text":"LIT-TEST\nArticle one|10.0000/a\nArticle two|10.0000/b\n"}),&opts).unwrap();
        assert_eq!(result["detected"], "import");
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        assert_eq!(result["items"][0]["title"], "Article one");
        assert_eq!(result["items"][0]["fields"]["DOI"], "10.0000/a");
        assert_eq!(
            result["items"][0]["attachments"][0]["resource_id"],
            "pdf-fixture"
        );
        assert_eq!(result["items"][0]["creators"][0]["family"], "Lovelace");
        let web = d.path().join("web.ts");
        let src = r#"function detectWeb(doc: any,url:string):string|false{return text(doc,"h1.title")?"journalArticle":false;}
        async function doWeb(doc:any,url:string):Promise<void>{const item=new Zotero.Item("journalArticle");item.title=text(doc,"h1.title");item.url=url;item.DOI=attr(doc,"meta[name=doi]","content");item.attachments=[{title:"PDF proposal",url:"https://example.invalid/article.pdf",mimeType:"application/pdf",snapshot:false}];item.complete();}"#;
        fs::write(&web, src).unwrap();
        let result=preview_translator(&web,json!({"kind":"web","url":"https://example.invalid/article","document":{"title":"Offline article","selectors":{"h1.title":[{"text":"Captured title","attributes":{}}],"meta[name=doi]":[{"text":"","attributes":{"content":"10.0000/c"}}]}}}),&opts).unwrap();
        assert_eq!(result["items"][0]["title"], "Captured title");
        assert_eq!(result["items"][0]["fields"]["DOI"], "10.0000/c");
        assert_eq!(
            result["items"][0]["attachments"][0]["url"],
            "https://example.invalid/article.pdf"
        );
        let detect_only=d.path().join("detect.js");
        fs::write(&detect_only, r#"function detectWeb(doc){const row=doc.querySelector('.result');return doc.location.pathname==='/search' && text(row,'a.title')==='Supplied'?'multiple':false;} function doWeb(){throw Error('detect-only must never run doWeb')}"#).unwrap();
        let detected=preview_translator(&detect_only,json!({"kind":"web","detect_only":true,"url":"https://example.invalid/search?q=x","document":{"selectors":{".result":[{"text":"Supplied","attributes":{},"selectors":{"a.title":[{"text":"Supplied","attributes":{}}]}}]}}}),&opts).unwrap();
        assert_eq!(detected["detected"],"multiple");
        assert_eq!(detected["items"].as_array().unwrap().len(),0);
        let blocked = d.path().join("network.js");
        fs::write(&blocked,"function detectWeb(){return 'journalArticle'} async function doWeb(){await requestText('https://example.invalid/')}").unwrap();
        assert!(preview_translator(
            &blocked,
            json!({"kind":"web","url":"https://example.invalid/","document":{"selectors":{}}}),
            &opts
        )
        .is_err());
    }
    #[test]
    fn raw_translator_url_boundary_rejects_before_worker_start(){
        let td=tempfile::tempdir().unwrap();
        let source=td.path().join("owned.js");
        fs::write(&source,"function detectWeb(){return 'journalArticle';}").unwrap();
        // Nonexistent executable proves errors occur at URL boundary, not
        // inside a running worker. No credential value enters an error.
        let opts=RunOptions{node:td.path().join("must-not-launch"),..Default::default()};
        for raw in [
            "https://user:synthetic-secret@example.invalid/",
            "https://example.invalid/?refresh_token=synthetic-secret",
            "https://example.invalid/?%64ata-X-Amz-Signature=synthetic-secret",
            "https://example.invalid/#access_token=synthetic-secret",
            "https://example.invalid/#%63srf_token=synthetic-secret",
        ]{
            let input=json!({"kind":"web","url":raw,"document":{}});
            let e=preview_translator(&source,input,&opts).unwrap_err().to_string();
            assert!(e.contains("credential"),"{e}");assert!(!e.contains("synthetic-secret"));
        }
        for key in ["https://example.invalid/?key=synthetic-secret","https://example.invalid/?X-Goog-Credential=synthetic-secret","https://example.invalid/#ref"]{
            let input=json!({"kind":"web","url":"https://example.invalid/a#ref","document":{},"responses":{(key):{"status":200,"content_type":"text/plain","body":"owned"}}});
            let e=preview_translator(&source,input,&opts).unwrap_err().to_string();
            assert!(e.contains("credential"),"{e}");assert!(!e.contains("synthetic-secret"));
        }
        assert!(checked_offline_url("https://example.invalid/a?key=ordinary#ref",false,true,false).is_ok());
        assert!(checked_offline_url("https://example.invalid/a?title=ordinary",true,false,true).is_ok());
    }
    #[test]
    fn offline_translator_exact_response_snapshots_and_denial() {
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let d=tempfile::tempdir().unwrap();
        let file=d.path().join("snapshot.js");
        fs::write(&file,r#"
          function detectWeb(doc){return doc.location.hostname==='example.invalid'?'journalArticle':false;}
          async function doWeb(doc,url){
            const meta=await requestJSON('https://example.invalid/metadata?id=7');
            const detail=await requestDocument('https://example.invalid/detail?id=7');
            const plain=await requestText('https://example.invalid/text');
            let callback=false;
            await Zotero.HTTP.doGet('https://example.invalid/text',(body,xhr)=>{callback=body===plain&&xhr.status===200;});
            if(!callback)throw Error('offline doGet mismatch');
            for(const call of [
              ()=>requestText('https://example.invalid/unapproved'),
              ()=>requestText('https://example.invalid/metadata?id=8'),
              ()=>requestText('https://example.invalid/metadata?id=7',{headers:{Authorization:'secret'}}),
              ()=>Zotero.HTTP.request('POST','https://example.invalid/metadata?id=7'),
              ()=>requestDocument('https://example.invalid/text'),
            ]){let denied=false;try{await call()}catch(e){denied=true;}if(!denied)throw Error('capture boundary widened');}
            const item=new Zotero.Item('journalArticle');
            item.title=ZU.capitalizeTitle(ZU.trim(meta.title),true);
            item.DOI=meta.doi;
            item.notes=[{note:text(detail,'h1')+' '+plain}];
            item.attachments=[{title:'Authorized proposal',document:detail,snapshot:true}];
            item.complete();
          }
        "#).unwrap();
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let input=json!({"kind":"web","url":"https://example.invalid/article","document":{"title":"Article","selectors":{}},"responses":{
            "https://example.invalid/metadata?id=7":{"status":200,"content_type":"application/json","body":"{\"title\":\"  OFFLINE ARTICLE  \",\"doi\":\"10.0000/a\"}"},
            "https://example.invalid/detail?id=7":{"status":200,"content_type":"text/html","body":"","document":{"title":"Detail","selectors":{"h1":[{"text":"Exact projection","attributes":{}}]}}},
            "https://example.invalid/text":{"status":200,"content_type":"text/plain","body":"Captured text"}
        }});
        let result=preview_translator(&file,input.clone(),&opts).unwrap();
        assert_eq!(result["items"][0]["title"],"Offline Article");
        assert_eq!(result["items"][0]["fields"]["DOI"],"10.0000/a");
        assert_eq!(result["items"][0]["notes"][0],"Exact projection Captured text");
        assert_eq!(result["items"][0]["attachments"][0]["url"],"https://example.invalid/detail?id=7");
        // Raw host JSON as well as typed Capture DTO must reject credentials.
        let mut invalid=input;
        invalid["responses"]["https://example.invalid/api?token=secret"]=json!({"status":200,"content_type":"text/plain","body":"hidden"});
        assert!(preview_translator(&file,invalid,&opts).is_err());
    }
    #[test]
    fn native_notification_projects_exact_scope_and_child_alias_before_worker_launch(){
        let node=match find_node(Path::new("node")){Ok(n)=>n,Err(e)=>{eprintln!("Node fixture unavailable: {e}");return;}};
        let td=tempfile::tempdir().unwrap();let registry=PluginRegistry::open(td.path().join("plugins")).unwrap();
        let xpi=td.path().join("scoped-notification.xpi");
        let manifest=r#"{"manifest_version":2,"name":"Scoped native notification fixture","version":"1.0","applications":{"zotero":{"id":"scoped-notification@lit.local"}}}"#;
        let mut library=Library::open(td.path().join("library")).unwrap();
        let mut visible_meta=Metadata::default();visible_meta.collections=vec!["Visible collection".into()];visible_meta.tags=vec!["Visible tag".into()];
        let visible=library.create_with_metadata("Visible parent",visible_meta).unwrap();
        let mut private_meta=Metadata::default();private_meta.collections=vec!["Private collection selection".into()];private_meta.tags=vec!["Private tag".into()];
        let private=library.create_with_metadata("Private parent",private_meta).unwrap();
        library.add_note(&visible,"Visible child").unwrap();library.add_note(&private,"Private child").unwrap();
        let owned_note=library.load(&visible).unwrap().notes[0].id.clone();
        let private_note=library.load(&private).unwrap().notes[0].id.clone();
        let expected=compat::numeric_alias(&format!("note:{visible}:{owned_note}"));
        let source=r#"
        let events=[];
        async function startup(){
            const items=Zotero.getActiveZoteroPane().getSelectedItems();
            if(items.length!==1||items[0].getField('title')!=='Visible parent'||Zotero.getActiveZoteroPane().getSelectedCollection()!==false)throw Error('private selection scope');
            const expected=__EXPECTED__;
            if(items[0].getNotes().length!==1||items[0].getNotes()[0]!==expected)throw Error('child alias');
            const parents=await Zotero.Items.getAll(1,true,false,true);
            const children=await Zotero.Items.getAll(1,false,false,true);
            const objects=await Zotero.Items.getAll(1,false,false,false);
            if(parents.length!==1||parents[0]!==items[0].id||children.length!==2||!children.includes(expected)||!children.includes(items[0].id)||objects.length!==2||objects.find(o=>o.id===expected)?.getNote()!=='Visible child')throw Error('typed bounded enumeration scope');
            let skipped;
            Zotero.Notifier.registerObserver({notify(action,type,ids){
                if(action!=='modify'||type!=='item'||ids.length!==1||ids[0]!==expected)throw Error('native scoped event identity');
                events.push('first');
                ids.push(1234);
                Zotero.Notifier.unregisterObserver(skipped);
                Zotero.Notifier.registerObserver({notify(){events.push('late');}},['item']);
            }},['item']);
            skipped=Zotero.Notifier.registerObserver({notify(){events.push('skipped');}},['item']);
            Zotero.Notifier.registerObserver({notify(action,type,ids){
                if(ids.length!==1||ids[0]!==expected)throw Error('observer mutated another observer payload');
                events.push('second');
            }},['item']);
            return 'started';
        }
        function shutdown(){if(events.join(',')!=='first,second')throw Error('native event observer order or duplicate delivery');}
        "#.replace("__EXPECTED__",&expected.to_string());
        package(&xpi,manifest,("bootstrap.js",&source)).unwrap();let installed=registry.install_xpi(&xpi).unwrap();
        let mut bridge=LibraryBridge::readonly(library.root()).unwrap().with_read_scope(vec![visible.clone()]).unwrap()
            .with_selection(vec![visible.clone(),private.clone()],Some("Private collection selection".into())).unwrap();
        let opts=RunOptions{node,policy:RuntimePolicy::TrustedUnsandboxed,..Default::default()};
        let context=bridge.bootstrap_context(&opts.permissions).unwrap();
        assert!(context["selectedCollection"].is_null());
        assert!(!context.to_string().contains("Private collection selection")&&!context.to_string().contains(&private));
        let result=registry.run_lifecycle(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts,
            LifecycleInvocation::Notification{action:"modify".into(),event_type:"note".into(),item_ids:vec![private_note.clone(),owned_note.clone(),owned_note.clone(),private.clone()]}).unwrap();
        assert_eq!(result.startup_result,json!({"startup":"started","notified":2}));
        assert!(!result.startup_result.to_string().contains(&private_note));
        let denied=registry.run_lifecycle(&installed.manifest.id,&installed.manifest.version,&mut bridge,&opts,
            LifecycleInvocation::Notification{action:"modify".into(),event_type:"note".into(),item_ids:vec![private_note.clone()]});
        assert!(denied.is_err());
        let no_read=RunOptions{permissions:BTreeSet::new(),..opts.clone()};
        assert!(registry.run_lifecycle(&installed.manifest.id,&installed.manifest.version,&mut bridge,&no_read,
            LifecycleInvocation::Notification{action:"modify".into(),event_type:"note".into(),item_ids:vec![owned_note]}).is_err());
        assert_eq!(bridge.project_notification("collection",&["Private collection selection".into(),"Visible collection".into()]).unwrap(),vec![("Visible collection".into(),compat::numeric_alias("collection:Visible collection"))]);
        assert_eq!(bridge.project_notification("tag",&["Private tag".into(),"Visible tag".into()]).unwrap(),vec![("Visible tag".into(),compat::numeric_alias("tag:Visible tag"))]);
    }

    #[test]
    fn explicit_install_notification_and_uninstall_hooks() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(_) => return,
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("hooks.xpi");
        let manifest = r#"{"manifest_version":2,"name":"Lifecycle fixture","version":"1.0","applications":{"zotero":{"id":"hooks@lit.local"}}}"#;
        let source = r#"function install(data,reason){return 'install:'+reason} function uninstall(data,reason){return 'uninstall:'+reason} function startup(){Zotero.Notifier.registerObserver({notify(action,type,ids){if(action!=='modify'||type!=='item'||typeof ids[0]!=='number')throw Error('wrong notification');}},['item']);return 'started'} function shutdown(){}"#;
        package(&xpi, manifest, ("bootstrap.js", source)).unwrap();
        let p = registry.install_xpi(&xpi).unwrap();
        let mut lib = Library::open(d.path().join("library")).unwrap();
        let id = lib.create("Committed item").unwrap();
        let mut bridge = LibraryBridge::readonly(lib.root()).unwrap();
        let opts = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            ..Default::default()
        };
        let install = registry
            .run_lifecycle(
                &p.manifest.id,
                &p.manifest.version,
                &mut bridge,
                &opts,
                LifecycleInvocation::InstallHook,
            )
            .unwrap();
        assert_eq!(install.startup_result, "install:5");
        let n = registry
            .run_lifecycle(
                &p.manifest.id,
                &p.manifest.version,
                &mut bridge,
                &opts,
                LifecycleInvocation::Notification {
                    action: "modify".into(),
                    event_type: "item".into(),
                    item_ids: vec![id],
                },
            )
            .unwrap();
        assert_eq!(n.startup_result["notified"], 1);
        let uninstall = registry
            .run_lifecycle(
                &p.manifest.id,
                &p.manifest.version,
                &mut bridge,
                &opts,
                LifecycleInvocation::UninstallHook,
            )
            .unwrap();
        assert_eq!(uninstall.startup_result, "uninstall:6");
    }
    #[test]
    fn persistent_private_prefs_and_synthetic_field_type_ids() {
        let node = match find_node(Path::new("node")) {
            Ok(p) => p,
            Err(_) => return,
        };
        let d = tempfile::tempdir().unwrap();
        let registry = PluginRegistry::open(d.path().join("plugins")).unwrap();
        let xpi = d.path().join("prefs.xpi");
        let manifest = r#"{"manifest_version":2,"name":"Preferences fixture","version":"1.0","applications":{"zotero":{"id":"prefs@lit.local"}}}"#;
        let script = r#"
          async function startup(){
            const key="extensions.fixture.counter";
            const old=Zotero.Prefs.get(key,true);
            let observed=null;const obs=Zotero.Prefs.registerObserver(key,v=>observed=v);
            Zotero.Prefs.set(key,old+1,true);if(observed!==old+1)throw Error("observer not called");
            Zotero.Prefs.unregisterObserver(obs);
            const title=Zotero.ItemFields.getID("title"),article=Zotero.ItemTypes.getID("journalArticle");
            const item=new Zotero.Item(article);item.setField(title,"Synthetic field fixture");
            if(item.itemTypeID!==article||item.getField(title)!=="Synthetic field fixture")throw Error("typed field/type alias broken");
            let denied=false;try{Zotero.DB.queryAsync("select * from items");}catch(e){denied=true;}if(!denied)throw Error("SQL was not denied");
            return {counter:old+1,field:Zotero.ItemFields.getName(title),type:Zotero.ItemTypes.getName(article)};
          } function shutdown(){}
        "#;
        let mut z = ZipWriter::new(File::create(&xpi).unwrap());
        for (name, data) in [
            ("manifest.json", manifest),
            ("bootstrap.js", script),
            ("prefs.js", "pref('extensions.fixture.counter', 4);"),
        ] {
            z.start_file(name, SimpleFileOptions::default()).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let p = registry.install_xpi(&xpi).unwrap();
        let lib = Library::open(d.path().join("library")).unwrap();
        let opts = RunOptions {
            node,
            policy: RuntimePolicy::TrustedUnsandboxed,
            ..Default::default()
        };
        let first = registry
            .run_readonly(&p.manifest.id, &p.manifest.version, lib.root(), &opts)
            .unwrap();
        assert_eq!(first.startup_result["counter"], 5);
        assert_eq!(first.startup_result["field"], "title");
        assert_eq!(first.startup_result["type"], "journalArticle");
        let second = registry
            .run_readonly(&p.manifest.id, &p.manifest.version, lib.root(), &opts)
            .unwrap();
        assert_eq!(second.startup_result["counter"], 6);
        assert!(lib.list().unwrap().is_empty());
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;
    use zip::{write::SimpleFileOptions, ZipWriter};

    #[test]
    fn owned_menu_registry_fresh_scoped_action_and_review_replay() -> Result<()> {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let selected=lib.create("Selected research")?;
        let private=lib.create("Private unrelated research")?;
        let registry=PluginRegistry::open(lib.root().join("device/plugins"))?;
        let xpi=td.path().join("menu-owned.xpi");
        let mut w=ZipWriter::new(File::create(&xpi)?);
        w.start_file("manifest.json",SimpleFileOptions::default())?;
        w.write_all(br#"{"manifest_version":2,"name":"Owned menu fixture","version":"1.0","applications":{"zotero":{"id":"menu-owned@lit.local"}}}"#)?;
        w.start_file("bootstrap.js",SimpleFileOptions::default())?;
        let source=r#"
        let registration;let called=0;
        async function startup(data){
          if(Zotero.getActiveZoteroPane().getSelectedItems().length===0){
            let privateDenied=false;try{await Zotero.Items.getAsync('__SELECTED__');}catch(_){privateDenied=true;}
            if(!privateDenied)throw Error('Discovery read permission leaked');
          }
          let bad=false;try{Zotero.MenuManager.registerMenu({menuID:'foreign',pluginID:'foreign@lit.local',target:'main/library/item',menus:[{menuType:'menuitem',label:'Bad',onCommand(){}}]});}catch(_){bad=true;}
          if(!bad)throw Error('accepted foreign authority');
          registration=Zotero.MenuManager.registerMenu({menuID:'research',pluginID:data.id,target:'main/library/item',menus:[
            {menuType:'menuitem',label:'Show selected title',onShowing(event,context){if(event.type!=='popupshowing'||context.items.length!==1)throw Error('must not discover with onShowing');context.setVisible(true);},async onCommand(event,context){
              if(++called!==1||event.type!=='command'||context.target!=='main/library/item'||context.items.length!==1)throw Error('incorrect native scope');
              if(context.items[0].nativeID!=='__SELECTED__')throw Error('wrong identity');
              let denied=false;try{await Zotero.Items.getAsync('__PRIVATE__');}catch(_){denied=true;}
              if(!denied&&Zotero.Items.get('__PRIVATE__'))throw Error('private item leaked');
              denied=false;try{context.items[0].setField('title','Forbidden');await context.items[0].saveTx();}catch(_){denied=true;}
              if(!denied)throw Error('write happened');
              Zotero.Prefs.set('ephemeral','not committed');
              return 'action:'+Zotero.getActiveZoteroPane().getSelectedItems()[0].getField('title');
            }},
            {menuType:'submenu',l10nID:'owned-submenu',menus:[{menuType:'menuitem',label:'Nested',onShowing(event,context){context.setEnabled(false);},onCommand(){return 'unexpected-disabled-invocation';}}]}
          ]});
          if(Zotero.Prefs.get('ephemeral')!==undefined)throw Error('preferences mutated by prior discovery');
          Zotero.Prefs.set('ephemeral','not committed');
        }
        function shutdown(){Zotero.MenuManager.unregisterMenu(registration);}
        "#.replace("__SELECTED__",&selected).replace("__PRIVATE__",&private);
        w.write_all(source.as_bytes())?;w.finish()?;
        let p=registry.install_xpi(&xpi)?;
        let id=&p.manifest.id;let version=&p.manifest.version;
        let node=find_node(Path::new("node")).expect("owned fixture requires actual Node");
        let discovery=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([UI_REGISTER.into()]),..Default::default()};
        let action=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([UI_REGISTER.into(),READ.into()]),..Default::default()};
        // Trusted owned-code fixture uses internal worker entrypoint only.
        // The production reviewed APIs below always reject that policy.
        assert!(registry.discover_menu_reviewed(&lib,id,version,&p.authority_sha256(),&discovery).is_err());
        let strict=RunOptions{policy:RuntimePolicy::SandboxRequired,..discovery.clone()};
        match registry.discover_menu_reviewed(&lib,id,version,&p.authority_sha256(),&strict){
            Ok(c)=>{assert_eq!(c.entries.len(),2);println!("Actual strict owned menu discovery passed");}
            Err(e)=>{println!("Actual strict owned menu discovery failed closed: {e:#}");assert!(registry.menu_catalog(&lib,id,version).is_err());}
        }

        let mut empty=LibraryBridge::readonly_scoped(lib.root(),vec![])?;
        let report=run_worker_plan(&p,&mut empty,&discovery,LifecycleInvocation::Startup,None,Some(preferences::PreferenceTxn::open(&registry.root,id)?),Some(&menu::WorkerPlan::Discover))?;
        let catalog:MenuCatalog=serde_json::from_value(report.startup_result)?;
        assert_eq!(catalog.entries.len(),2);
        assert_eq!(catalog.entries[0].id,"research.0");
        assert_eq!(catalog.entries[1].groups,vec!["[owned-submenu]"]);
        let mut scoped=LibraryBridge::readonly_scoped(lib.root(),vec![selected.clone()])?.with_selection(vec![selected.clone()],None)?;
        let report=run_worker_plan(&p,&mut scoped,&action,LifecycleInvocation::Startup,None,Some(preferences::PreferenceTxn::open(&registry.root,id)?),Some(&menu::WorkerPlan::Invoke{expected:catalog.clone(),entry_id:"research.0".into()}))?;
        // Callback modifies its draft locally, then fails saving. Original is unchanged.
        assert_eq!(report.startup_result,"action:Forbidden");
        assert_eq!(lib.load(&selected)?.title,"Selected research");
        assert_eq!(lib.load(&private)?.title,"Private unrelated research");
        let mut scoped=LibraryBridge::readonly_scoped(lib.root(),vec![selected.clone()])?.with_selection(vec![selected.clone()],None)?;
        assert!(run_worker_plan(&p,&mut scoped,&action,LifecycleInvocation::Startup,None,None,Some(&menu::WorkerPlan::Invoke{expected:catalog.clone(),entry_id:"research.1.0".into()})).is_err());

        let mut changed=catalog.clone();changed.entries[0].label="Different reviewed label".into();
        let mut scoped=LibraryBridge::readonly_scoped(lib.root(),vec![selected.clone()])?.with_selection(vec![selected.clone()],None)?;
        let mismatch=run_worker_plan(&p,&mut scoped,&action,LifecycleInvocation::Startup,None,None,Some(&menu::WorkerPlan::Invoke{expected:changed,entry_id:"research.0".into()})).unwrap_err();
        assert!(format!("{mismatch:#}").contains("menu registration changed"),"{mismatch:#}");
        // Fixture-only write of the verified catalog; production persists it
        // only after strict discovery and clean shutdown.
        menu::fixture_store_catalog(&registry,&p,&catalog)?;
        let r=registry.prepare_menu_action(&lib,id,version,"research.0",vec![selected.clone()])?;
        let r2=registry.prepare_menu_action(&lib,id,version,"research.0",vec![selected.clone()])?;
        assert_ne!(r.review_sha256,r2.review_sha256);
        let pending_text=fs::read_to_string(registry.version_dir(id,version)?.join("pending-menu-review-v1.json"))?;
        assert!(!pending_text.contains("Selected research")&&!pending_text.contains(&selected));
        assert!(pending_text.contains(&r2.review_sha256));

        assert!(registry.run_menu_reviewed(&lib,r.clone(),&r.review_sha256,node.clone()).is_err());
        let mut tampered=r2.clone();tampered.entry.label="Forged".into();
        assert!(registry.run_menu_reviewed(&lib,tampered,&r2.review_sha256,node.clone()).is_err());
        // Missing executable forces deterministic strict failure after
        // consuming the exact pending review; replay remains impossible.
        assert!(registry.run_menu_reviewed(&lib,r2.clone(),&r2.review_sha256,td.path().join("missing-node")).is_err());
        assert!(registry.run_menu_reviewed(&lib,r2.clone(),&r2.review_sha256,node).is_err());
        registry.uninstall(id,version)?;
        assert!(registry.menu_catalog(&lib,id,version).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod ui_provider_tests {
    use super::*;
    use zip::{write::SimpleFileOptions, ZipWriter};
    #[test]
    fn owned_ts_column_info_provider_exact_scoped_native_batch() -> Result<()> {
        let td=tempfile::tempdir()?;
        let mut lib=Library::open(td.path().join("library"))?;
        let a=lib.create("Alpha")?;
        let b=lib.create("Beta")?;
        let private=lib.create("Private")?;
        let registry=PluginRegistry::open(lib.root().join("device/plugins"))?;
        let xpi=td.path().join("owned-provider.xpi");
        let mut w=ZipWriter::new(File::create(&xpi)?);
        w.start_file("manifest.json",SimpleFileOptions::default())?;
        w.write_all(br#"{"manifest_version":2,"name":"Owned provider fixture","version":"1","lit_plugin":{"id":"provider@lit.local","entry":"bootstrap.ts","host_api_version":1,"permissions":["ui:register","bibliography:read"]}}"#)?;
        w.start_file("bootstrap.ts",SimpleFileOptions::default())?;
        let source=r#"
        let col:string, row:string, bad:string;
        async function startup(data:{id:string}){
          let rejected=false;
          try{await Zotero.ItemTreeManager.registerColumn({pluginID:'foreign',dataKey:'x',label:'X',dataProvider(){return 'bad';}});}catch(_){rejected=true;}
          if(!rejected)throw Error('foreign column');
          rejected=false;
          try{Zotero.ItemPaneManager.registerInfoRow({pluginID:data.id,rowID:'editable',label:'Bad',editable:true,onGetData(){return 'x';},onSetData(){}});}catch(_){rejected=true;}
          if(!rejected)throw Error('editable info row');
          col=await Zotero.ItemTreeManager.registerColumn({pluginID:data.id,dataKey:'reverse',label:'Reverse title',async dataProvider(item:any,key:string){
            if(key!=='reverse')throw Error('wrong key');
            let denied=false;try{await Zotero.Items.getAsync('__PRIVATE__');}catch(_){denied=true;}
            if(!denied)throw Error('private read');
            return item.getField('title').split('').reverse().join('');
          }});
          row=Zotero.ItemPaneManager.registerInfoRow({pluginID:data.id,rowID:'length',label:{l10nID:'owned-length'},position:'afterCreators',editable:false,onGetData({item,editable,tabType}:any){
            if(editable||tabType!=='library')throw Error('wrong native context');
            return item.getField('title').length;
          }});
          bad=await Zotero.ItemTreeManager.registerColumn({pluginID:data.id,dataKey:'bad',label:'Reject object',dataProvider(){return {html:'unsafe'};}});
        }
        async function shutdown(){await Zotero.ItemTreeManager.unregisterColumn(col);await Zotero.ItemTreeManager.unregisterColumn(bad);Zotero.ItemPaneManager.unregisterInfoRow(row);}
        "#.replace("__PRIVATE__",&private);
        w.write_all(source.as_bytes())?;w.finish()?;
        let p=registry.install_xpi(&xpi)?;
        let node=find_node(Path::new("node"))?;
        let discovery=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([UI_REGISTER.into()]),..Default::default()};
        let action=RunOptions{node:node.clone(),policy:RuntimePolicy::TrustedUnsandboxed,permissions:BTreeSet::from([UI_REGISTER.into(),READ.into()]),..Default::default()};
        assert!(registry.discover_menu_reviewed(&lib,&p.manifest.id,&p.manifest.version,&p.authority_sha256(),&discovery).is_err());
        let strict=RunOptions{policy:RuntimePolicy::SandboxRequired,..discovery.clone()};
        match registry.discover_menu_reviewed(&lib,&p.manifest.id,&p.manifest.version,&p.authority_sha256(),&strict){
          Ok(c)=>{assert_eq!(c.entries.len(),3);println!("Strict owned provider discovery passed");},
          Err(e)=>{println!("Strict owned provider discovery failed closed: {e:#}");assert!(registry.menu_catalog(&lib,&p.manifest.id,&p.manifest.version).is_err());}
        }
        let mut empty=LibraryBridge::readonly_scoped(lib.root(),vec![])?;
        let report=run_worker_plan(&p,&mut empty,&discovery,LifecycleInvocation::Startup,None,None,Some(&menu::WorkerPlan::Discover))?;
        let catalog:MenuCatalog=serde_json::from_value(report.startup_result)?;
        assert_eq!(catalog.version,2);
        assert_eq!(catalog.entries.iter().map(|e|e.id.as_str()).collect::<Vec<_>>(),vec!["column.bad","column.reverse","info.length"]);
        assert!(catalog.entries.iter().all(MenuEntry::is_value_provider));
        let ids=vec![b.clone(),a.clone()];
        for (entry,kind,values) in [("column.reverse","column",vec![json!("ateB"),json!("ahplA")]),("info.length","info_row",vec![json!(4),json!(5)])]{
          let mut scoped=LibraryBridge::readonly_scoped(lib.root(),ids.clone())?.with_selection(ids.clone(),None)?;
          let report=run_worker_plan(&p,&mut scoped,&action,LifecycleInvocation::Startup,None,None,Some(&menu::WorkerPlan::Invoke{expected:catalog.clone(),entry_id:entry.into()}))?;
          let batch:UiBatchResult=serde_json::from_value(report.startup_result)?;
          assert_eq!(batch.kind,kind);assert_eq!(batch.entry_id,entry);
          assert_eq!(batch.rows.iter().map(|r|r.unit_id.clone()).collect::<Vec<_>>(),ids);
          assert_eq!(batch.rows.iter().map(|r|r.value.clone()).collect::<Vec<_>>(),values);
          assert_eq!(batch.rows[0].revision,lib.load(&b)?.revision);
        }
        let mut scope=LibraryBridge::readonly_scoped(lib.root(),ids.clone())?.with_selection(ids.clone(),None)?;
        assert!(run_worker_plan(&p,&mut scope,&action,LifecycleInvocation::Startup,None,None,Some(&menu::WorkerPlan::Invoke{expected:catalog.clone(),entry_id:"column.bad".into()})).is_err());
        // Native result validator independently rejects forged identities/objects
        // or wrong cardinality. The JS result can't supply native row identities.
        let plan=menu::WorkerPlan::Invoke{expected:catalog.clone(),entry_id:"column.reverse".into()};
        let ctx=json!({"selection":[{"nativeID":a,"revision":1}]});
        for bad in [json!([]),json!([{"id":private,"value":"fake"}]),json!(["x\n"]),json!(["x".repeat(513)])]{
            assert!(menu::bind_result(&plan,bad,&ctx).is_err());
        }
        assert_eq!(lib.load(&a)?.title,"Alpha");
        assert_eq!(lib.load(&b)?.title,"Beta");
        assert_eq!(lib.load(&private)?.title,"Private");
        Ok(())
    }
}
