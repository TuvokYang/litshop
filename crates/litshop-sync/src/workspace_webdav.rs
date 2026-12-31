//! Owner-reviewed, independent research-workspace snapshots.
//!
//! No library catalog, credentials, live SQLite database, or tool authority is
//! included. Every revision contains a complete inventory; immutable chunks may
//! be referenced only from the exact verified predecessor of the same workspace.
//! This API never overwrites a live workspace, deletes remote data, or schedules
//! network access. SHA-256 detects corruption, not a malicious WebDAV origin.
use super::{directory, sha, DavClient, DEFAULT_CHUNK_SIZE, MAX_CHUNK_SIZE, MIN_CHUNK_SIZE};
use anyhow::{ensure, Context, Result};
use reqwest::{
    header::{HeaderValue, IF_MATCH, IF_NONE_MATCH},
    Method, StatusCode,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

const DOMAIN: &str = "litshop-workspaces-v1";
pub const MAX_WORKSPACE_SNAPSHOT_FILES: usize = 50_000;
pub const MAX_WORKSPACE_SNAPSHOT_ENTRIES: usize = 100_000;
const MAX_FILES:usize=MAX_WORKSPACE_SNAPSHOT_FILES;
const MAX_ENTRIES:usize=MAX_WORKSPACE_SNAPSHOT_ENTRIES;
const MAX_CHUNKS: usize = 65536;
const MAX_MANIFEST_BYTES: usize = 32 * 1024 * 1024;
const MAX_HEAD_BYTES: usize = 4096;
/// This initial owner snapshot uses the existing confined workspace read limit.
pub const MAX_WORKSPACE_SNAPSHOT_FILE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_WORKSPACE_SNAPSHOT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
pub const DEFAULT_WORKSPACE_CHUNK_SIZE: usize = DEFAULT_CHUNK_SIZE;

/// Cooperative operation checkpoints. A cancellation during an HTTP request
/// takes effect at the next checkpoint. Once CommitHead is allowed, the
/// result must be reconciled rather than assuming cancellation rolled it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceTransferPhase {
    CheckHead,
    VerifyParent,
    PrepareRemote,
    UploadChunks,
    PublishManifest,
    VerifyCandidate,
    CommitHead,
    ConfirmPublished,
    DownloadManifest,
    DownloadFiles,
    VerifyStage,
}
type TransferCheck<'a> = &'a dyn Fn(WorkspaceTransferPhase) -> Result<()>;
fn allow_all(_: WorkspaceTransferPhase) -> Result<()> {
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSnapshotRef {
    pub workspace_id: Uuid,
    pub revision_id: Uuid,
    pub manifest_sha256: String,
}
impl WorkspaceSnapshotRef {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.workspace_id.is_nil() && !self.revision_id.is_nil(),
            "invalid workspace/revision UUID"
        );
        valid_sha(&self.manifest_sha256)
    }
}
/// Every chunk resides in the SAME workspace namespace as this manifest.
/// A revision-local digest filename is not a cross-workspace object store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceChunk {
    pub revision_id: Uuid,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSnapshotFile {
    pub relative_path: String,
    pub bytes: u64,
    pub sha256: String,
    pub chunks: Vec<WorkspaceChunk>,
}
/// Links are metadata only. An external target is NEVER serialized or read.
/// A target is a workspace-root-relative ordinary inventory entry, not the
/// raw symlink text. Unavailable/unsafe links remain explicit repair records.
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum DependencyLinkIssue{OutsideOrUnavailable,HardLinked,UnsafeEntry,TargetNotIncluded}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDependencyLink{
    pub relative_path:String,
    pub target_path:Option<String>,
    pub issue:Option<DependencyLinkIssue>,
}
impl WorkspaceDependencyLink{
    pub fn unresolved(relative_path:String,issue:DependencyLinkIssue)->Self{
        Self{relative_path,target_path:None,issue:Some(issue)}
    }
    pub fn internal(relative_path:String,target_path:String)->Self{
        Self{relative_path,target_path:Some(target_path),issue:None}
    }
}
/// Normalize a symlink's bounded relative spelling without following it.
/// A lexical escape, absolute/drive/ADS target or sensitive locator has no
/// portable target. The host must independently prove any returned target.
pub fn internal_dependency_target(link:&str,target:&str)->Option<String>{
    if target.is_empty()||target.len()>1024||target.starts_with('/')||target.ends_with('/')||target.ends_with("/.")||target.contains(['\\',':','\0'])
        ||target.chars().any(char::is_control){return None;}
    let mut parts:Vec<_>=link.rsplit_once('/').map(|(p,_)|p.split('/').collect()).unwrap_or_default();
    let mut descended=false;
    for component in target.split('/'){
        match component{
            ""|"."=>{},
            ".."=>{
                // Normal/.. could traverse a symlink before climbing. Only
                // a leading parent run is safely equivalent to this spelling.
                if descended{return None}
                parts.pop()?;
            },
            other=>{descended=true;parts.push(other)}
        }
    }
    let result=parts.join("/");
    if result==link||link.strip_prefix(&result).is_some_and(|tail|tail.starts_with('/'))
        ||validate_workspace_snapshot_path(&result).is_err(){return None}
    Some(result)
}
fn link_parent(path:&str)->Option<&str>{path.rsplit_once('/').map(|(p,_)|p)}
/// Finalize exact selected closure; targets that weren't selected remain
/// unresolved (never fetch extra files or follow external dependency stores).
pub fn finalize_dependency_links(mut links:Vec<WorkspaceDependencyLink>,dirs:&[String],files:&[String])->Result<Vec<WorkspaceDependencyLink>>{
    let paths:BTreeSet<_>=dirs.iter().chain(files).map(String::as_str).collect();
    links.sort_by(|a,b|a.relative_path.cmp(&b.relative_path));
    for link in &mut links{
        if link.target_path.as_ref().is_some_and(|target|!paths.contains(target.as_str())){
            link.target_path=None;link.issue=Some(DependencyLinkIssue::TargetNotIncluded);
        }
    }
    validate_dependency_links(&links,dirs,files)?;
    Ok(links)
}
pub fn validate_dependency_links(links:&[WorkspaceDependencyLink],dirs:&[String],files:&[String])->Result<()>{
    ensure!(links.len().saturating_add(dirs.len()).saturating_add(files.len())<=MAX_ENTRIES,"workspace link inventory too large");
    let paths:BTreeSet<_>=dirs.iter().chain(files).map(String::as_str).collect();
    let directory_set:BTreeSet<_>=dirs.iter().map(String::as_str).collect();
    let mut used:BTreeSet<_>=paths.iter().map(|p|folded(p)).collect();
    let mut previous="";
    for link in links{
        let path=&link.relative_path;
        validate_workspace_snapshot_path(path)?;
        ensure!(is_workspace_dependency_path(path)&&previous<path.as_str()
            &&used.insert(folded(path))&&link_parent(path).is_none_or(|p|directory_set.contains(p)),
            "invalid or duplicate dependency link path");
        previous=path;
        match (&link.target_path,&link.issue){
            (Some(target),None)=>{
                validate_workspace_snapshot_path(target)?;
                ensure!(paths.contains(target.as_str())&&target!=path
                    &&!path.strip_prefix(target.as_str()).is_some_and(|v|v.starts_with('/')),
                    "dependency link target is not an ordinary selected workspace entry");
            }
            (None,Some(_))=>{},
            _=>anyhow::bail!("invalid dependency link resolution"),
        }
    }
    Ok(())
}
fn relative_link_target(source:&str,target:&str)->PathBuf{
    let parent:Vec<_>=link_parent(source).map(|p|p.split('/').collect()).unwrap_or_default();
    let target:Vec<_>=target.split('/').collect();
    let common=parent.iter().zip(&target).take_while(|(a,b)|a==b).count();
    let mut path=PathBuf::new();
    for _ in common..parent.len(){path.push("..")}
    for part in &target[common..]{path.push(part)}
    path
}
fn ordinary_parent_chain(root:&Path,relative:&str)->Result<()>{
    let mut dir=root.to_path_buf();
    let parts:Vec<_>=relative.split('/').collect();
    for part in parts.iter().take(parts.len().saturating_sub(1)){
        dir.push(part);
        let meta=fs::symlink_metadata(&dir)?;
        ensure!(meta.is_dir()&&!is_link(&meta),"dependency link parent is not an ordinary directory");
    }
    Ok(())
}
/// Materialize only vetted internal links AFTER the ordinary tree has been
/// staged. No link is traversed during copying, and a failed or external
/// target is reported as unresolved instead of copying target bytes.
pub fn restore_dependency_links(root:&Path,links:&[WorkspaceDependencyLink],dirs:&[String],files:&[String])->Result<Vec<String>>{
    let meta=fs::symlink_metadata(root)?;
    ensure!(meta.is_dir()&&!is_link(&meta),"invalid dependency restoration root");
    validate_dependency_links(links,dirs,files)?;
    let directory_set:BTreeSet<_>=dirs.iter().map(String::as_str).collect();
    let mut unresolved=Vec::new();
    for link in links{
        ordinary_parent_chain(root,&link.relative_path)?;
        let dest=root.join(&link.relative_path);
        match fs::symlink_metadata(&dest){
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            _=>anyhow::bail!("dependency link destination already exists or is unavailable"),
        }
        let Some(target)=&link.target_path else{unresolved.push(link.relative_path.clone());continue};
        ordinary_parent_chain(root,target)?;
        let m=fs::symlink_metadata(root.join(target))?;
        let directory=directory_set.contains(target.as_str());
        ensure!(!is_link(&m)&&if directory{m.is_dir()}else{m.is_file()},"dependency link target changed");
        let spelling=relative_link_target(&link.relative_path,target);
        #[cfg(unix)]
        let result=std::os::unix::fs::symlink(&spelling,&dest);
        #[cfg(not(unix))]
        let result:std::io::Result<()>={
            let _=spelling;
            // Windows reparse creation/privilege/readback requires native
            // acceptance; preserve the verified target as a repair record.
            Err(std::io::Error::other("portable link restoration unavailable"))
        };
        if result.is_err(){
            ensure!(fs::symlink_metadata(&dest).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound),"failed dependency link left unexpected entry");
            unresolved.push(link.relative_path.clone());
        }
    }
    Ok(unresolved)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceSnapshotManifest {
    pub format_version: u32,
    pub workspace_id: Uuid,
    pub revision_id: Uuid,
    pub parent: Option<WorkspaceSnapshotRef>,
    pub chunk_size: usize,
    pub directories: Vec<String>,
    pub files: Vec<WorkspaceSnapshotFile>,
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub dependency_links:Vec<WorkspaceDependencyLink>,
}
fn valid_sha(value: &str) -> Result<()> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid SHA-256"
    );
    Ok(())
}
fn validate_chunk_size(chunk: usize) -> Result<()> {
    ensure!(
        (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&chunk),
        "workspace chunk size outside supported range"
    );
    Ok(())
}
/// Conservative portable selection policy; hidden/internal directories,
/// common credential stores, active databases, journals, and cache/build
/// output are excluded. Explicit review is still required: no name filter
/// can find credentials embedded in arbitrary source or data.
pub fn validate_workspace_snapshot_path(path: &str) -> Result<()> {
    ensure!(!is_root_temporary_path(path),"ephemeral workspace root is excluded");
    validate_workspace_snapshot_path_for_read(path)
}
/// The designated temporary directory is the FIRST workspace-relative
/// component only. A user's nested project source directory foo/tmp stays.
pub fn is_root_temporary_path(path: &str) -> bool {
    litshop_path_policy::is_root_tmp(path)
}
/// A formal dependency directory, at any workspace-relative location. Its
/// complete ordinary contents are project data, not cache/scratch by name.
pub fn is_workspace_dependency_path(path:&str)->bool{
    path.len()<=1024 && path.split('/').any(|part|matches!(folded(part).as_str(),".venv"|"node_modules"))
}
/// Compatibility verifier for already published manifests/archives. Older V1
/// data may contain workspace/tmp; verify its original digest but never
/// materialize these entries. All new writes use the strict validator above.
pub fn validate_workspace_snapshot_path_for_read(path: &str) -> Result<()> {
    litshop_path_policy::reject_sensitive_locator(path)?;
    directory::valid_relative(path)?;
    ensure!(
        path.len() <= 1024 && path.split('/').count() <= 32,
        "workspace path limit exceeded"
    );
    let segments: Vec<_> = path.split('/').collect();
    let mut in_dependency=false;
    for (index, part) in segments.iter().enumerate() {
        let folded = folded(part);
        ensure!(!folded.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            &&!folded.ends_with([' ','.'])&&folded!=".litshop-workspace",
            "ambiguous or reserved normalized workspace path");
        directory::valid_relative(&folded)?;
        in_dependency |= matches!(folded.as_str(),".venv"|"node_modules");
        // Sensitive locators were independently rejected above. Do not
        // apply generic hidden/cache/build/credential-stem name heuristics
        // to real installed dependency source and binary files.
        if in_dependency{continue;}
        let known_project_dotfile = index + 1 == segments.len()
            && matches!(
                folded.as_str(),
                ".gitignore" | ".gitattributes" | ".editorconfig" | ".dockerignore"
            );
        let dependency_lock = matches!(
            folded.as_str(),
            "cargo.lock"
                | "poetry.lock"
                | "uv.lock"
                | "yarn.lock"
                | "pipfile.lock"
                | "composer.lock"
                | "gemfile.lock"
        );
        let stem = folded.split('.').next().unwrap_or("");
        ensure!(
            !matches!(
                stem,
                "credential"
                    | "credentials"
                    | "secret"
                    | "secrets"
                    | "password"
                    | "passwords"
                    | "token"
                    | "tokens"
                    | "id_rsa"
                    | "id_dsa"
                    | "id_ecdsa"
                    | "id_ed25519"
            ),
            "excluded workspace credential path"
        );
        ensure!(
            (!folded.starts_with('.') || known_project_dotfile)
                && !matches!(
                    folded.as_str(),
                    "cache"
                        | "caches"
                        | "credentials"
                        | "secrets"
                        | "node_modules"
                        | "target"
                        | "__pycache__"
                        | "credential"
                        | "auth"
                        | "password"
                        | "passwords"
                        | "token"
                        | "tokens"
                        | "id_rsa"
                        | "id_dsa"
                        | "id_ecdsa"
                        | "id_ed25519"
                        | "known_hosts"
                        | "thumbs.db"
                        | "desktop.ini"
                        | "con"
                        | "prn"
                        | "aux"
                        | "nul"
                ),
            "excluded workspace control/cache/credential path"
        );
        ensure!(
            (dependency_lock || !folded.ends_with(".lock"))
                && ![
                    ".sqlite", ".sqlite3", ".db", ".db3", "-wal", "-shm", "-journal", ".wal",
                    ".shm", ".pem", ".key", ".pfx", ".p12", ".kdbx", ".jks", ".env"
                ]
                .iter()
                .any(|suffix| folded.ends_with(suffix)),
            "excluded workspace database/lock/credential path"
        );

    }
    Ok(())
}
fn folded(s: &str) -> String {
    s.nfkc()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .nfkc()
        .collect()
}
fn parent_directories(path: &str, dirs: &mut BTreeSet<String>) {
    let mut p = path;
    while let Some((parent, _)) = p.rsplit_once('/') {
        dirs.insert(parent.to_owned());
        p = parent;
    }
}
fn validate_paths(dirs: &[String], files: &[String]) -> Result<()> {
    ensure!(
        files.len() <= MAX_FILES && dirs.len().saturating_add(files.len()) <= MAX_ENTRIES,
        "workspace inventory too large"
    );
    let mut folded_names = BTreeSet::new();
    let mut seen_dirs = BTreeSet::new();
    let check = |p: &str, last: &str, names: &mut BTreeSet<String>| -> Result<()> {
        validate_workspace_snapshot_path_for_read(p)?;
        ensure!(
            last < p && names.insert(folded(p)),
            "duplicate, case-fold collision or unsorted workspace path"
        );
        Ok(())
    };
    let mut last = "";
    for path in dirs {
        check(path, last, &mut folded_names)?;
        if let Some((p, _)) = path.rsplit_once('/') {
            ensure!(seen_dirs.contains(p), "workspace directory parent absent");
        }
        seen_dirs.insert(path.as_str());
        last = path;
    }
    last = "";
    for path in files {
        check(path, last, &mut folded_names)?;
        if let Some((p, _)) = path.rsplit_once('/') {
            ensure!(seen_dirs.contains(p), "workspace file parent absent");
        }
        last = path;
    }
    Ok(())
}
impl WorkspaceSnapshotManifest {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.format_version == 1 && !self.workspace_id.is_nil() && !self.revision_id.is_nil(),
            "invalid workspace manifest identity"
        );
        validate_chunk_size(self.chunk_size)?;
        if let Some(parent) = &self.parent {
            parent.validate()?;
            ensure!(
                parent.workspace_id == self.workspace_id && parent.revision_id != self.revision_id,
                "invalid workspace predecessor"
            );
        }
        validate_paths(
            &self.directories,
            &self
                .files
                .iter()
                .map(|f| f.relative_path.clone())
                .collect::<Vec<_>>(),
        )?;
        validate_dependency_links(&self.dependency_links,&self.directories,
            &self.files.iter().map(|f|f.relative_path.clone()).collect::<Vec<_>>())?;
        let mut total = 0u64;
        let mut chunk_count = 0usize;
        for file in &self.files {
            valid_sha(&file.sha256)?;
            ensure!(
                file.bytes <= MAX_WORKSPACE_SNAPSHOT_FILE_BYTES as u64,
                "workspace file exceeds secure read limit"
            );
            total = total
                .checked_add(file.bytes)
                .context("workspace size overflow")?;
            ensure!(
                total <= MAX_WORKSPACE_SNAPSHOT_BYTES,
                "workspace snapshot byte limit exceeded"
            );
            chunk_count = chunk_count
                .checked_add(file.chunks.len())
                .context("workspace chunk count overflow")?;
            ensure!(chunk_count <= MAX_CHUNKS, "workspace chunk limit exceeded");
            let mut remaining = file.bytes;
            for chunk in &file.chunks {
                ensure!(
                    !chunk.revision_id.is_nil()
                        && (self.parent.is_some() || chunk.revision_id == self.revision_id),
                    "chunk has invalid workspace revision"
                );
                valid_sha(&chunk.sha256)?;
                ensure!(
                    remaining > 0 && chunk.bytes == remaining.min(self.chunk_size as u64),
                    "incorrect workspace chunk boundary"
                );
                remaining -= chunk.bytes;
            }
            ensure!(remaining == 0, "incomplete workspace file chunk list");
            if file.bytes == 0 {
                ensure!(file.sha256 == sha(&[]), "invalid empty workspace file hash");
            }
        }
        Ok(())
    }
    fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let bytes = serde_json::to_vec(self)?;
        ensure!(
            bytes.len() <= MAX_MANIFEST_BYTES,
            "workspace manifest too large"
        );
        Ok(bytes)
    }
    fn reference(&self, bytes: &[u8]) -> WorkspaceSnapshotRef {
        WorkspaceSnapshotRef {
            workspace_id: self.workspace_id,
            revision_id: self.revision_id,
            manifest_sha256: sha(bytes),
        }
    }
}
/// Copies only explicitly selected bytes into a private immutable local spool.
/// The caller must use its owner-reviewed workspace read/dir authority, not a
/// provider path or arbitrary filesystem read. The returned inventory is the
/// exact snapshot to present for approval; later source edits are not included.
pub struct PreparedWorkspaceSnapshot {
    manifest: WorkspaceSnapshotManifest,
    spool: TempDir,
}
impl PreparedWorkspaceSnapshot {
    pub fn prepare(
        workspace_id: Uuid,
        paths: Vec<String>,
        explicit_dirs: Vec<String>,
        chunk_size: usize,
        read_selected: impl FnMut(&str) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        Self::prepare_with_dependency_links(workspace_id,paths,explicit_dirs,Vec::new(),chunk_size,read_selected)
    }
    pub fn prepare_with_dependency_links(
        workspace_id:Uuid,mut paths:Vec<String>,explicit_dirs:Vec<String>,links:Vec<WorkspaceDependencyLink>,
        chunk_size:usize,mut read_selected:impl FnMut(&str)->Result<Vec<u8>>,
    )->Result<Self>{
        ensure!(!workspace_id.is_nil(), "invalid workspace UUID");
        validate_chunk_size(chunk_size)?;
        ensure!(
            paths.len() <= MAX_FILES && paths.len().saturating_add(explicit_dirs.len()).saturating_add(links.len()) <= MAX_ENTRIES,
            "workspace selection too large; use a separately reviewed subset rather than truncated data"
        );
        paths.sort();
        let mut dirs = BTreeSet::new();
        for dir in explicit_dirs {
            validate_workspace_snapshot_path(&dir)?;
            dirs.insert(dir.clone());
            parent_directories(&dir, &mut dirs);
            ensure!(
                dirs.len().saturating_add(paths.len()) <= MAX_ENTRIES,
                "workspace inventory too large"
            );
        }
        for path in &paths {
            validate_workspace_snapshot_path(path)?;
            parent_directories(path, &mut dirs);
            ensure!(
                dirs.len().saturating_add(paths.len()) <= MAX_ENTRIES,
                "workspace inventory too large"
            );
        }
        for link in &links{
            validate_workspace_snapshot_path(&link.relative_path)?;
            parent_directories(&link.relative_path,&mut dirs);
        }
        let directories: Vec<_> = dirs.into_iter().collect();
        validate_paths(&directories, &paths)?;
        let dependency_links=finalize_dependency_links(links,&directories,&paths)?;
        let spool = tempfile::Builder::new()
            .prefix("litshop-workspace-capture-")
            .tempdir()?;
        let revision_id = Uuid::new_v4();
        let mut files = Vec::with_capacity(paths.len());
        let mut total = 0u64;
        for (i, relative_path) in paths.into_iter().enumerate() {
            let data = read_selected(&relative_path)?;
            ensure!(
                data.len() <= MAX_WORKSPACE_SNAPSHOT_FILE_BYTES,
                "workspace file exceeds secure read limit"
            );
            total = total
                .checked_add(data.len() as u64)
                .context("workspace size overflow")?;
            ensure!(
                total <= MAX_WORKSPACE_SNAPSHOT_BYTES,
                "workspace snapshot byte limit exceeded"
            );
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(spool.path().join(i.to_string()))?;
            file.write_all(&data)?;
            file.sync_all()?;
            files.push(WorkspaceSnapshotFile {
                relative_path,
                bytes: data.len() as u64,
                sha256: sha(&data),
                chunks: data
                    .chunks(chunk_size)
                    .map(|b| WorkspaceChunk {
                        revision_id,
                        bytes: b.len() as u64,
                        sha256: sha(b),
                    })
                    .collect(),
            });
        }
        let manifest = WorkspaceSnapshotManifest {
            format_version: 1,
            workspace_id,
            revision_id,
            parent: None,
            chunk_size,
            directories,
            files,
            dependency_links,
        };
        manifest.encode()?;
        Ok(Self { manifest, spool })
    }
    /// The exact selected inventory; no original absolute paths or content.
    pub fn review(&self) -> &WorkspaceSnapshotManifest {
        &self.manifest
    }
    fn read_file(&self, i: usize, file: &WorkspaceSnapshotFile) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        File::open(self.spool.path().join(i.to_string()))?
            .take(file.bytes + 1)
            .read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == file.bytes && sha(&data) == file.sha256,
            "reviewed workspace spool changed"
        );
        Ok(data)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    format_version: u32,
    workspace_id: Uuid,
    snapshot: Option<WorkspaceSnapshotRef>,
}
impl Head {
    fn validate(&self, workspace: Uuid) -> Result<()> {
        ensure!(
            self.format_version == 1 && self.workspace_id == workspace && !workspace.is_nil(),
            "workspace HEAD identity mismatch"
        );
        if let Some(snapshot) = &self.snapshot {
            snapshot.validate()?;
            ensure!(
                snapshot.workspace_id == workspace,
                "workspace HEAD crossed namespace"
            );
        }
        Ok(())
    }
    fn empty(workspace_id: Uuid) -> Self {
        Self {
            format_version: 1,
            workspace_id,
            snapshot: None,
        }
    }
}
type RemotePath = Vec<String>;
fn prefix(workspace: Uuid) -> RemotePath {
    vec![DOMAIN.into(), workspace.to_string()]
}
fn at_head(workspace: Uuid) -> RemotePath {
    let mut p = prefix(workspace);
    p.push("HEAD.json".into());
    p
}
fn revision(workspace: Uuid, revision_id: Uuid) -> RemotePath {
    let mut p = prefix(workspace);
    p.extend(["revisions".into(), revision_id.to_string()]);
    p
}
fn at_manifest(r: &WorkspaceSnapshotRef) -> RemotePath {
    let mut p = revision(r.workspace_id, r.revision_id);
    p.push("manifest.json".into());
    p
}
fn at_chunk(workspace: Uuid, chunk: &WorkspaceChunk) -> RemotePath {
    let mut p = revision(workspace, chunk.revision_id);
    p.extend(["chunks".into(), chunk.sha256.clone()]);
    p
}
fn strings(p: &[String]) -> Vec<&str> {
    p.iter().map(String::as_str).collect()
}
trait Remote {
    fn get(&self, path: &[String], max: usize) -> Result<Option<(Vec<u8>, String)>>;
    fn prepare_write(&self, workspace: Uuid, revision_id: Uuid) -> Result<()>;
    fn create(&self, path: &[String], data: &[u8]) -> Result<()>;
    fn commit(
        &self,
        path: &[String],
        previous_tag: &str,
        previous: &[u8],
        data: &[u8],
        check: TransferCheck<'_>,
    ) -> Result<()>;
}
impl Remote for DavClient {
    fn get(&self, path: &[String], max: usize) -> Result<Option<(Vec<u8>, String)>> {
        self.get_tagged(&strings(path), max)
    }
    fn prepare_write(&self, workspace: Uuid, rev: Uuid) -> Result<()> {
        // A library-specific plaintext child client must not accidentally
        // publish this independent domain beneath a literature namespace.
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client, not a library-scoped client"
        );
        self.probe_webdav_write_capabilities()?;
        let mut rel = revision(workspace, rev);
        rel.push("chunks".into());
        for i in 1..=rel.len() {
            self.mkcol(&strings(&rel[..i]))?;
        }
        Ok(())
    }
    fn create(&self, path: &[String], data: &[u8]) -> Result<()> {
        if let Some((existing, _)) = Remote::get(self, path, data.len())? {
            ensure!(existing == data, "immutable workspace object collision");
            return Ok(());
        }
        let response = self
            .request(Method::PUT, &strings(path))?
            .header(IF_NONE_MATCH, "*")
            .body(data.to_vec())
            .send();
        if let Ok(r) = &response {
            ensure!(
                r.status().is_success() || r.status() == StatusCode::PRECONDITION_FAILED,
                "workspace immutable PUT failed with {}; existing data retained",
                r.status()
            );
        }
        let (confirmed, _) =
            Remote::get(self, path, data.len())?.context("workspace immutable PUT unconfirmed")?;
        ensure!(confirmed == data, "workspace immutable object collision");
        Ok(())
    }
    fn commit(
        &self,
        path: &[String],
        tag: &str,
        previous: &[u8],
        data: &[u8],
        check: TransferCheck<'_>,
    ) -> Result<()> {
        let names = strings(path);
        let lock = self.lock_pointer(&names)?;
        let result = (|| -> Result<()> {
            let (current, current_tag) = Remote::get(self, path, MAX_HEAD_BYTES)?
                .context("workspace HEAD missing during commit")?;
            if current == data {
                return Ok(());
            }
            ensure!(
                current == previous && current_tag == tag,
                "workspace synchronization conflict: HEAD changed; both candidates retained"
            );
            check(WorkspaceTransferPhase::CommitHead)?;
            let response = self
                .request(Method::PUT, &names)?
                .header(IF_MATCH, HeaderValue::from_str(tag)?)
                .header("If", HeaderValue::from_str(&format!("({lock})"))?)
                .body(data.to_vec())
                .send();
            if let Ok(r) = &response {
                ensure!(
                    r.status().is_success(),
                    "workspace HEAD conditional PUT failed with {}; candidate retained",
                    r.status()
                );
            }
            let (confirmed, _) = Remote::get(self, path, MAX_HEAD_BYTES)?
                .context("workspace HEAD publication unconfirmed")?;
            ensure!(
                confirmed == data,
                "workspace HEAD publication unconfirmed; candidate retained"
            );
            Ok(())
        })();
        let release = self.unlock_pointer(&names, &lock);
        result?;
        release.context(
            "workspace revision may be published, but lock release failed; retry after expiry",
        )
    }
}
fn load_head(remote: &impl Remote, workspace: Uuid) -> Result<Option<(Head, Vec<u8>, String)>> {
    ensure!(!workspace.is_nil(), "invalid workspace UUID");
    remote
        .get(&at_head(workspace), MAX_HEAD_BYTES)?
        .map(|(bytes, tag)| {
            directory::strong_tag(&tag)?;
            let h: Head = serde_json::from_slice(&bytes)?;
            h.validate(workspace)?;
            Ok((h, bytes, tag))
        })
        .transpose()
}
fn load_manifest(
    remote: &impl Remote,
    pin: &WorkspaceSnapshotRef,
) -> Result<WorkspaceSnapshotManifest> {
    pin.validate()?;
    let (bytes, _) = remote
        .get(&at_manifest(pin), MAX_MANIFEST_BYTES)?
        .context("workspace manifest missing")?;
    ensure!(
        sha(&bytes) == pin.manifest_sha256,
        "workspace manifest digest mismatch"
    );
    let m: WorkspaceSnapshotManifest = serde_json::from_slice(&bytes)?;
    m.validate()?;
    ensure!(
        m.workspace_id == pin.workspace_id && m.revision_id == pin.revision_id,
        "workspace manifest identity mismatch"
    );
    Ok(m)
}
fn get_chunk(remote: &impl Remote, workspace: Uuid, chunk: &WorkspaceChunk) -> Result<Vec<u8>> {
    let (data, _) = remote
        .get(&at_chunk(workspace, chunk), usize::try_from(chunk.bytes)?)?
        .context("workspace chunk missing")?;
    ensure!(
        data.len() as u64 == chunk.bytes && sha(&data) == chunk.sha256,
        "workspace chunk digest/length mismatch"
    );
    Ok(data)
}
fn verify_files(
    remote: &impl Remote,
    m: &WorkspaceSnapshotManifest,
    mut output: impl FnMut(&str) -> Result<Box<dyn Write>>,
    phase: WorkspaceTransferPhase,
    check: TransferCheck<'_>,
) -> Result<()> {
    m.validate()?;
    for file in &m.files {
        check(phase)?;
        let mut dst = output(&file.relative_path)?;
        let mut digest = Sha256::new();
        for chunk in &file.chunks {
            check(phase)?;
            let bytes = get_chunk(remote, m.workspace_id, chunk)?;
            digest.update(&bytes);
            dst.write_all(&bytes)?;
        }
        ensure!(
            format!("{:x}", digest.finalize()) == file.sha256,
            "workspace full file digest mismatch"
        );
        dst.flush()?;
    }
    Ok(())
}
fn verify_manifest(
    remote: &impl Remote,
    pin: &WorkspaceSnapshotRef,
    phase: WorkspaceTransferPhase,
    check: TransferCheck<'_>,
) -> Result<WorkspaceSnapshotManifest> {
    check(phase)?;
    let m = load_manifest(remote, pin)?;
    verify_files(remote, &m, |_| Ok(Box::new(std::io::sink())), phase, check)?;
    check(phase)?;
    Ok(m)
}
fn same_inventory(a: &WorkspaceSnapshotManifest, b: &WorkspaceSnapshotManifest) -> bool {
    a.workspace_id == b.workspace_id
        && a.revision_id == b.revision_id
        && a.chunk_size == b.chunk_size
        && a.directories == b.directories
        && a.dependency_links == b.dependency_links
        && a.files.len() == b.files.len()
        && a.files.iter().zip(&b.files).all(|(x, y)| {
            x.relative_path == y.relative_path && x.bytes == y.bytes && x.sha256 == y.sha256
        })
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePublication {
    pub snapshot: WorkspaceSnapshotRef,
    pub reused_chunks: usize,
    pub new_chunks: usize,
    pub already_published: bool,
}
fn publish(
    remote: &impl Remote,
    prepared: &PreparedWorkspaceSnapshot,
    expected: Option<&WorkspaceSnapshotRef>,
    approved: bool,
    check: TransferCheck<'_>,
) -> Result<WorkspacePublication> {
    ensure!(
        approved,
        "explicit approval of exact workspace snapshot/network publication required"
    );
    prepared.manifest.validate()?;
    ensure!(!prepared.manifest.directories.iter().any(|p|is_root_temporary_path(p))
        &&!prepared.manifest.files.iter().any(|f|is_root_temporary_path(&f.relative_path)),
        "ephemeral workspace root cannot be published");
    let workspace = prepared.manifest.workspace_id;
    let rev = prepared.manifest.revision_id;
    if let Some(expected) = expected {
        expected.validate()?;
        ensure!(
            expected.workspace_id == workspace && expected.revision_id != rev,
            "workspace predecessor differs"
        );
    }
    // Don't alter remote state before validating the exact expected HEAD.
    check(WorkspaceTransferPhase::CheckHead)?;
    let initial = load_head(remote, workspace)?;
    if let Some(pin) = initial.as_ref().and_then(|(h, _, _)| h.snapshot.as_ref()) {
        if pin.revision_id == rev {
            let manifest =
                verify_manifest(remote, pin, WorkspaceTransferPhase::ConfirmPublished, check)?;
            ensure!(
                manifest.parent.as_ref() == expected
                    && same_inventory(&manifest, &prepared.manifest),
                "published revision differs from reviewed snapshot"
            );
            return Ok(WorkspacePublication {
                snapshot: pin.clone(),
                reused_chunks: 0,
                new_chunks: 0,
                already_published: true,
            });
        }
    }
    ensure!(
        initial.as_ref().and_then(|(h, _, _)| h.snapshot.as_ref()) == expected,
        "workspace synchronization conflict: expected predecessor differs"
    );
    let previous = expected
        .map(|p| verify_manifest(remote, p, WorkspaceTransferPhase::VerifyParent, check))
        .transpose()?;
    check(WorkspaceTransferPhase::PrepareRemote)?;
    remote.prepare_write(workspace, rev)?;
    check(WorkspaceTransferPhase::PrepareRemote)?;
    let (head, head_bytes, tag) = match initial {
        Some(head) => head,
        None => {
            let empty = Head::empty(workspace);
            remote.create(&at_head(workspace), &serde_json::to_vec(&empty)?)?;
            load_head(remote, workspace)?.context("workspace HEAD creation unconfirmed")?
        }
    };
    ensure!(
        head.snapshot.as_ref() == expected,
        "workspace HEAD changed before upload"
    );
    let mut candidate = prepared.manifest.clone();
    candidate.parent = expected.cloned();
    let old_files: BTreeMap<_, _> = previous
        .as_ref()
        .into_iter()
        .flat_map(|m| &m.files)
        .map(|f| (f.relative_path.as_str(), f))
        .collect();
    let mut reused_chunks = 0usize;
    let mut new_chunks = 0usize;
    for (i, file) in candidate.files.iter_mut().enumerate() {
        check(WorkspaceTransferPhase::UploadChunks)?;
        let data = prepared.read_file(i, file)?;
        let old = old_files.get(file.relative_path.as_str());
        for (n, (chunk, bytes)) in file
            .chunks
            .iter_mut()
            .zip(data.chunks(candidate.chunk_size))
            .enumerate()
        {
            check(WorkspaceTransferPhase::UploadChunks)?;
            ensure!(
                sha(bytes) == chunk.sha256 && bytes.len() as u64 == chunk.bytes,
                "reviewed workspace spool chunk changed"
            );
            // Only the same path and offset in the verified direct parent.
            if let Some(prior) = old
                .filter(|_| {
                    previous
                        .as_ref()
                        .is_some_and(|m| m.chunk_size == candidate.chunk_size)
                })
                .and_then(|f| f.chunks.get(n))
                .filter(|c| c.bytes == chunk.bytes && c.sha256 == chunk.sha256)
            {
                *chunk = prior.clone();
                reused_chunks += 1;
            } else {
                remote.create(&at_chunk(workspace, chunk), bytes)?;
                new_chunks += 1;
            }
        }
    }
    check(WorkspaceTransferPhase::PublishManifest)?;
    let bytes = candidate.encode()?;
    let reference = candidate.reference(&bytes);
    remote.create(&at_manifest(&reference), &bytes)?;
    // Read back every candidate file/chunk, including reused chunks, before
    // touching HEAD. Interruption leaves previous HEAD and every byte intact.
    ensure!(
        verify_manifest(
            remote,
            &reference,
            WorkspaceTransferPhase::VerifyCandidate,
            check
        )? == candidate,
        "workspace manifest changed"
    );
    remote.commit(
        &at_head(workspace),
        &tag,
        &head_bytes,
        &serde_json::to_vec(&Head {
            format_version: 1,
            workspace_id: workspace,
            snapshot: Some(reference.clone()),
        })?,
        check,
    )?;
    Ok(WorkspacePublication {
        snapshot: reference,
        reused_chunks,
        new_chunks,
        already_published: false,
    })
}

/// A verified new private directory, never the current workspace. Dropping it
/// cancels restore. Retaining it requires a separate explicit owner decision.
/// No automatic merge, replacement, or deletion of any local data.
pub struct StagedWorkspaceRestore {
    manifest: WorkspaceSnapshotManifest,
    snapshot: WorkspaceSnapshotRef,
    directory: TempDir,
    unresolved_links:Vec<String>,
}
impl StagedWorkspaceRestore {
    pub fn manifest(&self) -> &WorkspaceSnapshotManifest {
        &self.manifest
    }
    pub fn snapshot(&self) -> &WorkspaceSnapshotRef {
        &self.snapshot
    }
    pub fn unresolved_links(&self)->&[String]{&self.unresolved_links}
    pub fn retain(self, approved: bool) -> Result<PathBuf> {
        ensure!(
            approved,
            "explicit staged restore retention approval required"
        );
        verify_staged_tree(self.directory.path(), &self.manifest,&self.unresolved_links)?;
        if !self.manifest.dependency_links.is_empty(){
            // Local receipt in the new private workspace only. This reserved
            // hidden name cannot originate from a remote workspace manifest.
            let mut report=OpenOptions::new().create_new(true).write(true)
                .open(self.directory.path().join(".litshop-dependency-links.json"))?;
            serde_json::to_writer(&mut report,&serde_json::json!({
                "links":self.manifest.dependency_links,"unresolved":self.unresolved_links
            }))?;
            report.sync_all()?;
        }
        Ok(self.directory.keep())
    }
}
// Re-hash the newly created private stage immediately before releasing it.
// The stage directory itself is never exposed before retention approval.
// Directory aliases already fail create_dir/create_new during reception.
fn verify_staged_tree(root: &Path, m: &WorkspaceSnapshotManifest, unresolved:&[String]) -> Result<()> {
    let dirs: BTreeSet<_> = m.directories.iter().filter(|p|!is_root_temporary_path(p)).map(String::as_str).collect();
    let files: BTreeMap<_, _> = m
        .files
        .iter()
        .filter(|f|!is_root_temporary_path(&f.relative_path))
        .map(|f| (f.relative_path.as_str(), f))
        .collect();
    let unresolved:BTreeSet<_>=unresolved.iter().map(String::as_str).collect();
    let links:BTreeMap<_,_>=m.dependency_links.iter().filter_map(|link|
        link.target_path.as_ref().filter(|_|!unresolved.contains(link.relative_path.as_str()))
            .map(|target|(link.relative_path.as_str(),target.as_str()))).collect();
    ensure!(m.dependency_links.iter().all(|link|link.target_path.is_some()||unresolved.contains(link.relative_path.as_str())),
        "unresolved dependency link report incomplete");
    let mut seen_links=BTreeSet::new();
    let mut fresh_tmp=false;
    let mut seen_dirs = BTreeSet::new();
    let mut seen_files = BTreeSet::new();
    let mut pending = vec![(String::new(), root.to_path_buf())];
    while let Some((rel, dir)) = pending.pop() {
        let meta = fs::symlink_metadata(&dir)?;
        ensure!(
            meta.is_dir() && !is_link(&meta),
            "invalid staged workspace directory"
        );
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let name = item
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("invalid staged workspace name"))?;
            let rel = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            let meta = fs::symlink_metadata(item.path())?;
            if is_link(&meta){
                let target=links.get(rel.as_str()).context("unexpected staged dependency link")?;
                ensure!(seen_links.insert(rel.clone())&&fs::read_link(item.path())?==relative_link_target(&rel,target),
                    "staged dependency link changed");
                continue;
            }
            if is_root_temporary_path(&rel) {
                ensure!(!fresh_tmp&&rel=="tmp"&&meta.is_dir()
                    &&fs::read_dir(item.path())?.next().is_none(),"invalid fresh workspace temporary directory");
                #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;
                    ensure!(meta.permissions().mode()&0o777==0o700,"workspace temporary directory not private");}
                fresh_tmp=true;
                continue;
            }
            if meta.is_dir() {
                ensure!(
                    dirs.contains(rel.as_str()) && seen_dirs.insert(rel.clone()),
                    "unexpected staged workspace directory"
                );
                pending.push((rel, item.path()));
            } else {
                let expected = files
                    .get(rel.as_str())
                    .context("unexpected staged workspace file")?;
                ensure!(
                    meta.is_file() && meta.len() == expected.bytes && seen_files.insert(rel),
                    "invalid staged workspace file"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(meta.nlink() == 1, "staged workspace hard link");
                }
                let mut f = File::open(item.path())?;
                let mut digest = Sha256::new();
                let count = std::io::copy(
                    &mut (&mut f).take(expected.bytes + 1),
                    &mut DigestWriter(&mut digest),
                )?;
                ensure!(
                    count == expected.bytes
                        && format!("{:x}", digest.finalize()) == expected.sha256,
                    "staged workspace file changed"
                );
            }
        }
    }
    ensure!(
        fresh_tmp && seen_dirs.len() == dirs.len() && seen_files.len() == files.len()&&seen_links.len()==links.len(),
        "staged workspace inventory incomplete"
    );
    Ok(())
}
fn is_link(meta: &fs::Metadata) -> bool {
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
struct DigestWriter<'a>(&'a mut Sha256);
impl Write for DigestWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn restore(
    remote: &impl Remote,
    pin: &WorkspaceSnapshotRef,
    approved: bool,
    check: TransferCheck<'_>,
) -> Result<StagedWorkspaceRestore> {
    ensure!(
        approved,
        "explicit workspace snapshot download approval required"
    );
    check(WorkspaceTransferPhase::DownloadManifest)?;
    let m = load_manifest(remote, pin)?;
    check(WorkspaceTransferPhase::DownloadFiles)?;
    let directory = tempfile::Builder::new()
        .prefix("litshop-workspace-restore-")
        .tempdir()?;
    for dir in &m.directories {
        check(WorkspaceTransferPhase::DownloadFiles)?;
        // Legacy tmp entries are digest-verified but never materialized.
        if is_root_temporary_path(dir){continue;}
        // Do not accept already-existing names (including OS aliases).
        fs::create_dir(directory.path().join(dir))?;
    }
    struct SyncFile(File);
    impl Write for SyncFile {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.sync_all()
        }
    }
    verify_files(
        remote,
        &m,
        |path| {
            if is_root_temporary_path(path){return Ok(Box::new(std::io::sink()));}
            Ok(Box::new(SyncFile(
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(directory.path().join(path))?,
            )))
        },
        WorkspaceTransferPhase::DownloadFiles,
        check,
    )?;
    check(WorkspaceTransferPhase::VerifyStage)?;
    let mut fresh=fs::DirBuilder::new();
    #[cfg(unix)]{use std::os::unix::fs::DirBuilderExt;fresh.mode(0o700);}
    fresh.create(directory.path().join("tmp"))?;
    let portable_dirs=m.directories.iter().filter(|p|!is_root_temporary_path(p)).cloned().collect::<Vec<_>>();
    let portable_files=m.files.iter().filter(|f|!is_root_temporary_path(&f.relative_path)).map(|f|f.relative_path.clone()).collect::<Vec<_>>();
    let unresolved_links=restore_dependency_links(directory.path(),&m.dependency_links,&portable_dirs,&portable_files)?;
    verify_staged_tree(directory.path(), &m,&unresolved_links)?;
    check(WorkspaceTransferPhase::VerifyStage)?;
    Ok(StagedWorkspaceRestore {
        manifest: m,
        snapshot: pin.clone(),
        directory,
        unresolved_links,
    })
}
impl DavClient {
    /// Dedicated workspace endpoint, immutable owner-reviewed route, no
    /// ambient proxy fallback and no network request during construction.
    pub fn for_workspace(
        base_url: &str,
        username: Option<&str>,
        password: Option<&str>,
        route: &litshop_network::ResolvedRoute,
    ) -> Result<Self> {
        let (base, _) = Self::validated_endpoint(base_url, username, password)?;
        let client = route.blocking_client_builder()?.build()?;
        Ok(Self::from_validated(base, client, username, password))
    }
    /// Explicit owner discovery of this workspace only. An absent HEAD is not
    /// a failure and must be distinguished from a corrupt/unreachable origin.
    pub fn workspace_snapshot_head(
        &self,
        workspace_id: Uuid,
    ) -> Result<Option<WorkspaceSnapshotRef>> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        Ok(load_head(self, workspace_id)?.and_then(|(h, _, _)| h.snapshot))
    }
    pub fn workspace_snapshot_manifest(
        &self,
        pin: &WorkspaceSnapshotRef,
    ) -> Result<WorkspaceSnapshotManifest> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        load_manifest(self, pin)
    }
    pub fn publish_workspace_snapshot(
        &self,
        prepared: &PreparedWorkspaceSnapshot,
        expected: Option<&WorkspaceSnapshotRef>,
        approved: bool,
    ) -> Result<WorkspacePublication> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        publish(self, prepared, expected, approved, &allow_all)
    }
    pub fn stage_workspace_restore(
        &self,
        pin: &WorkspaceSnapshotRef,
        approved: bool,
    ) -> Result<StagedWorkspaceRestore> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        restore(self, pin, approved, &allow_all)
    }
    pub fn publish_workspace_snapshot_guarded(
        &self,
        prepared: &PreparedWorkspaceSnapshot,
        expected: Option<&WorkspaceSnapshotRef>,
        approved: bool,
        check: &dyn Fn(WorkspaceTransferPhase) -> Result<()>,
    ) -> Result<WorkspacePublication> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        publish(self, prepared, expected, approved, check)
    }
    pub fn stage_workspace_restore_guarded(
        &self,
        pin: &WorkspaceSnapshotRef,
        approved: bool,
        check: &dyn Fn(WorkspaceTransferPhase) -> Result<()>,
    ) -> Result<StagedWorkspaceRestore> {
        ensure!(
            self.plaintext.is_none(),
            "use a dedicated workspace WebDAV client"
        );
        restore(self, pin, approved, check)
    }
}
