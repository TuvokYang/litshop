//! File-level synchronization of closed, immutable snapshots of a single
//! literature unit. Files unchanged relative to the authenticated predecessor
//! retain their unit-local file version. A strong ETag/length HEAD check is
//! sufficient to reuse a previously authenticated chunk; no media GET or PUT
//! body is sent when it is unchanged.
use super::relocation::{CompactionObjectId, UnitResolver};
use super::*;
use reqwest::header::CONTENT_LENGTH;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const DIR_HEAD: &str = "DIRHEAD.enc";
pub(super) const DIR_CONTEXT: &str = "DIRECTORY-HEAD";
const MAX_TREE_ENTRIES: usize = 100_000;
const MAX_PATH_BYTES: usize = 4096;

pub const ORGANIZATION_CONTROL_UNIT_ID: &str = "00000000-0000-4000-8000-000000000001";
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnitTransportKind {
    PackedV2,
    OrganizationControl,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnitTransportDescriptor {
    pub kind: UnitTransportKind,
    pub tombstone: bool,
}
pub(super) fn validate_transport(
    unit: &str,
    descriptor: Option<&UnitTransportDescriptor>,
) -> Result<()> {
    match descriptor {
        Some(d) if d.kind == UnitTransportKind::OrganizationControl => ensure!(
            unit == ORGANIZATION_CONTROL_UNIT_ID && !d.tombstone,
            "invalid organization control identity/tombstone"
        ),
        _ => ensure!(
            unit != ORGANIZATION_CONTROL_UNIT_ID,
            "reserved organization control ID cannot be ordinary unit"
        ),
    }
    Ok(())
}
pub(super) fn appendable_pack_path(path: &str) -> bool {
    matches!(
        path,
        "unit.meta"
            | "unit.head"
            | "organization.meta"
            | "organization.head"
            | "organization.control"
    )
}
fn is_false(value: &bool) -> bool {
    !*value
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct DirectChunkLocator {
    pub container_id: String,
    pub container_wire_bytes: u64,
    pub container_sha256: String,
    pub container_etag: String,
    pub position: u64,
    pub wire_bytes: u64,
    pub ciphertext_sha256: String,
}
impl DirectChunkLocator {
    pub(super) fn validate(&self, length: u64) -> Result<()> {
        validate_plan(&self.container_id)?;
        validate_sha(&self.container_sha256)?;
        validate_sha(&self.ciphertext_sha256)?;
        strong_tag(&self.container_etag)?;
        ensure!(
            self.container_wire_bytes > 0
                && self.container_wire_bytes <= 64 * 1024 * 1024
                && self.wire_bytes
                    == length
                        .checked_add(ENVELOPE_OVERHEAD as u64)
                        .context("direct record overflow")?
                && self
                    .position
                    .checked_add(self.wire_bytes)
                    .is_some_and(|end| end <= self.container_wire_bytes),
            "invalid direct container locator"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryChunk {
    pub index: u64,
    pub offset: u64,
    pub length: u64,
    pub sha256: String,
    /// Validator observed on the same GET whose ciphertext was authenticated.
    pub remote_etag: String,
    /// V2 immutable segment may belong to an older unit-local file plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segment_plan_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_locator: Option<DirectChunkLocator>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryFile {
    pub relative_path: String,
    pub file_plan_id: String,
    pub size: u64,
    pub sha256: String,
    pub chunk_size: usize,
    pub chunks: Vec<DirectoryChunk>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub segmented: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DirectoryManifest {
    pub format_version: u32,
    pub unit_id: String,
    pub plan_id: String,
    pub parent_plan_id: Option<String>,
    pub parent_manifest_sha256: Option<String>,
    pub tree_sha256: String,
    pub directories: Vec<String>,
    pub files: Vec<DirectoryFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<UnitTransportDescriptor>,
}

/// An issue found by full-content remote verification; no automatic repair.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteChunkIssue {
    pub chunk_index: Option<u64>,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteFileIntegrity {
    pub relative_path: String,
    pub expected_size: u64,
    pub expected_sha256: String,
    pub verified_bytes: u64,
    pub verified_chunks: u64,
    #[serde(default)]
    pub relocated_chunks: u64,
    pub content_verified: bool,
    pub validator_matches: bool,
    pub issues: Vec<RemoteChunkIssue>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemoteScrubReport {
    pub unit_id: String,
    pub plan_id: String,
    pub tree_sha256: String,
    /// Health of this exact checked revision, not an assertion that no remote
    /// HEAD change happened while the scan was in progress.
    pub healthy: bool,
    pub verified_bytes: u64,
    pub files: Vec<RemoteFileIntegrity>,
    pub head_still_current: Option<bool>,
    pub head_check_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryFile {
    pub relative_path: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Tree {
    directories: Vec<String>,
    files: Vec<InventoryFile>,
}
impl Tree {
    fn digest(&self) -> Result<String> {
        Ok(sha(&serde_json::to_vec(self)?))
    }
    fn from_manifest(m: &DirectoryManifest) -> Self {
        Self {
            directories: m.directories.clone(),
            files: m
                .files
                .iter()
                .map(|f| InventoryFile {
                    relative_path: f.relative_path.clone(),
                    size: f.size,
                    sha256: f.sha256.clone(),
                })
                .collect(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
enum FileProgress {
    InFlight { plan_id: String, chunk_size: usize },
    Complete(DirectoryFile),
}
#[derive(Debug, Serialize, Deserialize)]
struct TreeJournal {
    format_version: u32,
    server: String,
    unit_id: String,
    tree_sha256: String,
    plan_id: String,
    predecessor: Head,
    baseline_etag: String,
    #[serde(default)]
    repair_paths: Vec<String>,
    /// Ordinary data PUT 413 advisory only. No remote format changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    learned_chunk_ceiling:Option<usize>,
    progress: BTreeMap<String, FileProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transport: Option<UnitTransportDescriptor>,
}

pub(super) fn valid_relative(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty() && path.len() <= MAX_PATH_BYTES,
        "invalid relative path length"
    );
    let mut depth = 0;
    for segment in path.split('/') {
        depth += 1;
        ensure!(depth <= 128, "relative path nested too deeply");
        ensure!(
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment.len() <= 255
                && !segment.ends_with('.')
                && !segment.ends_with(' ')
                && !segment.chars().any(|c| c.is_control()
                    || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')),
            "unsafe/non-portable file path: {path}"
        );
        let stem = segment
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end_matches(' ')
            .to_ascii_uppercase();
        let reserved = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(
                stem.get(3..),
                Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
            );
        ensure!(!reserved, "Windows reserved filename in {path}");
    }
    Ok(())
}

fn join_relative(root: &Path, path: &str) -> Result<PathBuf> {
    valid_relative(path)?;
    let mut result = root.to_path_buf();
    for segment in path.split('/') {
        result.push(segment);
    }
    Ok(result)
}

fn is_link_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
fn check_inventory_metadata(root: &Path, tree: &Tree) -> Result<()> {
    let root_meta = fs::symlink_metadata(root)?;
    ensure!(
        root_meta.is_dir() && !is_link_or_reparse(&root_meta),
        "unit source must be a real directory"
    );
    for d in &tree.directories {
        let meta = fs::symlink_metadata(join_relative(root, d)?)?;
        ensure!(
            meta.is_dir() && !is_link_or_reparse(&meta),
            "invalid unit directory: {d}"
        );
    }
    for f in &tree.files {
        let meta = fs::symlink_metadata(join_relative(root, &f.relative_path)?)?;
        ensure!(
            meta.is_file() && !is_link_or_reparse(&meta) && meta.len() == f.size,
            "inventory file missing, changed length or nonregular: {}",
            f.relative_path
        );
    }
    Ok(())
}
fn tree_from_inventory(files: &[InventoryFile]) -> Result<Tree> {
    ensure!(
        files.len() <= MAX_TREE_ENTRIES,
        "inventory exceeds entry limit"
    );
    let mut files = files.to_vec();
    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let mut directories = BTreeSet::new();
    for f in &files {
        valid_relative(&f.relative_path)?;
        let mut parent = f.relative_path.as_str();
        while let Some((d, _)) = parent.rsplit_once('/') {
            directories.insert(d.to_owned());
            parent = d;
            ensure!(
                directories.len().saturating_add(files.len()) <= MAX_TREE_ENTRIES,
                "inventory exceeds entry limit"
            );
        }
    }
    let tree = Tree {
        directories: directories.into_iter().collect(),
        files,
    };
    validate_tree(&tree)?;
    Ok(tree)
}

/// Canonical digest of a closed native inventory (relative paths, sizes,
/// committed file SHA-256 and inferred parent directories).
pub fn inventory_tree_sha256(inventory: &[InventoryFile]) -> Result<String> {
    tree_from_inventory(inventory)?.digest()
}

fn validate_tree(tree: &Tree) -> Result<()> {
    ensure!(
        tree.directories.len().saturating_add(tree.files.len()) <= MAX_TREE_ENTRIES,
        "directory exceeds supported entry count"
    );
    let mut names = BTreeSet::new();
    let mut directories = BTreeSet::new();
    let mut prev = "";
    for path in &tree.directories {
        valid_relative(path)?;
        ensure!(
            prev < path.as_str() && names.insert(path.to_lowercase()),
            "duplicate or unsorted directory"
        );
        if let Some((parent, _)) = path.rsplit_once('/') {
            ensure!(
                directories.contains(parent),
                "directory has no declared parent: {path}"
            );
        }
        directories.insert(path.as_str());
        prev = path.as_str();
    }
    prev = "";
    for f in &tree.files {
        valid_relative(&f.relative_path)?;
        validate_sha(&f.sha256)?;
        ensure!(
            prev < f.relative_path.as_str() && names.insert(f.relative_path.to_lowercase()),
            "duplicate or conflicting file path: {}",
            f.relative_path
        );
        if let Some((parent, _)) = f.relative_path.rsplit_once('/') {
            ensure!(
                directories.contains(parent),
                "file has no declared directory: {}",
                f.relative_path
            );
        }
        prev = &f.relative_path;
    }
    Ok(())
}
pub(super) fn strong_tag(tag: &str) -> Result<()> {
    ensure!(
        tag.starts_with('"')
            && tag.ends_with('"')
            && tag.len() >= 2
            && !tag[1..tag.len() - 1].contains('"')
            && !tag.chars().any(|c| c.is_control()),
        "invalid strong ETag"
    );
    Ok(())
}
pub(super) fn segment_plan<'a>(file: &'a DirectoryFile, chunk: &'a DirectoryChunk) -> &'a str {
    chunk
        .segment_plan_id
        .as_deref()
        .unwrap_or(&file.file_plan_id)
}
fn validate_file(f: &DirectoryFile) -> Result<()> {
    valid_relative(&f.relative_path)?;
    validate_plan(&f.file_plan_id)?;
    validate_sha(&f.sha256)?;
    ensure!(
        (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&f.chunk_size),
        "invalid file chunk size"
    );
    let n = if f.size == 0 {
        0
    } else {
        1 + (f.size - 1) / f.chunk_size as u64
    };
    ensure!(f.chunks.len() <= MAX_TREE_ENTRIES, "too many file segments");
    if !f.segmented {
        ensure!(f.chunks.len() as u64 == n, "missing or extra file chunks");
    } else {
        ensure!(
            appendable_pack_path(&f.relative_path),
            "only exact packed metadata paths may be segmented"
        );
    }
    let mut offset = 0;
    for (i, c) in f.chunks.iter().enumerate() {
        ensure!(
            c.index == i as u64 && c.offset == offset,
            "invalid file chunk ordering"
        );
        ensure!(offset <= f.size, "file segment offset overflow");
        let length = if f.segmented {
            ensure!(
                c.length > 0 && c.length <= MAX_CHUNK_SIZE as u64 && c.length <= f.size - offset,
                "invalid variable segment length"
            );
            if let Some(plan) = &c.segment_plan_id {
                validate_plan(plan)?;
            }
            c.length
        } else {
            ensure!(
                c.segment_plan_id.is_none(),
                "legacy fixed chunks cannot refer to other plans"
            );
            let expected = (f.size - offset).min(f.chunk_size as u64);
            ensure!(c.length == expected, "wrong chunk length");
            expected
        };
        validate_sha(&c.sha256)?;
        if let Some(locator) = &c.direct_locator {
            ensure!(
                f.segmented && c.remote_etag.is_empty(),
                "direct locator cannot pretend to have an original ETag"
            );
            locator.validate(c.length)?;
        } else {
            strong_tag(&c.remote_etag)?;
        }
        offset += length;
    }
    ensure!(offset == f.size, "incomplete file plan");
    if f.size == 0 {
        ensure!(f.sha256 == sha(&[]), "invalid empty file hash");
    }
    Ok(())
}
pub(super) fn validate_manifest(m: &DirectoryManifest, unit: &str, plan: &str) -> Result<()> {
    ensure!(
        ((m.format_version == 1 && m.transport.is_none())
            || (matches!(m.format_version, 2 | 3) && m.transport.is_some()))
            && m.unit_id == unit
            && m.plan_id == plan,
        "wrong directory manifest identity/version"
    );
    validate_unit(unit)?;
    validate_transport(unit, m.transport.as_ref())?;
    ensure!(
        m.format_version == 3
            || !m
                .files
                .iter()
                .flat_map(|f| &f.chunks)
                .any(|c| c.direct_locator.is_some()),
        "direct locator requires manifest v3"
    );
    // Validate all direct locators in this exact manifest, including identity
    // consistency and non-overlapping record slices of each container.
    let mut containers: BTreeMap<String, (u64, String, String, Vec<(u64, u64)>)> = BTreeMap::new();
    for c in m.files.iter().flat_map(|f| &f.chunks) {
        if let Some(l) = &c.direct_locator {
            l.validate(c.length)?;
            let v = containers.entry(l.container_id.clone()).or_insert((
                l.container_wire_bytes,
                l.container_sha256.clone(),
                l.container_etag.clone(),
                vec![],
            ));
            ensure!(
                v.0 == l.container_wire_bytes
                    && v.1 == l.container_sha256
                    && v.2 == l.container_etag,
                "direct container identity conflict"
            );
            v.3.push((l.position, l.position + l.wire_bytes));
        }
    }
    for (_, (_, _, _, mut slices)) in containers {
        slices.sort_unstable();
        ensure!(
            slices.windows(2).all(|w| w[0].1 <= w[1].0),
            "overlapping direct container records"
        );
    }

    validate_plan(plan)?;
    validate_sha(&m.tree_sha256)?;
    if let Some(transport) = &m.transport {
        match transport.kind {
            UnitTransportKind::PackedV2 => ensure!(
                m.files
                    .iter()
                    .any(|f| f.relative_path == "unit.meta" && f.segmented)
                    && m.files
                        .iter()
                        .any(|f| f.relative_path == "unit.head" && f.segmented),
                "packed unit missing segmented metadata/head"
            ),
            UnitTransportKind::OrganizationControl => ensure!(
                m.files.len() == 1
                    && m.files[0].relative_path == "organization.control"
                    && m.files[0].segmented
                    && m.directories.is_empty(),
                "organization control must contain only its self-contained control pack"
            ),
        }
    }
    match (&m.parent_plan_id, &m.parent_manifest_sha256) {
        (None, None) => (),
        (Some(p), Some(h)) => {
            validate_plan(p)?;
            validate_sha(h)?;
            ensure!(p != plan, "self-referential revision");
        }
        _ => bail!("invalid predecessor"),
    }
    let tree = Tree::from_manifest(m);
    validate_tree(&tree)?;
    ensure!(
        tree.digest()? == m.tree_sha256,
        "directory tree digest mismatch"
    );
    let mut ids = BTreeSet::new();
    for f in &m.files {
        validate_file(f)?;
        ensure!(
            !f.segmented || m.transport.is_some(),
            "V1 manifest cannot contain segmented files"
        );
        ensure!(
            ids.insert(f.file_plan_id.as_str()),
            "shared file-plan ID within one revision"
        );
    }
    Ok(())
}

/// Strict traversal for a private, core-verified snapshot. Symbolic links,
/// junctions exposed as links, devices and non-Unicode/unsafe file names are
/// rejected. Directories (including empty ones) are part of the fingerprint.
pub(super) fn verified_stage_inventory(root: &Path) -> Result<Vec<InventoryFile>> {
    Ok(scan_tree(root)?.files)
}

fn scan_tree(root: &Path) -> Result<Tree> {
    scan_tree_impl(root, true)
}
fn scan_tree_structure(root: &Path) -> Result<Tree> {
    scan_tree_impl(root, false)
}
fn scan_tree_impl(root: &Path, hash_contents: bool) -> Result<Tree> {
    fn walk(
        root: &Path,
        current: &Path,
        tree: &mut Tree,
        depth: usize,
        hash_contents: bool,
    ) -> Result<()> {
        ensure!(depth <= 128, "directory nested too deeply");
        for entry in fs::read_dir(current)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            let ty = meta.file_type();
            ensure!(
                !is_link_or_reparse(&meta),
                "symlink forbidden in unit directory: {}",
                path.display()
            );
            let relative = path.strip_prefix(root)?;
            let components = relative
                .components()
                .map(|part| part.as_os_str().to_str().context("non-Unicode filename"))
                .collect::<Result<Vec<_>>>()?;
            let relative = components.join("/");
            valid_relative(&relative)?;
            ensure!(
                tree.directories.len().saturating_add(tree.files.len()) < MAX_TREE_ENTRIES,
                "directory exceeds supported entry count"
            );
            if ty.is_dir() {
                tree.directories.push(relative);
                walk(root, &path, tree, depth + 1, hash_contents)?;
            } else if ty.is_file() {
                let (size, sha256) = if hash_contents {
                    file_digest(&path)?
                } else {
                    (meta.len(), sha(&[]))
                };
                tree.files.push(InventoryFile {
                    relative_path: relative,
                    size,
                    sha256,
                });
            } else {
                bail!("non-regular file in unit directory: {}", path.display());
            }
        }
        Ok(())
    }
    let meta = fs::symlink_metadata(root)?;
    ensure!(
        meta.is_dir() && !is_link_or_reparse(&meta),
        "unit source must be a real directory"
    );
    let mut tree = Tree {
        directories: vec![],
        files: vec![],
    };
    walk(root, root, &mut tree, 0, hash_contents)?;
    tree.directories.sort();
    tree.files
        .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    validate_tree(&tree)?;
    Ok(tree)
}
fn file_matches(f: &DirectoryFile, p: &InventoryFile) -> bool {
    f.relative_path == p.relative_path && f.size == p.size && f.sha256 == p.sha256
}

fn journal_aad(unit: &str) -> String {
    aad(unit, "DIRECTORY-journal")
}
fn persist_journal(path: &Path, j: &TreeJournal, key: &dyn WireKey) -> Result<()> {
    let plain = serde_json::to_vec(j)?;
    ensure!(
        plain.len() <= MAX_MANIFEST_SIZE,
        "directory journal exceeds limit"
    );
    let encrypted = seal(key, &journal_aad(&j.unit_id), &plain)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.as_file_mut().write_all(&encrypted)?;
    tmp.as_file_mut().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn load_journal(path: &Path, unit: &str, key: &dyn WireKey) -> Result<Option<TreeJournal>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.is_file() && !is_link_or_reparse(&metadata),
                "directory journal must be a regular file"
            );
            ensure!(
                metadata.len() <= (MAX_MANIFEST_SIZE + ENVELOPE_OVERHEAD) as u64,
                "journal exceeds size limit"
            );
            let plain = unseal(key, &journal_aad(unit), &fs::read(path)?)?;
            let journal: TreeJournal =
                serde_json::from_slice(&plain).context("invalid directory journal")?;
            Ok(Some(journal))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn part_name(index: u64) -> String {
    format!("{index:012}.part.enc")
}
pub(super) fn part_aad(unit: &str, plan: &str, path: &str, index: u64, offset: u64) -> String {
    // Hash the canonical relative path to avoid ambiguous delimited strings.
    aad(
        unit,
        &format!(
            "DIRECTORY-file/{plan}/{}/{index}:{offset}",
            sha(path.as_bytes())
        ),
    )
}
pub(super) fn revision_aad(unit: &str, plan: &str) -> String {
    aad(unit, &format!("DIRECTORY-revision/{plan}"))
}

impl DavClient {
    fn prepare_directory_unit(&self, unit: &str) -> Result<()> {
        validate_unit(unit)?;
        self.probe_webdav_write_capabilities()?;
        self.mkcol(&["units"])?;
        self.mkcol(&["units", unit])?;
        self.mkcol(&["units", unit, "files"])?;
        self.mkcol(&["units", unit, "revisions"])?;
        Ok(())
    }
    pub(super) fn read_dir_manifest(
        &self,
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        let resolver = self.unit_resolver(unit, key)?;
        self.read_dir_manifest_resolved(unit, head, key, &resolver)
    }
    pub(super) fn read_dir_manifest_resolved(
        &self,
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
        resolver: &UnitResolver<'_>,
    ) -> Result<DirectoryManifest> {
        ensure!(
            head.format_version == 1 || resolver.has_map(),
            "version-gated unit missing authenticated relocation map"
        );
        ensure!(
            head.format_version < 3 || resolver.map_version() + 1 >= head.format_version,
            "gate3 unit missing paged authenticated map"
        );
        let plan = head
            .plan_id
            .as_deref()
            .context("no published directory revision")?;
        validate_plan(plan)?;
        let digest = head
            .manifest_sha256
            .as_deref()
            .context("directory HEAD digest missing")?;
        let object = CompactionObjectId::manifest(plan, digest);
        let bytes = resolver
            .get(&object, MAX_MANIFEST_SIZE + ENVELOPE_OVERHEAD)?
            .context("directory revision manifest missing")?
            .bytes;
        let plain = unseal(key, &revision_aad(unit, plan), &bytes)?;
        ensure!(
            head.manifest_sha256.as_deref() == Some(sha(&plain).as_str()),
            "directory revision digest differs from HEAD"
        );
        let manifest: DirectoryManifest = serde_json::from_slice(&plain)?;
        validate_manifest(&manifest, unit, plan)?;
        Ok(manifest)
    }

    /// Authenticate the currently published file-level revision. This does not
    /// fetch any media payloads. Its plan_id is the expected predecessor for
    /// an explicitly approved change to a nonempty remote unit.
    pub fn read_remote_unit_manifest(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<Option<DirectoryManifest>> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        match self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)? {
            Some((head, _)) if head.plan_id.is_some() => {
                self.read_dir_manifest(unit, &head, key).map(Some)
            }
            _ => Ok(None),
        }
    }

    pub(super) fn get_tagged(
        &self,
        path: &[&str],
        max: usize,
    ) -> Result<Option<(Vec<u8>, String)>> {
        let mut last = None;
        for attempt in 0..3 {
            match self.request(Method::GET, path)?.send() {
                Ok(r) if r.status() == StatusCode::NOT_FOUND => return Ok(None),
                Ok(r) if r.status() == StatusCode::OK => {
                    let tag = etag(r.headers())?;
                    strong_tag(&tag)?;
                    match read_bounded(r, max) {
                        Ok(data) => return Ok(Some((data, tag))),
                        Err(e) => last = Some(e),
                    }
                }
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS =>
                {
                    last = Some(anyhow!("GET file chunk failed with {}", r.status()))
                }
                Ok(r) => bail!("GET file chunk failed with {}", r.status()),
                Err(e) => last = Some(anyhow!(e)),
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
        Err(last.unwrap_or_else(|| anyhow!("GET file chunk failed")))
    }

    /// Conditional creation of a new immutable encrypted chunk. The strong
    /// ETag recorded in the manifest is obtained on the same GET that checks
    /// the ciphertext, never from an unauthenticated PUT response.
    fn put_tagged(
        &self,
        path: &[&str],
        associated: &str,
        plain: &[u8],
        key: &dyn WireKey,
    ) -> std::result::Result<String, PartFailure> {
        let max = plain
            .len()
            .checked_add(ENVELOPE_OVERHEAD)
            .context("chunk length overflow")?;
        let verify = |data: Vec<u8>, tag: String| match unseal(key, associated, &data) {
            Ok(decoded) if decoded == plain => Ok(tag),
            _ => Err(PartFailure::Collision),
        };
        if let Some((data, tag)) = self.get_tagged(path, max)? {
            return verify(data, tag);
        }
        let mut last = None;
        for attempt in 0..3 {
            let encrypted = seal(key, associated, plain)?;
            match self
                .request(Method::PUT, path)?
                .header(IF_NONE_MATCH, "*")
                .body(encrypted)
                .send()
            {
                Ok(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                    return Err(PartFailure::TooLarge)
                }
                Ok(r)
                    if r.status().is_success() || r.status() == StatusCode::PRECONDITION_FAILED =>
                {
                    last = Some(anyhow!("file chunk PUT not yet confirmed"))
                }
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS =>
                {
                    last = Some(anyhow!("file chunk PUT failed with {}", r.status()))
                }
                Ok(r) => return Err(anyhow!("file chunk PUT failed with {}", r.status()).into()),
                Err(e) => last = Some(anyhow!(e)),
            }
            match self.get_tagged(path, max) {
                Ok(Some((data, tag))) => return verify(data, tag),
                Ok(None) => (),
                Err(e) => last = Some(e),
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
        Err(last
            .unwrap_or_else(|| anyhow!("file chunk PUT failed"))
            .into())
    }

    /// Metadata-only verification of previously authenticated immutable
    /// chunks. Missing/changed validators cause the affected file to get a new
    /// plan; a network/auth failure stops transfer instead of guessing.
    fn remote_file_intact_resolved(
        &self,
        unit: &str,
        f: &DirectoryFile,
        resolver: &UnitResolver<'_>,
    ) -> Result<bool> {
        validate_file(f)?;
        for c in &f.chunks {
            if let Some(intact) = resolver.mapped_intact(&CompactionObjectId::chunk(f, c))? {
                if !intact {
                    return Ok(false);
                }
                continue;
            }
            let path = part_name(c.index);
            let r = self
                .request(
                    Method::HEAD,
                    &["units", unit, "files", segment_plan(f, c), &path],
                )?
                .header(IF_MATCH, HeaderValue::from_str(&c.remote_etag)?)
                .send()?;
            if r.status() == StatusCode::NOT_FOUND || r.status() == StatusCode::PRECONDITION_FAILED
            {
                return Ok(false);
            }
            ensure!(
                r.status() == StatusCode::OK,
                "HEAD file chunk failed with {}; directory sync requires HEAD support",
                r.status()
            );
            let tag = etag(r.headers())?;
            let size = r
                .headers()
                .get(CONTENT_LENGTH)
                .context("HEAD response missing Content-Length")?
                .to_str()?
                .parse::<u64>()?;
            if tag != c.remote_etag || size != c.length + ENVELOPE_OVERHEAD as u64 {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Bounded read-only validators. Partition deterministically, join every
    /// worker before returning, and never mutate journal or HEAD in workers.
    pub(super) fn validate_remote_files(
        &self,
        unit: &str,
        files: &[DirectoryFile],
        key: &dyn WireKey,
    ) -> Result<()> {
        let resolver = self.unit_resolver(unit, key)?;
        self.validate_remote_files_resolved(unit, files, &resolver)
    }
    fn validate_remote_files_resolved(
        &self,
        unit: &str,
        files: &[DirectoryFile],
        resolver: &UnitResolver<'_>,
    ) -> Result<()> {
        const WORKERS: usize = 4;
        if files.is_empty() {
            return Ok(());
        }
        let batch = files.len().div_ceil(WORKERS);
        std::thread::scope(|scope| -> Result<()> {
            let jobs: Vec<_> = files
                .chunks(batch)
                .map(|group| {
                    scope.spawn(move || -> Result<()> {
                        for file in group {
                            ensure!(
                                self.remote_file_intact_resolved(unit, file, resolver)?,
                                "remote candidate file missing or changed for {unit}: {}",
                                file.relative_path
                            );
                        }
                        Ok(())
                    })
                })
                .collect();
            let mut result = Ok(());
            for job in jobs {
                let next = job
                    .join()
                    .map_err(|_| anyhow!("remote validation worker panicked"))
                    .and_then(|v| v);
                if result.is_ok() {
                    result = next;
                }
            }
            result
        })
    }

    /// Ordinary gated v3 sync combines small exact append-only pack tails
    /// into one immutable container. Candidate ID is the durable directory
    /// journal plan ID. If ACK is lost, authenticate every existing slot
    /// against the reviewed local plaintext, never overwrite or invent an ETag.
    fn direct_tail_group(
        &self,
        unit: &str,
        root: &Path,
        tree: &Tree,
        prior: &BTreeMap<&str, &DirectoryFile>,
        journal: &TreeJournal,
        key: &dyn WireKey,
        resolver: &UnitResolver<'_>,
    ) -> Result<Option<Vec<DirectoryFile>>> {
        if journal.predecessor.format_version < 3
            || journal.transport.is_none()
            || !journal.repair_paths.is_empty()
        {
            return Ok(None);
        }
        const TARGET: u64 = 8 * 1024 * 1024;
        let mut items = Vec::<(DirectoryFile, Vec<u8>)>::new();
        let mut total = 0u64;
        for f in tree
            .files
            .iter()
            .filter(|f| appendable_pack_path(&f.relative_path))
        {
            let Some(old) = prior.get(f.relative_path.as_str()).copied() else {
                return Ok(None);
            };
            if file_matches(old, f) {
                continue;
            }
            // If a previous run committed per-file progress, preserve that
            // exact choice. Group commit writes progress for all files at once.
            if journal.progress.contains_key(&f.relative_path) {
                return Ok(None);
            }
            if !old.segmented || f.size <= old.size {
                return Ok(None);
            }
            let tail = f.size - old.size;
            total = total
                .checked_add(tail + ENVELOPE_OVERHEAD as u64)
                .context("tail size overflow")?;
            if total > TARGET {
                return Ok(None);
            }
            if !self.remote_file_intact_resolved(unit, old, resolver)? {
                return Ok(None);
            }
            let path = join_relative(root, &f.relative_path)?;
            let meta = fs::symlink_metadata(&path)?;
            ensure!(
                meta.is_file() && !is_link_or_reparse(&meta) && meta.len() == f.size,
                "local pack changed"
            );
            let mut input = File::open(&path)?;
            let mut whole = Sha256::new();
            for c in &old.chunks {
                let mut bytes = vec![0u8; usize::try_from(c.length)?];
                input.read_exact(&mut bytes)?;
                if sha(&bytes) != c.sha256 {
                    return Ok(None);
                }
                whole.update(&bytes);
            }
            if hex::encode(whole.clone().finalize()) != old.sha256 {
                return Ok(None);
            }
            let mut body = vec![0u8; tail as usize];
            input.read_exact(&mut body)?;
            whole.update(&body);
            ensure!(
                input.read(&mut [0u8; 1])? == 0 && hex::encode(whole.finalize()) == f.sha256,
                "local pack changed during direct grouping"
            );
            let chunks = old
                .chunks
                .iter()
                .map(|c| {
                    let mut c = c.clone();
                    c.segment_plan_id = Some(segment_plan(old, &c).to_owned());
                    c
                })
                .collect::<Vec<_>>();
            // Each logical file/segment plan remains distinct despite
            // sharing a physical container. Derive a stable UUID from the
            // durable random directory candidate and exact path, domain
            // separated from the container ID and prior file plans.
            let plan_digest = Sha256::digest(
                format!(
                    "LIT-DIRECT-FILE-PLAN-V1/{}/{}",
                    journal.plan_id, f.relative_path
                )
                .as_bytes(),
            );
            let plan_bytes: [u8; 16] = plan_digest[..16].try_into().expect("digest prefix");
            let file_plan_id = Uuid::from_bytes(plan_bytes).to_string();
            items.push((
                DirectoryFile {
                    relative_path: f.relative_path.clone(),
                    file_plan_id,
                    size: f.size,
                    sha256: f.sha256.clone(),
                    chunk_size: old.chunk_size,
                    chunks,
                    segmented: true,
                },
                body,
            ));
        }
        if items.is_empty() {
            return Ok(None);
        }
        let id = journal.plan_id.as_str();
        self.mkcol(&["units", unit, "storage", "v3", "containers"])?;
        let path = super::relocation::container_path(unit, id);
        let existing = self.get_tagged(&path, total as usize)?;
        let (wire, tag) = if let Some((wire, tag)) = existing {
            ensure!(
                wire.len() as u64 == total,
                "direct container candidate collision"
            );
            (wire, tag)
        } else {
            let mut wire = Vec::with_capacity(total as usize);
            for (f, body) in &items {
                let offset = f.size - body.len() as u64;
                wire.extend(seal(
                    key,
                    &part_aad(
                        unit,
                        &f.file_plan_id,
                        &f.relative_path,
                        f.chunks.len() as u64,
                        offset,
                    ),
                    body,
                )?);
            }
            let tag = match self.put_raw_container(unit, id, &wire) {
                Ok(t) => t,
                Err(PartFailure::TooLarge) => return Ok(None),
                Err(PartFailure::Collision) => {
                    bail!("direct immutable container collision; journal retained")
                }
                Err(PartFailure::Other(e)) => return Err(e),
            };
            (wire, tag)
        };
        let digest = sha(&wire);
        let mut position = 0usize;
        let mut files = Vec::new();
        for (mut f, body) in items {
            let offset = f.size - body.len() as u64;
            let index = f.chunks.len() as u64;
            let length = body.len() as u64;
            let end = position + body.len() + ENVELOPE_OVERHEAD;
            let encrypted = wire
                .get(position..end)
                .context("direct candidate slot truncated")?;
            ensure!(
                unseal(
                    key,
                    &part_aad(unit, &f.file_plan_id, &f.relative_path, index, offset),
                    encrypted
                )? == body,
                "direct candidate differs from exact local tail"
            );
            f.chunks.push(DirectoryChunk {
                index,
                offset,
                length,
                sha256: sha(&body),
                remote_etag: String::new(),
                segment_plan_id: None,
                direct_locator: Some(DirectChunkLocator {
                    container_id: id.into(),
                    container_wire_bytes: total,
                    container_sha256: digest.clone(),
                    container_etag: tag.clone(),
                    position: position as u64,
                    wire_bytes: encrypted.len() as u64,
                    ciphertext_sha256: sha(encrypted),
                }),
            });
            validate_file(&f)?;
            files.push(f);
            position = end;
        }
        ensure!(position == wire.len(), "direct candidate trailing bytes");
        Ok(Some(files))
    }

    fn upload_directory_file(
        &self,
        unit: &str,
        root: &Path,
        f: &InventoryFile,
        plan: &str,
        chunk_size: usize,
        key: &dyn WireKey,
        segmented: bool,
        prior: Option<&DirectoryFile>,
        resolver: &UnitResolver<'_>,
    ) -> std::result::Result<DirectoryFile, PartFailure> {
        validate_plan(plan)?;
        let path = join_relative(root, &f.relative_path)?;
        let meta = fs::symlink_metadata(&path).map_err(anyhow::Error::from)?;
        ensure_part(
            meta.is_file() && !is_link_or_reparse(&meta) && meta.len() == f.size,
            "local file changed after snapshot scan",
        )?;
        let mut input = File::open(&path).map_err(anyhow::Error::from)?;
        let mut hash = Sha256::new();
        let mut chunks = vec![];
        let mut offset = 0u64;
        // Exact prior prefix is rehashed locally (metadata only), and every
        // old immutable segment is checked remotely by authenticated ETag.
        // A divergent pack is never inferred as append-only from lengths.
        if let Some(old) = prior
            .filter(|old| segmented && old.size < f.size && old.relative_path == f.relative_path)
        {
            if self.remote_file_intact_resolved(unit, old, resolver)? {
                let mut prefix_ok = true;
                for c in &old.chunks {
                    let mut bytes = vec![0u8; c.length as usize];
                    input.read_exact(&mut bytes).map_err(anyhow::Error::from)?;
                    if sha(&bytes) != c.sha256 {
                        prefix_ok = false;
                        break;
                    }
                    hash.update(&bytes);
                }
                if prefix_ok && hex::encode(hash.clone().finalize()) == old.sha256 {
                    offset = old.size;
                    chunks = old
                        .chunks
                        .iter()
                        .map(|c| {
                            let mut retained = c.clone();
                            retained.segment_plan_id = Some(segment_plan(old, c).to_owned());
                            retained
                        })
                        .collect();
                } else {
                    input
                        .seek(SeekFrom::Start(0))
                        .map_err(anyhow::Error::from)?;
                    hash = Sha256::new();
                }
            }
        }
        // Empty files are authenticated by the manifest and need no object.
        if f.size > 0 {
            self.mkcol(&["units", unit, "files", plan])?;
        }
        while offset < f.size {
            let size = (f.size - offset).min(chunk_size as u64) as usize;
            let mut bytes = vec![0u8; size];
            input.read_exact(&mut bytes).map_err(anyhow::Error::from)?;
            hash.update(&bytes);
            let index = chunks.len() as u64;
            let name = part_name(index);
            let tag = self.put_tagged(
                &["units", unit, "files", plan, &name],
                &part_aad(unit, plan, &f.relative_path, index, offset),
                &bytes,
                key,
            )?;
            chunks.push(DirectoryChunk {
                index,
                offset,
                length: size as u64,
                sha256: sha(&bytes),
                remote_etag: tag,
                segment_plan_id: None,
                direct_locator: None,
            });
            offset += size as u64;
        }
        let mut extra = [0u8; 1];
        ensure_part(
            input.read(&mut extra).map_err(anyhow::Error::from)? == 0
                && hex::encode(hash.finalize()) == f.sha256,
            "snapshot file changed while uploading",
        )?;
        let result = DirectoryFile {
            relative_path: f.relative_path.clone(),
            file_plan_id: plan.to_owned(),
            size: f.size,
            sha256: f.sha256.clone(),
            chunk_size,
            chunks,
            segmented,
        };
        validate_file(&result)?;
        Ok(result)
    }

    /// Upload a core-verified, private, stable unit directory. If a matching
    /// journal exists, the approved baseline and immutable file plans resume.
    /// A fresh differing nonempty predecessor requires its exact plan ID.
    /// Unchanged files use only metadata HEAD requests, not media GET/PUT.
    pub fn upload_unit_dir(
        &self,
        unit: &str,
        source: &Path,
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: Option<&str>,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(&options.key)?;
        let tree = scan_tree(source)?;
        self.upload_tree(
            unit,
            source,
            options,
            journal_file,
            expected_remote_plan,
            tree,
            true,
            &BTreeSet::new(),
            None,
        )
    }

    /// Fast trusted-inventory mode for native Core. The caller must hold
    /// the library writer lock and supply the closed inventory derived from
    /// the verified immutable revision manifests. Every changed file is
    /// hashed as it is streamed; unchanged files require only local metadata
    /// checks and remote strong-validator HEAD requests, not local media reads.
    /// Unknown/orphan files outside the supplied inventory are not transferred.
    pub fn upload_unit_inventory(
        &self,
        unit: &str,
        source: &Path,
        inventory: &[InventoryFile],
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: Option<&str>,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(&options.key)?;
        let tree = tree_from_inventory(inventory)?;
        check_inventory_metadata(source, &tree)?;
        self.upload_tree(
            unit,
            source,
            options,
            journal_file,
            expected_remote_plan,
            tree,
            false,
            &BTreeSet::new(),
            None,
        )
    }

    /// Native V2 packed/control inventory. All metadata bytes and binary
    /// resources remain inside this unit; prior append-only metadata
    /// segments are reused by exact verified prefix, not cross-unit CAS.
    pub fn upload_unit_inventory_typed(
        &self,
        unit: &str,
        source: &Path,
        inventory: &[InventoryFile],
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: Option<&str>,
        descriptor: &UnitTransportDescriptor,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(&options.key)?;
        let tree = tree_from_inventory(inventory)?;
        check_inventory_metadata(source, &tree)?;
        self.upload_tree(
            unit,
            source,
            options,
            journal_file,
            expected_remote_plan,
            tree,
            false,
            &BTreeSet::new(),
            Some(descriptor),
        )
    }

    /// Explicitly republish selected existing files into fresh immutable
    /// unit-local plans, even if their previous ETags/lengths still match.
    /// Intended after a deep scrub detects corrupt ciphertext. The complete
    /// local inventory must exactly match the authenticated remote tree;
    /// this operation cannot silently combine repair with content edits.
    /// Changed/repaired source bytes are streamed and verified against
    /// their recorded digest. Earlier remote revisions are retained.
    pub fn upload_unit_inventory_repair(
        &self,
        unit: &str,
        source: &Path,
        inventory: &[InventoryFile],
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: &str,
        repair_paths: &[String],
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(&options.key)?;
        self.upload_unit_inventory_repair_inner(
            unit,
            source,
            inventory,
            options,
            journal_file,
            expected_remote_plan,
            repair_paths,
            None,
        )
    }
    pub fn upload_unit_inventory_typed_repair(
        &self,
        unit: &str,
        source: &Path,
        inventory: &[InventoryFile],
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: &str,
        repair_paths: &[String],
        descriptor: &UnitTransportDescriptor,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(&options.key)?;
        self.upload_unit_inventory_repair_inner(
            unit,
            source,
            inventory,
            options,
            journal_file,
            expected_remote_plan,
            repair_paths,
            Some(descriptor),
        )
    }
    fn upload_unit_inventory_repair_inner(
        &self,
        unit: &str,
        source: &Path,
        inventory: &[InventoryFile],
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: &str,
        repair_paths: &[String],
        transport: Option<&UnitTransportDescriptor>,
    ) -> Result<DirectoryManifest> {
        ensure!(
            !repair_paths.is_empty(),
            "explicit repair requires selected file paths"
        );
        let paths: BTreeSet<String> = repair_paths.iter().cloned().collect();
        ensure!(
            paths.len() == repair_paths.len(),
            "duplicate repair file path"
        );
        for path in &paths {
            valid_relative(path)?;
        }
        let tree = tree_from_inventory(inventory)?;
        check_inventory_metadata(source, &tree)?;
        ensure!(
            paths
                .iter()
                .all(|path| tree.files.iter().any(|f| &f.relative_path == path)),
            "repair path missing from local committed inventory"
        );
        self.upload_tree(
            unit,
            source,
            options,
            journal_file,
            Some(expected_remote_plan),
            tree,
            false,
            &paths,
            transport,
        )
    }

    fn upload_tree(
        &self,
        unit: &str,
        source: &Path,
        options: &SyncOptions<impl WireKey>,
        journal_file: &Path,
        expected_remote_plan: Option<&str>,
        tree: Tree,
        scan_all: bool,
        repair_paths: &BTreeSet<String>,
        transport: Option<&UnitTransportDescriptor>,
    ) -> Result<DirectoryManifest> {
        validate_unit(unit)?;
        validate_transport(unit, transport)?;
        if let Some(plan) = expected_remote_plan {
            validate_plan(plan)?;
        }
        ensure!(
            (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&options.chunk_size),
            "chunk size must be between 8 and 256 MiB"
        );
        let canonical_source = fs::canonicalize(source)?;
        let journal_parent = journal_file
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        ensure!(
            !fs::canonicalize(journal_parent)?.starts_with(&canonical_source),
            "journal must be outside the source directory"
        );
        ensure!(
            !tree.files.is_empty(),
            "cannot synchronize empty unit directory"
        );
        let tree_hash = tree.digest()?;
        let server = self.base.to_string();
        let repair_list: Vec<String> = repair_paths.iter().cloned().collect();
        let old_journal = load_journal(journal_file, unit, &options.key)?;
        if let Some(j) = &old_journal {
            ensure!(
                ((j.format_version == 1 && transport.is_none())
                    || (j.format_version == 2 && transport.is_some()))
                    && j.transport.as_ref() == transport
                    && j.server == server
                    && j.unit_id == unit,
                "journal belongs to a different directory/unit/server"
            );
            ensure!(j.tree_sha256==tree_hash,
                "local unit changed since interrupted transfer; preserve journal and use a new path after reviewing remote state");
            ensure!(j.repair_paths==repair_list,"repair selection differs from interrupted journal; preserve it and choose a fresh journal path");
            ensure!(j.learned_chunk_ceiling.is_none_or(|n|(MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&n)),"invalid journal adaptive chunk ceiling");
            validate_plan(&j.plan_id)?;
            j.predecessor.validate()?;
            strong_tag(&j.baseline_etag)?;
        }
        self.prepare_directory_unit(unit)?;
        let (head, tag) = self.ensure_head_at(unit, &options.key, DIR_HEAD, DIR_CONTEXT)?;
        let resolver = self.unit_resolver(unit, &options.key)?;
        ensure!(
            head.format_version == 1 || resolver.has_map(),
            "version-gated unit missing authenticated relocation map"
        );
        ensure!(
            head.format_version < 3 || resolver.map_version() + 1 >= head.format_version,
            "gate3 unit missing paged authenticated map"
        );
        ensure!(
            !resolver.has_map() || resolver.map_version() + 1 == head.format_version,
            "paged map published but directory gate incomplete; resume migration before sync"
        );
        let previous = if head.plan_id.is_some() {
            Some(self.read_dir_manifest_resolved(unit, &head, &options.key, &resolver)?)
        } else {
            None
        };
        if let Some(old) = &previous {
            ensure!(
                old.transport.is_none() || transport.is_some(),
                "cannot downgrade typed V2 unit to legacy transport"
            );
            if let (Some(old), Some(new)) = (old.transport.as_ref(), transport) {
                ensure!(old.kind == new.kind, "cannot change typed unit kind");
            }
        }
        let mut journal = if let Some(j) = old_journal {
            if head.plan_id.as_deref() == Some(j.plan_id.as_str()) {
                let current = previous.context("published revision missing")?;
                ensure!(
                    current.tree_sha256 == tree_hash && current.transport.as_ref() == transport,
                    "published directory differs from journal"
                );
                for file in &current.files {
                    ensure!(
                        self.remote_file_intact_resolved(unit, file, &resolver)?,
                        "published directory file is missing/changed: {}",
                        file.relative_path
                    );
                }
                if let Some(ceiling)=j.learned_chunk_ceiling{self.use_retained_directory_ceiling(ceiling);}
                remove_journal(journal_file)?;
                return Ok(current);
            }
            ensure!(
                j.predecessor == head && j.baseline_etag == tag,
                "synchronization conflict: remote directory HEAD changed; staged journal retained"
            );
            if let Some(expected) = expected_remote_plan {
                ensure!(
                    head.plan_id.as_deref() == Some(expected),
                    "expected remote directory plan differs"
                );
            }
            // Only a matching source/tree, exact predecessor and validated
            // journal may restore the advisory learned limit. Do not alter
            // any retained InFlight plan just because the client has a hint.
            if let Some(ceiling)=j.learned_chunk_ceiling{self.use_retained_directory_ceiling(ceiling);}
            j
        } else {
            if let Some(remote) = &previous {
                if let Some(expected) = expected_remote_plan {
                    ensure!(expected==remote.plan_id,"synchronization conflict: expected remote directory plan is not current plan {}",remote.plan_id);
                }
                if !repair_paths.is_empty() {
                    ensure!(remote.tree_sha256==tree_hash,
                        "explicit repair requires local inventory exactly matching the authenticated remote tree");
                }
                if remote.tree_sha256 == tree_hash
                    && remote.transport.as_ref() == transport
                    && repair_paths.is_empty()
                {
                    let mut intact = true;
                    for f in &remote.files {
                        if !self.remote_file_intact_resolved(unit, f, &resolver)? {
                            intact = false;
                            break;
                        }
                    }
                    if intact {
                        return Ok(remote.clone());
                    }
                }
                ensure!(expected_remote_plan==Some(remote.plan_id.as_str()),
                    "remote directory plan {} differs or requires repair; review it and supply exact plan ID",remote.plan_id);
            } else {
                ensure!(
                    expected_remote_plan.is_none(),
                    "remote directory HEAD empty; expected plan does not exist"
                );
            }
            TreeJournal {
                format_version: if transport.is_some() { 2 } else { 1 },
                server,
                unit_id: unit.to_owned(),
                tree_sha256: tree_hash.clone(),
                plan_id: Uuid::new_v4().to_string(),
                predecessor: head,
                baseline_etag: tag,
                repair_paths: repair_list,
                learned_chunk_ceiling:self.directory_chunk_adaptation().learned_chunk_ceiling,
                progress: BTreeMap::new(),
                transport: transport.cloned(),
            }
        };
        // Merge only conservative hints on newly staged files. Existing
        // InFlight/Complete choices remain authoritative for their plans.
        if let Some(ceiling)=self.directory_chunk_adaptation().learned_chunk_ceiling{
            journal.learned_chunk_ceiling=Some(journal.learned_chunk_ceiling.map_or(ceiling,|old|old.min(ceiling)));
        }
        persist_journal(journal_file, &journal, &options.key)?;
        let prior: BTreeMap<&str, &DirectoryFile> = previous
            .as_ref()
            .map(|m| {
                m.files
                    .iter()
                    .map(|f| (f.relative_path.as_str(), f))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(grouped) = self.direct_tail_group(
            unit,
            source,
            &tree,
            &prior,
            &journal,
            &options.key,
            &resolver,
        )? {
            for f in grouped {
                journal
                    .progress
                    .insert(f.relative_path.clone(), FileProgress::Complete(f));
            }
            persist_journal(journal_file, &journal, &options.key)?;
        }
        let mut files = Vec::with_capacity(tree.files.len());
        for fingerprint in &tree.files {
            let path = &fingerprint.relative_path;
            let progress = journal.progress.get(path).cloned();
            let completed = match &progress {
                Some(FileProgress::Complete(f))
                    if file_matches(f, fingerprint)
                        && self.remote_file_intact_resolved(unit, f, &resolver)? =>
                {
                    Some(f.clone())
                }
                _ => None,
            };
            if let Some(file) = completed {
                files.push(file);
                continue;
            }
            if !repair_paths.contains(path) {
                if let Some(old) = prior.get(path.as_str()).copied() {
                    if file_matches(old, fingerprint)
                        && old.segmented == (transport.is_some() && appendable_pack_path(path))
                        && self.remote_file_intact_resolved(unit, old, &resolver)?
                    {
                        // Reuse is deterministically available from the authenticated
                        // predecessor on every restart; no O(n²) journal rewriting
                        // for unchanged files.
                        files.push(old.clone());
                        continue;
                    }
                }
            }
            let (mut plan, mut chunk_size) = match progress {
                Some(FileProgress::InFlight {
                    plan_id,
                    chunk_size,
                }) => {
                    validate_plan(&plan_id)?;
                    ensure!(
                        (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk_size),
                        "invalid journal chunk size"
                    );
                    (plan_id, chunk_size)
                }
                _ => (Uuid::new_v4().to_string(), journal.learned_chunk_ceiling.map_or(options.chunk_size,|n|n.min(options.chunk_size))),
            };
            let mut collisions = 0;
            loop {
                journal.progress.insert(
                    path.clone(),
                    FileProgress::InFlight {
                        plan_id: plan.clone(),
                        chunk_size,
                    },
                );
                persist_journal(journal_file, &journal, &options.key)?;
                match self.upload_directory_file(
                    unit,
                    source,
                    fingerprint,
                    &plan,
                    chunk_size,
                    &options.key,
                    transport.is_some() && appendable_pack_path(path),
                    if repair_paths.contains(path) {
                        None
                    } else {
                        prior.get(path.as_str()).copied()
                    },
                    &resolver,
                ) {
                    Ok(file) => {
                        journal
                            .progress
                            .insert(path.clone(), FileProgress::Complete(file.clone()));
                        persist_journal(journal_file, &journal, &options.key)?;
                        files.push(file);
                        break;
                    }
                    Err(PartFailure::TooLarge) => {
                        let Some(next)=self.reduce_directory_chunk_after_413(chunk_size)else{
                            bail!("HTTP 413: ordinary data chunk rejected at the minimum 8 MiB plan (wire envelope adds 40 bytes). Increase the WebDAV/proxy request-body limit and resume the same retained transaction; the previous unit HEAD is unchanged and verified staged objects are retained.");
                        };
                        // A fresh UUID is mandatory: offsets/indexes of an
                        // older partially uploaded plan are never reused with
                        // a changed size. Persist both in the next loop before
                        // any request; old immutable objects remain intact.
                        journal.learned_chunk_ceiling=Some(next);
                        chunk_size=next;
                        plan=Uuid::new_v4().to_string();
                    }
                    Err(PartFailure::Collision) if collisions < 1 => {
                        collisions += 1;
                        plan = Uuid::new_v4().to_string();
                    }
                    Err(PartFailure::Collision) => bail!(
                        "immutable file chunk collision/authentication failure; journal retained"
                    ),
                    Err(PartFailure::Other(e)) => return Err(e),
                }
            }
        }
        // The source is required to be a private snapshot. A second traversal
        // detects unexpected local changes before publishing the remote HEAD.
        if scan_all {
            ensure!(
                scan_tree(source)? == tree,
                "source unit changed during sync; journal retained and HEAD unchanged"
            );
        } else {
            // The owner holds a native Core lock and committed files are
            // immutable. Do not reread multi-GB media in this fast path.
            check_inventory_metadata(source, &tree)?;
        }
        let manifest = DirectoryManifest {
            format_version: if journal.predecessor.format_version >= 3 {
                3
            } else if transport.is_some() {
                2
            } else {
                1
            },
            unit_id: unit.to_owned(),
            plan_id: journal.plan_id.clone(),
            parent_plan_id: journal.predecessor.plan_id.clone(),
            parent_manifest_sha256: journal.predecessor.manifest_sha256.clone(),
            tree_sha256: tree_hash,
            directories: tree.directories,
            files,
            transport: transport.cloned(),
        };
        validate_manifest(&manifest, unit, &journal.plan_id)?;
        // Re-check all metadata just before publication: a missing or changed
        // chunk in the candidate prevents HEAD publication.
        self.validate_remote_files_resolved(unit, &manifest.files, &resolver)?;
        let encoded = serde_json::to_vec(&manifest)?;
        ensure!(
            encoded.len() <= MAX_MANIFEST_SIZE,
            "directory manifest exceeds implementation limit"
        );
        self.mkcol(&["units", unit, "revisions", &journal.plan_id])?;
        match self.put_immutable(
            &["units", unit, "revisions", &journal.plan_id, "manifest.enc"],
            &revision_aad(unit, &journal.plan_id),
            &encoded,
            &options.key,
        ) {
            Ok(()) => (),
            Err(PartFailure::TooLarge) => bail!("HTTP 413: directory manifest request ({} wire bytes) exceeds server limit; splitting data smaller will not split this manifest. Increase WebDAV/proxy request-body limit and resume retained journal; unit HEAD unchanged",encoded.len()+ENVELOPE_OVERHEAD),
            Err(PartFailure::Collision) => bail!("directory revision collision; journal retained"),
            Err(PartFailure::Other(e)) => return Err(e),
        }
        let next = Head {
            format_version: journal.predecessor.format_version,
            plan_id: Some(journal.plan_id.clone()),
            manifest_sha256: Some(sha(&encoded)),
        };
        self.publish_directory_guarded(
            unit,
            &journal.baseline_etag,
            &next,
            &options.key,
            resolver.storage_snapshot(),
        )?;
        remove_journal(journal_file)?;
        Ok(manifest)
    }

    /// Full remote integrity scrub for the current published directory
    /// revision. GET, AEAD-authenticate and hash all referenced ciphertext
    /// chunks and plaintext files. In particular, a tampered ciphertext
    /// using the old *same strong ETag and length* is detected. Do not repair
    /// or change HEAD automatically. Network/access failures are recorded as
    /// unverified, not incorrectly treated as healthy content.
    pub fn scrub_remote_unit(&self, unit: &str, key: &dyn WireKey) -> Result<RemoteScrubReport> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let (head, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("no remote directory unit")?;
        let manifest = self.read_dir_manifest(unit, &head, key)?;
        let mut report = self.scrub_exact_manifest(&manifest, key)?;
        match self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT) {
            Ok(Some((current, _))) => report.head_still_current = Some(current == head),
            Ok(None) => report.head_still_current = Some(false),
            Err(e) => report.head_check_error = Some(e.to_string()),
        }
        Ok(report)
    }

    pub(super) fn scrub_exact_manifest(
        &self,
        manifest: &DirectoryManifest,
        key: &dyn WireKey,
    ) -> Result<RemoteScrubReport> {
        let unit = manifest.unit_id.as_str();
        let resolver = self.unit_resolver(unit, key)?.require_full_containers();
        let mut report = RemoteScrubReport {
            unit_id: unit.to_owned(),
            plan_id: manifest.plan_id.clone(),
            tree_sha256: manifest.tree_sha256.clone(),
            healthy: true,
            verified_bytes: 0,
            files: Vec::with_capacity(manifest.files.len()),
            head_still_current: None,
            head_check_error: None,
        };
        for file in &manifest.files {
            let mut result = RemoteFileIntegrity {
                relative_path: file.relative_path.clone(),
                expected_size: file.size,
                expected_sha256: file.sha256.clone(),
                verified_bytes: 0,
                verified_chunks: 0,
                relocated_chunks: 0,
                content_verified: true,
                validator_matches: true,
                issues: vec![],
            };
            let mut hasher = Sha256::new();
            for chunk in &file.chunks {
                let max = usize::try_from(chunk.length)?
                    .checked_add(ENVELOPE_OVERHEAD)
                    .context("chunk size overflow")?;
                let fetched = resolver.get(&CompactionObjectId::chunk(file, chunk), max);
                match fetched {
                    Ok(Some(resolved)) => {
                        if resolved.relocated {
                            result.relocated_chunks += 1;
                        }
                        if resolved.original_etag != chunk.remote_etag {
                            result.validator_matches = false;
                            result.issues.push(RemoteChunkIssue {
                                chunk_index: Some(chunk.index),
                                message: "strong ETag differs from authenticated manifest".into(),
                            });
                        }
                        match unseal(
                            key,
                            &part_aad(
                                unit,
                                segment_plan(file, chunk),
                                &file.relative_path,
                                chunk.index,
                                chunk.offset,
                            ),
                            &resolved.bytes,
                        ) {
                            Ok(bytes)
                                if bytes.len() as u64 == chunk.length
                                    && sha(&bytes) == chunk.sha256 =>
                            {
                                hasher.update(&bytes);
                                result.verified_bytes += chunk.length;
                                result.verified_chunks += 1;
                            }
                            Ok(_) => {
                                result.content_verified = false;
                                result.issues.push(RemoteChunkIssue{chunk_index:Some(chunk.index),
                                    message:"plaintext length or digest differs from authenticated manifest".into()});
                            }
                            Err(e) => {
                                result.content_verified = false;
                                result.issues.push(RemoteChunkIssue {
                                    chunk_index: Some(chunk.index),
                                    message: e.to_string(),
                                });
                            }
                        }
                    }
                    Ok(None) => {
                        result.content_verified = false;
                        result.validator_matches = false;
                        result.issues.push(RemoteChunkIssue {
                            chunk_index: Some(chunk.index),
                            message: "remote chunk missing".into(),
                        });
                    }
                    Err(e) => {
                        result.content_verified = false;
                        result.validator_matches = false;
                        result.issues.push(RemoteChunkIssue {
                            chunk_index: Some(chunk.index),
                            message: format!("remote chunk could not be verified: {e}"),
                        });
                    }
                }
            }
            if result.content_verified
                && (result.verified_bytes != file.size
                    || hex::encode(hasher.finalize()) != file.sha256)
            {
                result.content_verified = false;
                result.issues.push(RemoteChunkIssue {
                    chunk_index: None,
                    message: "whole file length or digest mismatch".into(),
                });
            }
            report.verified_bytes = report.verified_bytes.saturating_add(result.verified_bytes);
            report.healthy &= result.content_verified && result.validator_matches;
            report.files.push(result);
        }
        Ok(report)
    }

    /// Alias for callers choosing explicit remote verification terminology.
    pub fn verify_remote_unit(&self, unit: &str, key: &dyn WireKey) -> Result<RemoteScrubReport> {
        self.ensure_wire_key(key)?;
        self.scrub_remote_unit(unit, key)
    }

    fn download_directory_chunk(
        &self,
        unit: &str,
        file: &DirectoryFile,
        chunk: &DirectoryChunk,
        key: &dyn WireKey,
        resolver: &UnitResolver<'_>,
    ) -> Result<Vec<u8>> {
        let max = usize::try_from(chunk.length)?
            .checked_add(ENVELOPE_OVERHEAD)
            .context("invalid chunk length")?;
        let encrypted = resolver
            .get(&CompactionObjectId::chunk(file, chunk), max)?
            .context("directory file chunk missing")?
            .bytes;
        let plain = unseal(
            key,
            &part_aad(
                unit,
                segment_plan(file, chunk),
                &file.relative_path,
                chunk.index,
                chunk.offset,
            ),
            &encrypted,
        )?;
        ensure!(
            plain.len() as u64 == chunk.length && sha(&plain) == chunk.sha256,
            "directory file chunk hash mismatch: {}",
            file.relative_path
        );
        Ok(plain)
    }

    /// Retrieve latest committed directory into a new destination. A private
    /// deterministic adjacent staging directory is retained after interruption;
    /// existing verified chunk prefixes are reused on retry. The full closed
    /// directory tree is authenticated and hashed before exposure.
    pub fn download_unit_dir(
        &self,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let manifest = self
            .read_remote_unit_manifest(unit, key)?
            .context("no published directory unit")?;
        self.restore_directory(&manifest, destination, key, None, None, None)?;
        Ok(manifest)
    }

    /// Incremental incoming sync using a verified local inventory from the
    /// same unit. Matching files are copied, never hard-linked, into the
    /// closed staging directory; every reused chunk is hashed against the
    /// authenticated remote manifest, with remote GET fallback if missing,
    /// unreadable or corrupt. Caller holds the Core library lock for the
    /// local source; destination must be outside that source.
    pub fn download_unit_dir_with_local(
        &self,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
        local_source: &Path,
        inventory: &[InventoryFile],
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let inventory = tree_from_inventory(inventory)?;
        let meta = fs::symlink_metadata(local_source)?;
        ensure!(
            meta.is_dir() && !is_link_or_reparse(&meta),
            "local unit source must be a real directory"
        );
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        ensure!(
            !fs::canonicalize(parent)?.starts_with(fs::canonicalize(local_source)?),
            "restore destination must be outside local unit source"
        );
        let manifest = self
            .read_remote_unit_manifest(unit, key)?
            .context("no published directory unit")?;
        self.restore_directory(
            &manifest,
            destination,
            key,
            Some((local_source, &inventory)),
            None,
            None,
        )?;
        Ok(manifest)
    }

    /// Native incremental apply transport: retrieve only missing/changed
    /// files. No local source path is opened or copied. The returned manifest
    /// is the complete authenticated remote revision; the destination is
    /// deliberately a SPARSE candidate, not a standalone unit directory.
    /// Caller must hold the Core writer lock, use its current committed
    /// inventory, and atomically validate/install this candidate with the
    /// complete manifest inventory and prefix/history checks. Do not pass
    /// this sparse directory to the full standalone recovery path.
    pub fn download_unit_changes(
        &self,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
        local_inventory: &[InventoryFile],
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let local = tree_from_inventory(local_inventory)?;
        let manifest = self
            .read_remote_unit_manifest(unit, key)?
            .context("no published directory unit")?;
        let current: BTreeMap<&str, &InventoryFile> = local
            .files
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect();
        let changed: BTreeSet<String> = manifest
            .files
            .iter()
            .filter(|remote| {
                !current
                    .get(remote.relative_path.as_str())
                    .copied()
                    .is_some_and(|f| file_matches(remote, f))
            })
            .map(|f| f.relative_path.clone())
            .collect();
        self.restore_directory(&manifest, destination, key, None, Some(&changed), None)?;
        Ok(manifest)
    }

    /// Restore a previously committed directory revision, after following the
    /// authenticated predecessor chain from HEAD. Unpublished candidate
    /// manifests cannot be mistaken for committed history.
    pub fn download_unit_revision(
        &self,
        unit: &str,
        plan: &str,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        validate_plan(plan)?;
        let resolver = self.unit_resolver(unit, key)?;
        let (head, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("no published directory unit")?;
        let mut manifest = self.read_dir_manifest_resolved(unit, &head, key, &resolver)?;
        let mut seen = BTreeSet::new();
        while manifest.plan_id != plan {
            ensure!(
                seen.len() < 10_000 && seen.insert(manifest.plan_id.clone()),
                "invalid or too-long committed history"
            );
            let previous = Head {
                format_version: 1,
                plan_id: manifest.parent_plan_id.clone(),
                manifest_sha256: manifest.parent_manifest_sha256.clone(),
            };
            previous.validate()?;
            ensure!(
                previous.plan_id.is_some(),
                "requested revision not in committed history"
            );
            manifest = self.read_dir_manifest_resolved(unit, &previous, key, &resolver)?;
        }
        self.restore_directory(&manifest, destination, key, None, None, None)?;
        Ok(manifest)
    }

    /// Exact prior revision authenticated by current unit history, without
    /// needing any library catalog or device baseline.
    pub fn read_remote_unit_revision_manifest(
        &self,
        unit: &str,
        plan: &str,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        validate_plan(plan)?;
        let resolver = self.unit_resolver(unit, key)?;
        let (head, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("no published directory unit")?;
        let mut manifest = self.read_dir_manifest_resolved(unit, &head, key, &resolver)?;
        let mut seen = BTreeSet::new();
        while manifest.plan_id != plan {
            ensure!(
                seen.len() < 10_000 && seen.insert(manifest.plan_id.clone()),
                "invalid or too-long committed unit history"
            );
            let prior = Head {
                format_version: 1,
                plan_id: manifest.parent_plan_id.clone(),
                manifest_sha256: manifest.parent_manifest_sha256.clone(),
            };
            prior.validate()?;
            ensure!(
                prior.plan_id.is_some(),
                "requested unit revision not in committed history"
            );
            manifest = self.read_dir_manifest_resolved(unit, &prior, key, &resolver)?;
        }
        Ok(manifest)
    }
    /// Catalog-independent exact packed append delta. Caller supplies the
    /// verified local inventory and expected prior plan, never guesses a
    /// prefix solely from size or a mutable latest remote head.
    pub fn download_packed_unit_delta(
        &self,
        unit: &str,
        prior_plan: &str,
        destination: &Path,
        key: &dyn WireKey,
        local_inventory: &[InventoryFile],
    ) -> Result<(DirectoryManifest, BTreeMap<String, u64>)> {
        self.ensure_wire_key(key)?;
        let prior = self.read_remote_unit_revision_manifest(unit, prior_plan, key)?;
        let remote = self
            .read_remote_unit_manifest(unit, key)?
            .context("no published directory unit")?;
        let offsets=packed_delta_offsets(&prior,&remote,local_inventory)?.context("packed history is not an exact immutable segment append; use reviewed full recovery/merge")?;
        self.restore_packed_delta(&remote, destination, key, &offsets)?;
        Ok((remote, offsets))
    }
    pub(super) fn stage_packed_metadata_exact(
        &self,
        manifest: &DirectoryManifest,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<()> {
        ensure!(
            manifest
                .transport
                .as_ref()
                .is_some_and(|d| d.kind == UnitTransportKind::PackedV2),
            "not a packed literature unit"
        );
        let names = BTreeSet::from(["unit.meta".to_owned(), "unit.head".to_owned()]);
        let expected = manifest
            .files
            .iter()
            .filter(|f| names.contains(&f.relative_path))
            .map(|f| InventoryFile {
                relative_path: f.relative_path.clone(),
                size: f.size,
                sha256: f.sha256.clone(),
            })
            .collect::<Vec<_>>();
        ensure!(expected.len() == 2, "packed metadata pair missing");
        match fs::symlink_metadata(destination) {
            Ok(_) => ensure!(
                verified_stage_inventory(destination)? == expected,
                "staged packed metadata differs from exact authenticated revision"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.restore_directory(manifest, destination, key, None, Some(&names), None)?
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }
    pub(super) fn restore_packed_delta(
        &self,
        manifest: &DirectoryManifest,
        destination: &Path,
        key: &dyn WireKey,
        offsets: &BTreeMap<String, u64>,
    ) -> Result<()> {
        let selected = offsets.keys().cloned().collect::<BTreeSet<_>>();
        self.restore_directory(
            manifest,
            destination,
            key,
            None,
            Some(&selected),
            Some(offsets),
        )
    }
    pub(super) fn read_exact_manifest_file(
        &self,
        manifest: &DirectoryManifest,
        relative_path: &str,
        max_bytes: usize,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        valid_relative(relative_path)?;
        ensure!(
            max_bytes > 0 && max_bytes <= 16 * 1024 * 1024,
            "bounded file preview limit must be 1 byte–16 MiB"
        );
        let file = manifest
            .files
            .iter()
            .find(|file| file.relative_path == relative_path)
            .context("file not present in authenticated revision")?;
        ensure!(
            file.size <= max_bytes as u64,
            "file exceeds requested preview size"
        );
        let resolver = self.unit_resolver(&manifest.unit_id, key)?;
        let mut bytes = Vec::with_capacity(usize::try_from(file.size)?);
        for chunk in &file.chunks {
            bytes.extend_from_slice(&self.download_directory_chunk(
                &manifest.unit_id,
                file,
                chunk,
                key,
                &resolver,
            )?);
        }
        ensure!(
            bytes.len() as u64 == file.size && sha(&bytes) == file.sha256,
            "preview file digest mismatch"
        );
        Ok(bytes)
    }

    pub(super) fn restore_exact_manifest(
        &self,
        manifest: &DirectoryManifest,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<()> {
        self.restore_directory(manifest, destination, key, None, None, None)
    }
    pub(super) fn restore_exact_changes(
        &self,
        manifest: &DirectoryManifest,
        destination: &Path,
        key: &dyn WireKey,
        local_inventory: &[InventoryFile],
    ) -> Result<()> {
        let local = tree_from_inventory(local_inventory)?;
        let current: BTreeMap<&str, &InventoryFile> = local
            .files
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect();
        let changed: BTreeSet<String> = manifest
            .files
            .iter()
            .filter(|remote| {
                !current
                    .get(remote.relative_path.as_str())
                    .copied()
                    .is_some_and(|f| file_matches(remote, f))
            })
            .map(|f| f.relative_path.clone())
            .collect();
        self.restore_directory(manifest, destination, key, None, Some(&changed), None)
    }

    fn restore_directory(
        &self,
        m: &DirectoryManifest,
        destination: &Path,
        key: &dyn WireKey,
        local: Option<(&Path, &Tree)>,
        selected: Option<&BTreeSet<String>>,
        append_offsets: Option<&BTreeMap<String, u64>>,
    ) -> Result<()> {
        let resolver = self.unit_resolver(&m.unit_id, key)?;
        ensure!(
            matches!(fs::symlink_metadata(destination),Err(ref e) if e.kind()==std::io::ErrorKind::NotFound),
            "destination must not exist"
        );
        let parent = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let selected_files: Vec<&DirectoryFile> = m
            .files
            .iter()
            .filter(|f| selected.is_none_or(|names| names.contains(&f.relative_path)))
            .collect();
        let offset_for = |f: &DirectoryFile| {
            append_offsets
                .and_then(|m| m.get(&f.relative_path))
                .copied()
                .unwrap_or(0)
        };
        for f in &selected_files {
            let offset = offset_for(f);
            ensure!(
                offset <= f.size
                    && (offset == 0
                        || f.segmented
                            && appendable_pack_path(&f.relative_path)
                            && (offset == f.size || f.chunks.iter().any(|c| c.offset == offset))),
                "invalid packed append stage offset"
            );
        }
        let desired = if selected.is_some() {
            tree_from_inventory(
                &selected_files
                    .iter()
                    .map(|f| InventoryFile {
                        relative_path: f.relative_path.clone(),
                        size: f.size - offset_for(f),
                        sha256: f.sha256.clone(),
                    })
                    .collect::<Vec<_>>(),
            )?
        } else {
            Tree::from_manifest(m)
        };
        let selection_tag = if selected.is_some() {
            format!("-sparse-{}", &desired.digest()?[..16])
        } else {
            String::new()
        };
        let stage_name = format!(
            ".lit-dir-download-{}-{}{}",
            &sha(format!("{}:{}/{}", self.base, m.unit_id, destination.display()).as_bytes())[..16],
            m.plan_id,
            selection_tag
        );
        let stage = parent.join(stage_name);
        match fs::create_dir(&stage) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&stage)?;
                ensure!(
                    meta.is_dir() && !is_link_or_reparse(&meta),
                    "invalid restore staging directory"
                );
            }
            Err(e) => return Err(e.into()),
        }
        // Inspect partial staging contents before creating/opening any files.
        // No unexpected entry, symlink, or path can be exposed on completion.
        let partial = scan_tree_structure(&stage)?;
        let desired_dirs: BTreeSet<&str> = desired.directories.iter().map(String::as_str).collect();
        let desired_files: BTreeSet<&str> = desired
            .files
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        ensure!(
            partial
                .directories
                .iter()
                .all(|d| desired_dirs.contains(d.as_str()))
                && partial
                    .files
                    .iter()
                    .all(|f| desired_files.contains(f.relative_path.as_str())),
            "restore staging contains unexpected files; inspect and use a fresh destination"
        );
        for d in &desired.directories {
            let dir = join_relative(&stage, d)?;
            match fs::create_dir(&dir) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(&dir)?;
                    ensure!(
                        meta.is_dir() && !is_link_or_reparse(&meta),
                        "invalid restore subdirectory"
                    );
                }
                Err(e) => return Err(e.into()),
            }
        }
        let local_files: BTreeMap<&str, &InventoryFile> = local
            .as_ref()
            .map(|(_, tree)| {
                tree.files
                    .iter()
                    .map(|f| (f.relative_path.as_str(), f))
                    .collect()
            })
            .unwrap_or_default();
        for file in selected_files {
            let path = join_relative(&stage, &file.relative_path)?;
            let mut local_file = local.and_then(|(root, _)| {
                let local_entry = local_files.get(file.relative_path.as_str()).copied()?;
                if file_matches(file, local_entry) {
                    open_local_file(root, local_entry).ok()
                } else {
                    None
                }
            });
            if let Ok(meta) = fs::symlink_metadata(&path) {
                ensure!(
                    meta.is_file() && !is_link_or_reparse(&meta),
                    "invalid restore file"
                );
            }
            let mut output = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)?;
            let append_offset = offset_for(file);
            let desired_size = file.size - append_offset;
            let initial_size = output.metadata()?.len().min(desired_size);
            output.set_len(initial_size)?;
            let mut hasher = Sha256::new();
            let mut prefix_valid = true;
            for chunk in file.chunks.iter().filter(|c| c.offset >= append_offset) {
                let output_offset = chunk.offset - append_offset;
                output.seek(SeekFrom::Start(output_offset))?;
                let mut buf = vec![];
                if prefix_valid && initial_size >= output_offset + chunk.length {
                    buf.resize(usize::try_from(chunk.length)?, 0);
                    if output.read_exact(&mut buf).is_err() || sha(&buf) != chunk.sha256 {
                        prefix_valid = false;
                    }
                } else {
                    prefix_valid = false;
                }
                if prefix_valid {
                    hasher.update(&buf);
                } else {
                    output.set_len(output_offset)?;
                    output.seek(SeekFrom::Start(output_offset))?;
                    // Local reuse is content-verified per chunk, not
                    // inferred merely from pathname/mtime/claimed digest.
                    let local_bytes = local_file.as_mut().and_then(|input| {
                        let mut bytes = vec![0; usize::try_from(chunk.length).ok()?];
                        input.seek(SeekFrom::Start(chunk.offset)).ok()?;
                        input.read_exact(&mut bytes).ok()?;
                        (sha(&bytes) == chunk.sha256).then_some(bytes)
                    });
                    let bytes = match local_bytes {
                        Some(bytes) => bytes,
                        None => {
                            self.download_directory_chunk(&m.unit_id, file, chunk, key, &resolver)?
                        }
                    };
                    output.write_all(&bytes)?;
                    output.sync_data()?;
                    hasher.update(&bytes);
                }
            }
            ensure!(
                output.metadata()?.len() == desired_size
                    && (append_offset > 0 || hex::encode(hasher.finalize()) == file.sha256),
                "restored file digest mismatch: {}",
                file.relative_path
            );
            output.sync_all()?;
        }
        // Byte digests were checked while reading/writing each file above.
        // A final metadata-only walk validates closure without reading a
        // multi-GB media file a second time. Core's recovery installation
        // independently verifies actual bytes in its private candidate.
        let restored = scan_tree_structure(&stage)?;
        ensure!(
            restored.directories == desired.directories
                && restored.files.len() == desired.files.len()
                && restored
                    .files
                    .iter()
                    .zip(&desired.files)
                    .all(|(a, b)| a.relative_path == b.relative_path && a.size == b.size),
            "restored directory does not match manifest"
        );
        ensure!(
            matches!(fs::symlink_metadata(destination),Err(ref e) if e.kind()==std::io::ErrorKind::NotFound),
            "restore destination appeared while downloading; staging retained"
        );
        // The caller owns the destination parent and must not concurrently
        // modify it. Rename on the same volume exposes only a verified tree.
        fs::rename(&stage, destination)
            .context("publish restored directory; verified staging retained on failure")?;
        Ok(())
    }
}

/// Only exact known prior inventory and identical immutable chunk storage
/// references qualify as append. New files staged whole; unchanged files
/// including huge media never opened or fetched by transport.
pub(super) fn packed_delta_offsets(
    prior: &DirectoryManifest,
    remote: &DirectoryManifest,
    local: &[InventoryFile],
) -> Result<Option<BTreeMap<String, u64>>> {
    if prior.unit_id != remote.unit_id
        || prior
            .transport
            .as_ref()
            .is_none_or(|d| d.kind != UnitTransportKind::PackedV2)
        || remote
            .transport
            .as_ref()
            .is_none_or(|d| d.kind != UnitTransportKind::PackedV2)
        || tree_from_inventory(local)?.digest()? != prior.tree_sha256
    {
        return Ok(None);
    }
    let old: BTreeMap<&str, &DirectoryFile> = prior
        .files
        .iter()
        .map(|f| (f.relative_path.as_str(), f))
        .collect();
    let new: BTreeMap<&str, &DirectoryFile> = remote
        .files
        .iter()
        .map(|f| (f.relative_path.as_str(), f))
        .collect();
    if old.keys().any(|p| !new.contains_key(p)) {
        return Ok(None);
    }
    let mut offsets = BTreeMap::new();
    for f in &remote.files {
        let Some(p) = old.get(f.relative_path.as_str()).copied() else {
            offsets.insert(f.relative_path.clone(), 0);
            continue;
        };
        if p.size == f.size && p.sha256 == f.sha256 {
            continue;
        }
        if !matches!(f.relative_path.as_str(), "unit.meta" | "unit.head")
            || !p.segmented
            || !f.segmented
            || p.size >= f.size
            || p.chunks.len() >= f.chunks.len()
        {
            return Ok(None);
        }
        let same = p.chunks.iter().zip(&f.chunks).all(|(a, b)| {
            a.index == b.index
                && a.offset == b.offset
                && a.length == b.length
                && a.sha256 == b.sha256
                && a.remote_etag == b.remote_etag
                && a.direct_locator == b.direct_locator
                && segment_plan(p, a) == segment_plan(f, b)
        });
        if !same || f.chunks[p.chunks.len()].offset != p.size {
            return Ok(None);
        }
        offsets.insert(f.relative_path.clone(), p.size);
    }
    Ok(Some(offsets))
}
pub(super) fn verify_packed_delta_stage(
    root: &Path,
    manifest: &DirectoryManifest,
    offsets: &BTreeMap<String, u64>,
) -> Result<()> {
    let selected = manifest
        .files
        .iter()
        .filter(|f| offsets.contains_key(&f.relative_path))
        .collect::<Vec<_>>();
    ensure!(
        selected.len() == offsets.len(),
        "unexpected packed delta path"
    );
    let desired = tree_from_inventory(
        &selected
            .iter()
            .map(|f| InventoryFile {
                relative_path: f.relative_path.clone(),
                size: f.size - offsets[&f.relative_path],
                sha256: f.sha256.clone(),
            })
            .collect::<Vec<_>>(),
    )?;
    let actual = scan_tree_structure(root)?;
    ensure!(
        actual.directories == desired.directories
            && actual.files.len() == desired.files.len()
            && actual
                .files
                .iter()
                .zip(&desired.files)
                .all(|(a, b)| a.relative_path == b.relative_path && a.size == b.size),
        "packed delta stage closure/size differs"
    );
    for f in selected {
        let offset = offsets[&f.relative_path];
        let mut input = File::open(join_relative(root, &f.relative_path)?)?;
        for c in f.chunks.iter().filter(|c| c.offset >= offset) {
            let mut bytes = vec![0u8; c.length as usize];
            input.read_exact(&mut bytes)?;
            ensure!(
                sha(&bytes) == c.sha256,
                "packed delta staged chunk hash mismatch"
            );
        }
        let mut extra = [0u8; 1];
        ensure!(
            input.read(&mut extra)? == 0,
            "packed delta stage has trailing data"
        );
    }
    Ok(())
}
fn open_local_file(root: &Path, entry: &InventoryFile) -> Result<File> {
    valid_relative(&entry.relative_path)?;
    let mut path = root.to_path_buf();
    let segments = entry.relative_path.split('/').collect::<Vec<_>>();
    for (i, segment) in segments.iter().enumerate() {
        path.push(segment);
        let meta = fs::symlink_metadata(&path)?;
        ensure!(!is_link_or_reparse(&meta), "local reuse path contains link");
        if i + 1 == segments.len() {
            ensure!(
                meta.is_file() && meta.len() == entry.size,
                "local reuse file length mismatch"
            );
        } else {
            ensure!(meta.is_dir(), "local reuse parent invalid");
        }
    }
    Ok(File::open(path)?)
}

fn ensure_part(ok: bool, msg: &str) -> std::result::Result<(), PartFailure> {
    if ok {
        Ok(())
    } else {
        Err(anyhow!("{msg}").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_and_conflicting_paths() {
        for p in [
            "../bad",
            "/absolute",
            "x/../bad",
            "x//a",
            "a\\b",
            "C:/x",
            "foo.",
            "AUX.txt",
            "x/COM1.jpg",
            "x/",
            "x/abc?",
        ] {
            assert!(valid_relative(p).is_err(), "{p}");
        }
        assert!(valid_relative("attachments/中文.pdf").is_ok());
        let tree = Tree {
            directories: vec![],
            files: vec![
                InventoryFile {
                    relative_path: "A".into(),
                    size: 0,
                    sha256: sha(&[]),
                },
                InventoryFile {
                    relative_path: "a".into(),
                    size: 0,
                    sha256: sha(&[]),
                },
            ],
        };
        assert!(validate_tree(&tree).is_err());
    }
    #[test]
    fn manifest_hash_and_path_closure() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("attachments")).unwrap();
        fs::write(dir.path().join("attachments/media.pdf"), b"hello").unwrap();
        let tree = scan_tree(dir.path()).unwrap();
        assert_eq!(tree.directories, vec!["attachments"]);
        let mut broken = tree.clone();
        broken.directories.clear();
        assert!(validate_tree(&broken).is_err());
        assert_ne!(tree.digest().unwrap(), broken.digest().unwrap());
    }
}
