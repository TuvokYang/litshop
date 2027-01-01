//! Mediated, project-owned research files. No execution, absolute-path tool
//! inputs, or direct Agent filesystem authority. Linux and conservatively
//! guarded Windows NTFS backends; other platforms fail closed.
//!
//! Exclusive leases serialize cooperating Litshop writers. Private ownership,
//! Linux O_NOFOLLOW/openat2 and mount-boundary checks, or Windows pinned
//! handle-relative NTFS access and private ACLs, reject unsafe paths. A separate
//! process running as the same OS user is not an adversary this API can fence:
//! no ordinary file API provides a hash-conditional rename against that actor.
//! Such concurrent changes are detected where possible; displaced data remains
//! in the transaction directory rather than being destroyed.
use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub const MAX_READ_BYTES: usize = 128 * 1024;
pub const MAX_WRITE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// The owner-only archive limit is distinct from the bounded Agent file API.
pub const MAX_ARCHIVE_FILE_BYTES: u64 = 10 * 1024 * 1024 * 1024;
pub const MAX_LIST_ENTRIES: usize = 256;
const CONTROL: &str = ".litshop-workspace";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelativePath(String);
impl RelativePath {
    pub fn new(value: impl Into<String>) -> Result<Self> {
        let value = value.into();
        litshop_plugins::validate_workspace_relative_path(&value)?;
        Ok(Self(value))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    fn parent_and_name(&self) -> (&str, &str) {
        self.0.rsplit_once('/').unwrap_or(("", &self.0))
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRights {
    pub list: bool,
    pub read: bool,
    pub write: bool,
    pub delete: bool,
}
impl WorkspaceRights {
    pub const READ_ONLY: Self = Self {
        list: true,
        read: true,
        write: false,
        delete: false,
    };
    pub const ALL: Self = Self {
        list: true,
        read: true,
        write: true,
        delete: true,
    };
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteExpectation {
    Missing,
    Sha256(String),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceEntry {
    pub path: String,
    pub kind: EntryKind,
    pub size: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceList {
    pub entries: Vec<WorkspaceEntry>,
    pub truncated: bool,
    pub skipped_unsafe: usize,
    /// Host-only count. No sensitive path names enter tool output or archive
    /// inventories. Distinguish deliberate exclusions from damaged entries.
    #[serde(skip)]
    pub skipped_sensitive: usize,
    /// Owner-only portable dependency observations, never serialized in a
    /// normal Agent listing and never followed for filesystem reads.
    #[serde(skip)]
    pub dependency_links:Vec<litshop_sync::workspace_webdav::WorkspaceDependencyLink>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceRead {
    pub path: String,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub total_bytes: u64,
    pub sha256: String,
}
/// Digest of the complete file actually streamed by a reviewed archive read.
/// A caller must discard its entire staged archive if any read fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceArchiveRead {
    pub total_bytes: u64,
    pub sha256: String,
}

/// Copy only the confirmed length, in bounded blocks, with no whole-file
/// allocation. The platform still verifies pinned handle/path/parent identity
/// and metadata after this copy before the receipt may be returned.
#[cfg(any(target_os = "linux", windows))]
fn copy_archive_bytes(
    input: &mut dyn std::io::Read,
    out: &mut dyn std::io::Write,
    expected: u64,
    current: &dyn Fn() -> bool,
) -> Result<WorkspaceArchiveRead> {
    ensure!(current(), "workspace archive read canceled or revoked");
    ensure!(expected <= MAX_ARCHIVE_FILE_BYTES, "workspace archive file exceeds 10 GiB");
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        ensure!(current(), "workspace archive read canceled or revoked");
        let n = match input.read(&mut buffer) {
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        ensure!(current(), "workspace archive read canceled or revoked");
        if n == 0 {
            break;
        }
        total += n as u64;
        ensure!(total <= expected, "workspace archive source grew during read");
        digest.update(&buffer[..n]);
        out.write_all(&buffer[..n])?;
    }
    ensure!(total == expected, "workspace archive source shrank during read");
    ensure!(current(), "workspace archive read canceled or revoked");
    Ok(WorkspaceArchiveRead {
        total_bytes: total,
        sha256: format!("{:x}", digest.finalize()),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MutationKind {
    Create,
    Replace,
    Delete,
    Restore,
    CreateDirectory,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutationReceipt {
    pub id: Uuid,
    pub project_id: Uuid,
    pub kind: MutationKind,
    pub target: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
    pub restore_of: Option<Uuid>,
    pub source_was_pending: bool,
}
/// A digest-only proof of a committed workspace artifact. Contains no
/// current/prior bytes, storage path, command result, or execution claim.
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct WorkspaceArtifactVerification{
    pub receipt:MutationReceipt,
    pub current_bytes:u64,
    pub previous_bytes:Option<u64>,
}
fn validate_workspace_artifact_receipt(receipt:&MutationReceipt,project_id:Uuid,id:Uuid,
    path:&RelativePath,expected_sha:&str,expected_previous:Option<&str>)->Result<()>{
    ensure!(!id.is_nil()&&receipt.id==id&&receipt.project_id==project_id&&receipt.target==path.as_str()
        &&receipt.after_sha256.as_deref()==Some(expected_sha),"workspace committed artifact receipt mismatch");
    valid_sha(expected_sha)?;
    if let Some(previous)=expected_previous{valid_sha(previous)?;}
    match receipt.kind{
        MutationKind::Create=>ensure!(receipt.before_sha256.is_none()&&receipt.restore_of.is_none()&&!receipt.source_was_pending&&expected_previous.is_none(),"invalid create artifact receipt"),
        MutationKind::Replace=>{
            let before=receipt.before_sha256.as_deref().ok_or_else(||anyhow::anyhow!("replacement prior digest missing"))?;
            valid_sha(before)?;
            ensure!(receipt.restore_of.is_none()&&!receipt.source_was_pending&&expected_previous.is_none_or(|sha|sha==before),"replacement prior digest or receipt differs");
        }
        MutationKind::Restore=>ensure!(receipt.before_sha256.is_none()&&expected_previous.is_none()&&
            receipt.restore_of.is_some_and(|source|!source.is_nil()&&source!=id),"invalid restored artifact receipt"),
        _=>bail!("transaction is not a committed file artifact"),
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransactionEntry {
    pub receipt: MutationReceipt,
    /// Intent with matching durable commit marker. Incomplete transactions
    /// may still retain original content after a process or I/O failure.
    pub committed: bool,
    /// A file is present; it is not yet verified until a restore review.
    pub retained_content: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransactionList {
    pub entries: Vec<TransactionEntry>,
    pub truncated: bool,
    pub skipped_invalid: usize,
}
fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
fn valid_sha(value: &str) -> Result<()> {
    ensure!(
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "expected lowercase SHA-256 digest"
    );
    Ok(())
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum OuterPtcDestinationPresence{Vacant,ExactPackageName,Collision}
#[derive(PartialEq,Eq)]
pub(crate) struct OuterPtcDestinationProbe{pub(crate) stamp:String,pub(crate) presence:OuterPtcDestinationPresence}
/// Bounded names only, no sibling contents. A direct lookup also checks for
/// filesystem aliases not captured by portable ASCII case comparison.
fn ptc_destination_presence(names:&[String],tool:&str,exists:impl Fn(&str)->Result<bool>)->Result<OuterPtcDestinationPresence>{
    ensure!(!names.iter().any(String::is_empty),"Outer PTC destination names unavailable");
    let recipe=format!("{tool}.json");
    let matching=names.iter().filter(|n|n.eq_ignore_ascii_case(tool)||n.eq_ignore_ascii_case(&recipe)).collect::<Vec<_>>();
    if matching.is_empty(){
        return Ok(if exists(tool)?||exists(&recipe)?{OuterPtcDestinationPresence::Collision}else{OuterPtcDestinationPresence::Vacant});
    }
    if matching.len()==1&&matching[0].as_str()==tool&&!exists(&recipe)?{
        Ok(OuterPtcDestinationPresence::ExactPackageName)
    }else{Ok(OuterPtcDestinationPresence::Collision)}
}
/// Owner-only existing, private outer tools parent probe. No directory
/// creation, arbitrary names, source disclosure, filesystems writes or grant.
pub(crate) fn probe_outer_ptc_destination(project:&crate::study_project::StudyProject,tool:&str)->Result<OuterPtcDestinationProbe>{
    ensure!(litshop_plugins::ptc_wire::is_name(tool),"Invalid outer PTC package ID");
    project.revalidate()?;let scope=project.snapshot()?;
    #[cfg(any(target_os="linux",windows))]
    {
        let probe=platform::probe_outer_ptc_destination(project.root(),project.bound_library(),tool)?;
        project.revalidate()?;let now=project.snapshot()?;
        ensure!(now.id==scope.id&&now.generation==scope.generation,"Outer PTC destination research changed");Ok(probe)
    }
    #[cfg(not(any(target_os="linux",windows)))]
    {let _=scope;bail!("Secure outer PTC destination observation unavailable")}
}

/// Strict owner-side existing-only observation of one outer research PTC
/// source package. No generic WorkspaceLease, directory enumeration, log
/// write, arbitrary relative read or storage initialization is available.
pub(crate) struct OuterPtcPackageRead {
    project:crate::study_project::StudyProject,id:Uuid,generation:u64,
    #[cfg(any(target_os="linux",windows))]
    reader:platform::OuterPtcPackageReader,
}
// Until a real compile admission and owner action are wired, this
// diagnostic publication port is available only to controlled Linux tests.
#[cfg(all(test,target_os="linux"))]
pub(crate) struct OuterPtcDiagnosticTarget{target:platform::OuterPtcDiagnosticTarget}
#[cfg(all(test,target_os="linux"))]
#[derive(Debug,Eq,PartialEq)]
pub(crate) enum OuterPtcDiagnosticPublication{
    Published{sha256:String},
    /// Link publication occurred, but durability/currentness/readback
    /// could not all be confirmed. No retry or displacement is implied.
    PublicationUnconfirmed,
}
#[cfg(all(test,target_os="linux"))]
impl OuterPtcDiagnosticTarget{
    pub(crate) fn stamp(&self)->&str{self.target.stamp()}
}
impl OuterPtcPackageRead {
    pub(crate) fn open(project:&crate::study_project::StudyProject,tool:&str)->Result<Self>{
        ensure!(litshop_plugins::ptc_wire::is_name(tool),"Invalid outer PTC package ID");
        project.revalidate()?;let scope=project.snapshot()?;
        #[cfg(any(target_os="linux",windows))]
        {
            let reader=platform::OuterPtcPackageReader::open(project.root(),project.bound_library(),tool)?;
            let result=Self{project:project.clone(),id:Uuid::parse_str(&scope.id)?,generation:scope.generation,reader};
            result.revalidate()?;Ok(result)
        }
        #[cfg(not(any(target_os="linux",windows)))]
        {let _=scope;bail!("Secure outer PTC package access unavailable")}
    }
    pub(crate) fn revalidate(&self)->Result<()>{
        self.project.revalidate()?;let scope=self.project.snapshot()?;
        ensure!(Uuid::parse_str(&scope.id)?==self.id&&scope.generation==self.generation,"Outer PTC research changed");
        #[cfg(any(target_os="linux",windows))]
        {self.reader.verify()}
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("Secure outer PTC package access unavailable")}
    }
    pub(crate) fn scope_stamp(&self)->Result<String>{
        self.revalidate()?;
        #[cfg(any(target_os="linux",windows))]
        {self.reader.stamp()}
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("Secure outer PTC package access unavailable")}
    }
    #[cfg(all(test,target_os="linux"))]
    pub(crate) fn prepare_diagnostic_target(&self,attempt:Uuid)->Result<OuterPtcDiagnosticTarget>{
        self.revalidate()?;
        let target=self.reader.prepare_diagnostic_target(attempt)?;
        self.revalidate()?;Ok(OuterPtcDiagnosticTarget{target})
    }
    #[cfg(all(test,target_os="linux"))]
    pub(crate) fn publish_diagnostic_target(&self,target:OuterPtcDiagnosticTarget,bytes:&[u8],current:&dyn Fn()->Result<()>)->Result<OuterPtcDiagnosticPublication>{
        self.revalidate()?;
        // Project/held package and actual owner/package proof are checked
        // before the namespace-changing link, and again after publication.
        let checked=||{self.revalidate()?;current()};
        self.reader.publish_diagnostic_target(target.target,bytes,&checked)
    }
    pub(crate) fn read_member(&self,leaf:&str,limit:usize)->Result<Vec<u8>>{
        ensure!(match leaf{"manifest.json"=>limit>0&&limit<=16384,"index.ts"|"main.py"=>limit>0&&limit<=65536,_=>false},"Invalid outer PTC source member");
        self.revalidate()?;
        #[cfg(any(target_os="linux",windows))]
        {let bytes=self.reader.read_member(leaf,limit)?;self.revalidate()?;Ok(bytes)}
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("Secure outer PTC package access unavailable")}
    }
}

/// A prospective root and reviewed permission ceiling. Merely constructing the
/// review never creates project files. It is consumed on explicit approval.
pub struct WorkspaceRootReview {
    project_id: Uuid,
    path: PathBuf,
    literature: PathBuf,
    #[cfg(any(target_os = "linux", windows))]
    root: platform::RootBinding,
}
impl WorkspaceRootReview {
    /// Low-level owner-only root selection. For a persisted study project
    /// use StudyProject::review_workspace(), never a tool-provided root.
    pub fn new(project_id: Uuid, root: &Path, literature_root: &Path) -> Result<Self> {
        ensure!(!project_id.is_nil(), "invalid project ID");
        #[cfg(any(target_os = "linux", windows))]
        {
            let binding = platform::RootBinding::inspect(root, literature_root)?;
            Ok(Self {
                project_id,
                path: root.to_owned(),
                literature: literature_root.to_owned(),
                root: binding,
            })
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (root, literature_root);
            bail!("secure workspace operations are not yet supported on this platform")
        }
    }
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn literature_root(&self) -> &Path {
        &self.literature
    }
    pub fn approve(self, approved: bool, rights: WorkspaceRights) -> Result<WorkspaceLease> {
        ensure!(approved, "workspace root approval required");
        #[cfg(any(target_os = "linux", windows))]
        {
            platform::acquire(self, rights)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = rights;
            bail!("secure workspace operations are not yet supported on this platform")
        }
    }
}

pub struct WriteReview {
    receipt: MutationReceipt,
    lease_id: Uuid,
    data: Vec<u8>,
    #[cfg(any(target_os = "linux", windows))]
    expected: Option<platform::Snapshot>,
    #[cfg(any(target_os = "linux", windows))]
    parent_id: platform::Identity,
}
impl WriteReview {
    pub fn receipt(&self) -> &MutationReceipt {
        &self.receipt
    }
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}
pub struct DeleteReview {
    receipt: MutationReceipt,
    lease_id: Uuid,
    #[cfg(any(target_os = "linux", windows))]
    expected: platform::Snapshot,
    #[cfg(any(target_os = "linux", windows))]
    parent_id: platform::Identity,
}
impl DeleteReview {
    pub fn receipt(&self) -> &MutationReceipt {
        &self.receipt
    }
}
pub struct RestoreReview {
    receipt: MutationReceipt,
    lease_id: Uuid,
    #[cfg(any(target_os = "linux", windows))]
    expected: platform::Snapshot,
    #[cfg(any(target_os = "linux", windows))]
    parent_id: platform::Identity,
}
impl RestoreReview {
    pub fn receipt(&self) -> &MutationReceipt {
        &self.receipt
    }
}
pub struct DirectoryReview {
    receipt: MutationReceipt,
    lease_id: Uuid,
    #[cfg(any(target_os = "linux", windows))]
    parent_id: platform::Identity,
}
impl DirectoryReview {
    pub fn receipt(&self) -> &MutationReceipt {
        &self.receipt
    }
}

/// Host-only observed identity of the fixed private workspace/tmp directory.
/// This is neither a path nor an authorization to execute a process. A
/// process launch also needs its independently enforceable sandbox.
pub struct TemporaryDirectoryProof {
    lease_id:Uuid,
    #[cfg(any(target_os="linux",windows))]
    identity:platform::Identity,
}

/// Non-clonable and process-local. Revocation prevents new operations and
/// commits not yet started; it cannot undo an already-started atomic rename.
pub struct WorkspaceLease {
    project_id: Uuid,
    lease_id: Uuid,
    rights: WorkspaceRights,
    revoked: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "linux", windows))]
    inner: platform::Lease,
}
impl WorkspaceLease {
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
    pub fn rights(&self) -> WorkspaceRights {
        self.rights
    }
    pub fn revoke(&self) {
        self.revoked
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub fn is_revoked(&self) -> bool {
        self.revoked.load(std::sync::atomic::Ordering::Acquire)
    }
    /// Exact disk-backed validity check for the independently scoped native
    /// workspace provider. Cheap render status must use is_revoked instead.
    pub(crate) fn check_current(&self) -> Result<()> {
        self.allow(true)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.verify(self)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
    /// Compare a caller-held lease with an independently observed, exact
    /// owner project workspace. This does not acquire another exclusive
    /// lease, create workspace control files or grant write rights.
    pub(crate) fn verify_ptc_root_review(&self,review:&WorkspaceRootReview)->Result<()>{
        self.allow(self.rights.read&&self.rights.list)?;
        ensure!(self.project_id==review.project_id,"PTC workspace belongs to another project");
        #[cfg(any(target_os="linux",windows))]
        {self.inner.verify_ptc_root_review(self,review)}
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("secure workspace identity unavailable")}
    }
    /// Device-local identity for immutable PTC source evidence; no paths,
    /// raw file identities or transferable authority leave this boundary.
    pub(crate) fn ptc_workspace_stamp(&self)->Result<String>{
        self.allow(self.rights.read)?;
        #[cfg(any(target_os="linux",windows))]
        {self.inner.ptc_workspace_stamp(self)}
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("secure workspace identity unavailable")}
    }
    /// Only the reviewed workspace's backing filesystem. No pathname,
    /// mount table, drive list, or project content is returned.
    pub(crate) fn disk_sample(&self)->Option<crate::workspace_resources::DiskSample>{
        if self.allow(self.rights.read||self.rights.list).is_err(){return None}
        #[cfg(any(target_os="linux",windows))]
        {self.inner.disk_sample(self).ok()}
        #[cfg(not(any(target_os="linux",windows)))]
        {None}
    }
    fn allow(&self, right: bool) -> Result<()> {
        ensure!(!self.is_revoked(), "workspace lease revoked");
        ensure!(right, "workspace permission denied");
        Ok(())
    }
    /// Verify the one fixed scratch directory without listing it or creating
    /// anything. No fallback to the global temp directory or another path.
    pub fn temporary_directory_proof(&self)->Result<TemporaryDirectoryProof>{
        self.allow(self.rights.read||self.rights.list||self.rights.write)?;
        #[cfg(any(target_os="linux",windows))]
        {
            let identity=self.inner.temporary_identity(self)?.ok_or_else(||anyhow::anyhow!("workspace/tmp is absent"))?;
            Ok(TemporaryDirectoryProof{lease_id:self.lease_id,identity})
        }
        #[cfg(not(any(target_os="linux",windows)))]
        bail!("secure temporary directory unavailable on this platform")
    }

    /// Owner-approved scratch preparation; only a reviewed WRITE lease may
    /// create a missing fixed directory. Existing data is never moved/deleted.
    /// An unsafe existing name fails closed rather than being replaced.
    pub fn prepare_temporary_directory(&self,approved:bool,current:&dyn Fn()->bool)->Result<TemporaryDirectoryProof>{
        self.allow(self.rights.write)?;
        ensure!(approved&&current(),"temporary directory preparation not approved");
        #[cfg(any(target_os="linux",windows))]
        {
            if self.inner.temporary_identity(self)?.is_none(){
                let path=RelativePath::new("tmp")?;
                let review=self.review_create_dir(&path)?;
                self.apply_create_dir_guarded(review,true,current)?;
            }
            let proof=self.temporary_directory_proof()?;
            ensure!(current(),"temporary directory preparation revoked");
            self.revalidate_temporary_directory(&proof)?;
            Ok(proof)
        }
        #[cfg(not(any(target_os="linux",windows)))]
        bail!("secure temporary directory unavailable on this platform")
    }

    /// Host-only identity evidence for the exact independently reviewed
    /// inner workspace scratch root. This exposes neither a path nor an
    /// executable working-directory capability.
    pub(crate) fn ptc_temporary_stamp(&self,proof:&TemporaryDirectoryProof)->Result<String>{
        self.revalidate_temporary_directory(proof)?;
        #[cfg(any(target_os="linux",windows))]
        {
            let stamp=hash(&serde_json::to_vec(&("litshop-ptc-inner-tmp-v1",self.project_id,self.lease_id,proof.identity))?);
            self.revalidate_temporary_directory(proof)?;Ok(stamp)
        }
        #[cfg(not(any(target_os="linux",windows)))]
        {bail!("Secure workspace temporary identity unavailable")}
    }
    /// Private compiler-host bridge: obtain the held, no-follow Linux
    /// directory for the already observed exact scratch proof. No path,
    /// program selection, process launch or execution grant is provided.
    #[cfg(target_os="linux")]
    pub(crate) fn ptc_compiler_temporary_handle(&self,proof:&TemporaryDirectoryProof)->Result<std::fs::File>{
        self.allow(self.rights.read)?;
        ensure!(proof.lease_id==self.lease_id,"temporary directory proof belongs to another lease");
        let (identity,handle)=self.inner.temporary_handle(self)?
            .ok_or_else(||anyhow::anyhow!("workspace/tmp is absent"))?;
        ensure!(identity==proof.identity&&!self.is_revoked(),"workspace/tmp identity changed");
        Ok(handle)
    }

    pub fn revalidate_temporary_directory(&self,proof:&TemporaryDirectoryProof)->Result<()>{
        self.allow(self.rights.read||self.rights.list||self.rights.write)?;
        ensure!(proof.lease_id==self.lease_id,"temporary directory proof belongs to another lease");
        #[cfg(any(target_os="linux",windows))]
        {
            ensure!(self.inner.temporary_identity(self)?==Some(proof.identity),
                "workspace/tmp identity changed");
            Ok(())
        }
        #[cfg(not(any(target_os="linux",windows)))]
        bail!("secure temporary directory unavailable on this platform")
    }

    pub fn list(&self, dir: Option<&RelativePath>, limit: usize) -> Result<WorkspaceList> {
        self.list_after(dir, None, limit)
    }
    /// Ordered page after a previously returned path; not a persistent snapshot.
    pub fn list_after(
        &self,
        dir: Option<&RelativePath>,
        after: Option<&RelativePath>,
        limit: usize,
    ) -> Result<WorkspaceList> {
        self.list_after_impl(dir,after,limit,false)
    }

    /// Owner archive/snapshot enumeration. Only formal dependency entries
    /// can yield a link/repair descriptor; normal tool listing stays unchanged.
    pub fn portable_list_after(&self,dir:Option<&RelativePath>,after:Option<&RelativePath>,limit:usize)->Result<WorkspaceList>{
        self.list_after_impl(dir,after,limit,true)
    }

    fn list_after_impl(&self,dir:Option<&RelativePath>,after:Option<&RelativePath>,limit:usize,portable:bool)->Result<WorkspaceList>{
        self.allow(self.rights.list)?;
        if let Some(after) = after {
            ensure!(
                after.parent_and_name().0 == dir.map(RelativePath::as_str).unwrap_or(""),
                "listing cursor is outside directory"
            );
        }
        ensure!(
            (1..=MAX_LIST_ENTRIES).contains(&limit),
            "invalid listing limit"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.list(self, dir, after, limit,portable)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = dir;
            bail!("secure workspace operations unavailable")
        }
    }
    /// Recheck exactly the owner-selected unresolved/internal link metadata.
    /// No Agent tool exposes this method.
    pub fn inspect_dependency_link(&self,path:&RelativePath)->Result<litshop_sync::workspace_webdav::WorkspaceDependencyLink>{
        self.allow(self.rights.list)?;
        ensure!(litshop_sync::workspace_webdav::is_workspace_dependency_path(path.as_str()),"not a formal dependency entry");
        #[cfg(any(target_os="linux",windows))]
        {self.inner.inspect_dependency_link(self,path)}
        #[cfg(not(any(target_os="linux",windows)))]
        bail!("secure dependency metadata unavailable")
    }
    pub fn read(
        &self,
        path: &RelativePath,
        offset: u64,
        max_bytes: usize,
    ) -> Result<WorkspaceRead> {
        self.allow(self.rights.read)?;
        ensure!(
            (1..=MAX_READ_BYTES).contains(&max_bytes),
            "invalid read bound"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.read(self, path, offset, max_bytes)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (path, offset);
            bail!("secure workspace operations unavailable")
        }
    }
    /// Owner-only copy for a reviewed workspace snapshot. The confined
    /// read backend verifies the entire file under its normal lease gate.
    /// Not exposed to ACP/native tools; their read limit remains unchanged.
    pub(crate) fn snapshot_read_file(&self, path: &RelativePath) -> Result<WorkspaceRead> {
        self.allow(self.rights.read)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.read(self, path, 0, MAX_FILE_BYTES as usize)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = path;
            bail!("secure workspace operations unavailable")
        }
    }

    /// Owner-only large-file read for a transactionally staged workspace
    /// archive. The existing reviewed lease and read right are mandatory.
    /// Not exposed by Agent tools. The output may be partial on error and
    /// MUST NOT be published; the archive transaction owns its cleanup.
    pub fn archive_stream(
        &self,
        path: &RelativePath,
        out: &mut dyn std::io::Write,
        guard: &dyn Fn() -> bool,
    ) -> Result<WorkspaceArchiveRead> {
        self.allow(self.rights.read)?;
        let current = || !self.is_revoked() && guard();
        ensure!(current(), "workspace archive read canceled or revoked");
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.archive_stream(self, path, out, &current)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (path, out);
            bail!("secure workspace archive operations unavailable")
        }
    }

    /// Owner-only exact committed artifact read. The same confined handle
    /// backend verifies the durable transaction and, for a replacement, its
    /// retained original bytes. No history or host path is exposed to Agent.
    pub(crate) fn read_committed_artifact(&self,id:Uuid,path:&RelativePath,sha:&str,max:usize)
        ->Result<(MutationReceipt,WorkspaceRead,Option<Vec<u8>>)>{
        self.allow(self.rights.read)?;valid_sha(sha)?;
        ensure!((1..=MAX_READ_BYTES).contains(&max),"invalid artifact bound");
        #[cfg(any(target_os="linux",windows))]
        {self.inner.read_committed_artifact(self,id,path,sha,max)}
        #[cfg(not(any(target_os="linux",windows)))]
        {let _=(id,path,sha,max);bail!("secure workspace operations unavailable")}
    }
    /// Exact receipt + digest verification only, confined to the currently
    /// reviewed workspace. Never reads a user-supplied absolute path or
    /// discloses file contents; no platform fallback.
    pub(crate) fn verify_committed_artifact(&self,id:Uuid,path:&RelativePath,sha:&str,expected_previous:Option<&str>,current:&dyn Fn()->bool)
        ->Result<WorkspaceArtifactVerification>{
        self.allow(self.rights.read)?;
        valid_sha(sha)?;
        if let Some(previous)=expected_previous{valid_sha(previous)?;}
        ensure!(!id.is_nil()&&current(),"workspace artifact authority unavailable");
        #[cfg(any(target_os="linux",windows))]
        {self.inner.verify_committed_artifact(self,id,path,sha,expected_previous,current)}
        #[cfg(not(any(target_os="linux",windows)))]
        {let _=(id,path,sha,expected_previous,current);bail!("secure workspace operations unavailable")}
    }
    pub fn review_write(
        &self,
        path: &RelativePath,
        expected: WriteExpectation,
        data: Vec<u8>,
    ) -> Result<WriteReview> {
        self.allow(self.rights.write)?;
        ensure!(
            data.len() <= MAX_WRITE_BYTES,
            "workspace write limit exceeded"
        );
        if let WriteExpectation::Sha256(h) = &expected {
            valid_sha(h)?;
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.review_write(self, path, expected, data)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (path, expected, data);
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn apply_write(&self, review: WriteReview, approved: bool) -> Result<MutationReceipt> {
        self.apply_write_guarded(review, approved, &|| true)
    }
    pub(crate) fn apply_write_guarded(
        &self,
        review: WriteReview,
        approved: bool,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        ensure!(current(), "workspace mutation authorization canceled");
        self.allow(self.rights.write)?;
        ensure!(
            approved && review.lease_id == self.lease_id,
            "exact workspace write approval required"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.apply_write(self, review, current)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn review_delete(
        &self,
        path: &RelativePath,
        expected_sha256: &str,
    ) -> Result<DeleteReview> {
        self.allow(self.rights.delete)?;
        valid_sha(expected_sha256)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.review_delete(self, path, expected_sha256)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = path;
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn apply_delete(&self, review: DeleteReview, approved: bool) -> Result<MutationReceipt> {
        self.apply_delete_guarded(review, approved, &|| true)
    }
    pub(crate) fn apply_delete_guarded(
        &self,
        review: DeleteReview,
        approved: bool,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        ensure!(current(), "workspace mutation authorization canceled");
        self.allow(self.rights.delete)?;
        ensure!(
            approved && review.lease_id == self.lease_id,
            "exact workspace delete approval required"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.apply_delete(self, review, current)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
    /// List durable transaction receipts, including incomplete intents. No
    /// original-content assurance is implied by presence alone.
    pub fn transactions(&self, limit: usize) -> Result<TransactionList> {
        self.transactions_after(None, limit)
    }
    /// Ordered page after a returned transaction UUID.
    pub fn transactions_after(&self, after: Option<Uuid>, limit: usize) -> Result<TransactionList> {
        self.allow(self.rights.list)?;
        ensure!(
            (1..=MAX_LIST_ENTRIES).contains(&limit),
            "invalid transaction listing limit"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.transactions(self, after, limit)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
    /// Restore original bytes of a committed or interrupted deletion or
    /// replacement to a reviewed missing path. The exact preview identifies
    /// pending source receipts. No overwrite and no consumption of backup.

    pub fn review_restore(
        &self,
        receipt_id: Uuid,
        destination: &RelativePath,
        expected_sha256: &str,
    ) -> Result<RestoreReview> {
        self.allow(self.rights.write)?;
        valid_sha(expected_sha256)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner
                .review_restore(self, receipt_id, destination, expected_sha256)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (receipt_id, destination);
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn apply_restore(&self, review: RestoreReview, approved: bool) -> Result<MutationReceipt> {
        self.apply_restore_guarded(review, approved, &|| true)
    }
    pub(crate) fn apply_restore_guarded(
        &self,
        review: RestoreReview,
        approved: bool,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        ensure!(current(), "workspace mutation authorization canceled");
        self.allow(self.rights.write)?;
        ensure!(
            approved && review.lease_id == self.lease_id,
            "exact workspace restore approval required"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.apply_restore(self, review, current)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn review_create_dir(&self, path: &RelativePath) -> Result<DirectoryReview> {
        self.allow(self.rights.write)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.review_create_dir(self, path)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = path;
            bail!("secure workspace operations unavailable")
        }
    }
    pub fn apply_create_dir(
        &self,
        review: DirectoryReview,
        approved: bool,
    ) -> Result<MutationReceipt> {
        self.apply_create_dir_guarded(review, approved, &|| true)
    }
    pub(crate) fn apply_create_dir_guarded(
        &self,
        review: DirectoryReview,
        approved: bool,
        current: &dyn Fn() -> bool,
    ) -> Result<MutationReceipt> {
        ensure!(current(), "workspace mutation authorization canceled");
        self.allow(self.rights.write)?;
        ensure!(
            approved && review.lease_id == self.lease_id,
            "exact workspace directory approval required"
        );
        #[cfg(any(target_os = "linux", windows))]
        {
            self.inner.apply_create_dir(self, review, current)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            bail!("secure workspace operations unavailable")
        }
    }
}

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(windows)]
#[path = "study_workspace_windows.rs"]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{SecretHostDirectory,SecretHostFile};
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
pub(crate) use windows::EnvironmentMetadataDir;

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use anyhow::{anyhow, Context};
    use std::{
        ffi::{CStr, CString},
        fs::{File, Metadata},
        io::{self, Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
        sync::Mutex,
    };
    const DIR_FLAGS: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW;
    const RESOLVE_NO_XDEV: u64 = 0x01;
    const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
    const RESOLVE_NO_SYMLINKS: u64 = 0x04;
    const RESOLVE_BENEATH: u64 = 0x08;
    const REL_RESOLVE: u64 =
        RESOLVE_NO_XDEV | RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS | RESOLVE_BENEATH;
    const MAX_RECORD: usize = 16 * 1024;
    const MAX_SCAN: usize = 8192;
    const MAX_TRANSACTION_SCAN: usize = 65_536;
    const LOCK: &str = "lease.lock";
    const PROJECT: &str = "project.json";
    const TXNS: &str = "transactions";
    const INTENT: &str = "intent.json";
    const COMMITTED: &str = "committed.json";
    const CONTENT: &str = "content";
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    fn euid() -> u32 {
        unsafe { libc::geteuid() }
    }
    pub(super) type Identity = (u64, u64);
    fn id(m: &Metadata) -> Identity {
        (m.dev(), m.ino())
    }
    fn open_how(dir: RawFd, name: &[u8], flags: i32, mode: u32, resolve: u64) -> io::Result<File> {
        let name = CString::new(name)?;
        let how = OpenHow {
            flags: flags as u64,
            mode: mode as u64,
            resolve,
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir,
                name.as_ptr(),
                &how,
                std::mem::size_of::<OpenHow>(),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd as RawFd) })
    }
    fn absolute_dir(path: &Path) -> Result<File> {
        ensure!(
            path.is_absolute() && path.canonicalize()? == path,
            "workspace directory must be absolute and canonical"
        );
        let f = open_how(
            libc::AT_FDCWD,
            path.as_os_str().as_bytes(),
            DIR_FLAGS,
            0,
            RESOLVE_NO_MAGICLINKS | RESOLVE_NO_SYMLINKS,
        )
        .context("secure Linux directory access unavailable")?;
        // Never use a group/other-writable ancestor as an identity anchor.
        for ancestor in path.ancestors() {
            let m = std::fs::symlink_metadata(ancestor)?;
            ensure!(
                m.is_dir() && (m.uid() == 0 || m.uid() == euid()) && m.mode() & 0o022 == 0,
                "unsafe workspace root ancestor"
            );
        }
        Ok(f)
    }
    fn private_dir(f: &File) -> Result<Metadata> {
        let m = f.metadata()?;
        ensure!(
            m.is_dir() && m.uid() == euid() && m.mode() & 0o777 == 0o700,
            "workspace root/control directory is not private"
        );
        Ok(m)
    }
    fn ordinary_dir(f: &File) -> Result<Metadata> {
        let m = f.metadata()?;
        ensure!(
            m.is_dir() && m.uid() == euid() && m.mode() & 0o022 == 0,
            "unsafe workspace directory"
        );
        Ok(m)
    }
    fn ordinary_file(f: &File) -> Result<Metadata> {
        let m = f.metadata()?;
        ensure!(
            m.is_file() && m.uid() == euid() && m.nlink() == 1 && m.mode() & 0o022 == 0,
            "unsafe workspace file (special, linked, or externally writable)"
        );
        Ok(m)
    }
    fn dir_at(parent: &File, name: &str) -> Result<File> {
        let mut f = parent.try_clone()?;
        if name.is_empty() {
            return Ok(f);
        }
        for component in name.split('/') {
            f = open_how(
                f.as_raw_fd(),
                component.as_bytes(),
                DIR_FLAGS,
                0,
                REL_RESOLVE,
            )?;
            ordinary_dir(&f)?;
        }
        Ok(f)
    }
    // O_PATH does not open a device/FIFO for I/O. Only a verified ordinary
    // file is reopened, via its own still-held /proc/self/fd reference.
    fn entry_at(parent: &File, name: &str) -> io::Result<File> {
        open_how(
            parent.as_raw_fd(),
            name.as_bytes(),
            libc::O_PATH | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0,
            REL_RESOLVE,
        )
    }
    fn reopen_file(entry: &File, flags: i32) -> io::Result<File> {
        let before = ordinary_file(entry).map_err(io::Error::other)?;
        let path = CString::new(format!("/proc/self/fd/{}", entry.as_raw_fd()))?;
        let fd = unsafe { libc::open(path.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let after = ordinary_file(&file).map_err(io::Error::other)?;
        if id(&before) != id(&after) {
            return Err(io::Error::other("opened file identity changed"));
        }
        Ok(file)
    }
    fn file_at(parent: &File, name: &str) -> io::Result<File> {
        reopen_file(&entry_at(parent, name)?, libc::O_RDONLY)
    }
    fn new_file(parent: &File, name: &str) -> Result<File> {
        Ok(open_how(
            parent.as_raw_fd(),
            name.as_bytes(),
            libc::O_WRONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_CREAT | libc::O_EXCL,
            0o600,
            REL_RESOLVE,
        )?)
    }
    fn mkdir(parent: &File, name: &str) -> io::Result<()> {
        let s = CString::new(name)?;
        if unsafe { libc::mkdirat(parent.as_raw_fd(), s.as_ptr(), 0o700) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    fn private_child(parent: &File, name: &str, create: bool) -> Result<File> {
        if create {
            match mkdir(parent, name) {
                Ok(()) => parent.sync_all()?,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let f = dir_at(parent, name)?;
        private_dir(&f)?;
        Ok(f)
    }
    fn rename(src: &File, s: &str, dst: &File, d: &str, flags: u32) -> Result<()> {
        let s = CString::new(s)?;
        let d = CString::new(d)?;
        let r = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                src.as_raw_fd(),
                s.as_ptr(),
                dst.as_raw_fd(),
                d.as_ptr(),
                flags,
            )
        };
        ensure!(
            r == 0,
            "secure workspace rename failed: {}",
            io::Error::last_os_error()
        );
        Ok(())
    }
    fn local_fs(f: &File) -> Result<()> {
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        ensure!(
            unsafe { libc::fstatfs(f.as_raw_fd(), stat.as_mut_ptr()) } == 0,
            "workspace filesystem identity unavailable"
        );
        let ty = unsafe { stat.assume_init() }.f_type as u64;
        ensure!(
            matches!(ty, 0xef53 | 0x58465342 | 0x9123683e),
            "workspace requires a verified local ext/XFS/Btrfs filesystem"
        );
        Ok(())
    }
    fn mount_id(file: &File) -> Result<u64> {
        let mut st = std::mem::MaybeUninit::<libc::statx>::zeroed();
        let r = unsafe {
            libc::statx(
                file.as_raw_fd(),
                b"\0".as_ptr().cast(),
                libc::AT_EMPTY_PATH,
                libc::STATX_MNT_ID,
                st.as_mut_ptr(),
            )
        };
        ensure!(r == 0, "workspace mount identity unavailable");
        let st = unsafe { st.assume_init() };
        ensure!(
            st.stx_mask & libc::STATX_MNT_ID != 0,
            "workspace mount identity unsupported"
        );
        Ok(st.stx_mnt_id)
    }
    fn decode_mount_path(input: &[u8]) -> Result<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let mut out = Vec::new();
        let mut i = 0;
        while i < input.len() {
            if input[i] == b'\\' {
                ensure!(
                    i + 3 < input.len()
                        && input[i + 1..i + 4]
                            .iter()
                            .all(|b| (b'0'..=b'7').contains(b)),
                    "invalid mount identity path"
                );
                let value = u16::from(input[i + 1] - b'0') * 64
                    + u16::from(input[i + 2] - b'0') * 8
                    + u16::from(input[i + 3] - b'0');
                ensure!(value != 0 && value <= 255, "invalid mount identity path");
                out.push(value as u8);
                i += 4;
            } else {
                out.push(input[i]);
                i += 1;
            }
        }
        Ok(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    // Conservatively reject same-device roots exposed via distinct mount
    // aliases, and other mounts of the workspace volume beneath literature.
    // Descendant access is independently restricted by RESOLVE_NO_XDEV.
    fn verify_volume_separation(
        root: &File,
        library: &File,
        literature: &Path,
    ) -> Result<(u64, u64)> {
        let root_mount = mount_id(root)?;
        let library_mount = mount_id(library)?;
        let root_dev = root.metadata()?.dev();
        let library_dev = library.metadata()?.dev();
        ensure!(
            root_dev != library_dev || root_mount == library_mount,
            "workspace and literature use ambiguous same-volume mount aliases"
        );
        let mut bytes = Vec::new();
        File::open("/proc/self/mountinfo")?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= 1024 * 1024,
            "mount identity table exceeds limit"
        );
        let device = format!("{}:{}", libc::major(root_dev), libc::minor(root_dev));
        let mut seen_root = false;
        let mut seen_library = false;
        for line in bytes.split(|b| *b == b'\n').filter(|v| !v.is_empty()) {
            let fields: Vec<_> = line.split(|b| *b == b' ').take(5).collect();
            ensure!(fields.len() == 5, "invalid mount identity table");
            let mnt = std::str::from_utf8(fields[0])?.parse::<u64>()?;
            if mnt == root_mount {
                seen_root = true
            }
            if mnt == library_mount {
                seen_library = true
            }
            if fields[2] == device.as_bytes() && mnt != root_mount {
                let mount_path = decode_mount_path(fields[4])?;
                ensure!(
                    !mount_path.starts_with(literature),
                    "workspace volume has a mount alias inside literature storage"
                );
            }
        }
        ensure!(
            seen_root && seen_library,
            "workspace mount changed during review"
        );
        Ok((root_mount, library_mount))
    }
    pub(super) fn probe_outer_ptc_destination(project_path:&Path,library_path:&Path,tool:&str)->Result<OuterPtcDestinationProbe>{
        let observe=||->Result<OuterPtcDestinationProbe>{
            let project=absolute_dir(project_path)?;private_dir(&project)?;local_fs(&project)?;
            let library=absolute_dir(library_path)?;let mounts=verify_volume_separation(&project,&library,library_path)?;
            let agents=dir_at(&project,".agents")?;private_dir(&agents)?;let tools=dir_at(&agents,"tools")?;private_dir(&tools)?;
            let visible=names(&tools,crate::study_ptc::MAX_TOOL_DIRECTORY_ENTRIES)?;
            let presence=ptc_destination_presence(&visible,tool,|name|match entry_at(&tools,name){
                Ok(_)=>Ok(true),Err(e)if e.kind()==io::ErrorKind::NotFound=>Ok(false),Err(_)=>bail!("Outer PTC destination lookup unavailable")
            })?;
            let stamp=hash(&serde_json::to_vec(&("litshop-outer-ptc-tools-linux-v1",project_path.as_os_str().as_encoded_bytes(),library_path.as_os_str().as_encoded_bytes(),
                mounts,id(&private_dir(&project)?),id(&library.metadata()?),id(&private_dir(&agents)?),id(&private_dir(&tools)?)))?);
            Ok(OuterPtcDestinationProbe{stamp,presence})
        };
        let first=observe()?;ensure!(observe()?==first,"Outer PTC destination changed during observation");Ok(first)
    }
    #[cfg(test)]
    pub(super) struct OuterPtcDiagnosticTarget{
        package_stamp:String,expected_log:Option<Identity>,held_log:Option<File>,leaf:String,stamp:String,
    }
    #[cfg(test)]
    impl OuterPtcDiagnosticTarget{
        pub(super) fn stamp(&self)->&str{&self.stamp}
    }
    pub(super) struct OuterPtcPackageReader {
        project_path:PathBuf,library_path:PathBuf,tool:String,
        project:File,agents:File,tools:File,package:File,library:File,mounts:(u64,u64),
    }
    impl OuterPtcPackageReader {
        pub(super) fn open(project_path:&Path,library_path:&Path,tool:&str)->Result<Self>{
            let project=absolute_dir(project_path)?;private_dir(&project)?;local_fs(&project)?;
            let library=absolute_dir(library_path)?;
            let mounts=verify_volume_separation(&project,&library,library_path)?;
            let agents=dir_at(&project,".agents")?;private_dir(&agents)?;
            let tools=dir_at(&agents,"tools")?;private_dir(&tools)?;
            let package=dir_at(&tools,tool)?;private_dir(&package)?;
            let reader=Self{project_path:project_path.to_owned(),library_path:library_path.to_owned(),tool:tool.to_owned(),project,agents,tools,package,library,mounts};
            reader.verify()?;Ok(reader)
        }
        pub(super) fn verify(&self)->Result<()>{
            let project=absolute_dir(&self.project_path)?;let library=absolute_dir(&self.library_path)?;
            ensure!(id(&private_dir(&project)?)==id(&private_dir(&self.project)?)&&id(&library.metadata()?)==id(&self.library.metadata()?)
                &&verify_volume_separation(&project,&library,&self.library_path)?==self.mounts,"Outer PTC root changed");
            let agents=dir_at(&project,".agents")?;let tools=dir_at(&agents,"tools")?;let package=dir_at(&tools,&self.tool)?;
            for(current,held) in [(&agents,&self.agents),(&tools,&self.tools),(&package,&self.package)]{
                ensure!(id(&private_dir(current)?)==id(&private_dir(held)?),"Outer PTC package location changed");
            }
            Ok(())
        }
        pub(super) fn stamp(&self)->Result<String>{
            self.verify()?;
            let stamp=hash(&serde_json::to_vec(&("litshop-outer-ptc-linux-v1",self.project_path.as_os_str().as_encoded_bytes(),
                self.library_path.as_os_str().as_encoded_bytes(),self.tool.as_str(),self.mounts,id(&private_dir(&self.project)?),
                id(&self.library.metadata()?),id(&private_dir(&self.agents)?),id(&private_dir(&self.tools)?),id(&private_dir(&self.package)?)))?);
            self.verify()?;Ok(stamp)
        }
        // A fixed per-attempt diagnostic member is the only new outer write
        // capability, and this complete port remains test-only.
        #[cfg(test)]
        fn observe_diagnostic_directory(&self)->Result<Option<File>>{
            self.verify()?;
            let entry=match entry_at(&self.package,"log"){
                Ok(entry)=>entry,
                Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),
                Err(e)=>return Err(e.into()),
            };
            let expected=id(&private_dir(&entry)?);
            let current=dir_at(&self.package,"log")?;
            ensure!(id(&private_dir(&current)?)==expected,"outer diagnostic directory changed");
            self.verify()?;Ok(Some(current))
        }
        #[cfg(test)]
        fn verify_diagnostic_capacity(log:&File,leaf:&str)->Result<()>{
            const MAX_DIAGNOSTIC_ENTRIES:usize=256;
            let visible=names(log,MAX_DIAGNOSTIC_ENTRIES)?;
            ensure!(visible.len()<MAX_DIAGNOSTIC_ENTRIES&&!visible.iter().any(|name|name.eq_ignore_ascii_case(leaf)),
                "outer diagnostic destination unavailable");
            ensure_missing(log,leaf)
        }
        #[cfg(test)]
        pub(super) fn prepare_diagnostic_target(&self,attempt:Uuid)->Result<OuterPtcDiagnosticTarget>{
            ensure!(!attempt.is_nil()&&attempt.get_version_num()==4,"invalid diagnostic attempt");
            let package_stamp=self.stamp()?;
            let leaf=format!("compile-{attempt}.log");
            let held_log=self.observe_diagnostic_directory()?;
            let expected_log=if let Some(log)=held_log.as_ref(){
                Self::verify_diagnostic_capacity(log,&leaf)?;Some(id(&private_dir(log)?))
            }else{None};
            let stamp=hash(&serde_json::to_vec(&("litshop-outer-ptc-log-review-v1",&package_stamp,expected_log,&leaf))?);
            self.verify()?;Ok(OuterPtcDiagnosticTarget{package_stamp,expected_log,held_log,leaf,stamp})
        }
        #[cfg(test)]
        pub(super) fn publish_diagnostic_target(&self,target:OuterPtcDiagnosticTarget,bytes:&[u8],current:&dyn Fn()->Result<()>)->Result<OuterPtcDiagnosticPublication>{
            // The upper compiler fixture constructs a bounded fixed-code
            // record. No raw stderr/source/body or arbitrary caller path.
            ensure!(!bytes.is_empty()&&bytes.len()<=4096&&bytes.iter().all(|b|b.is_ascii_alphanumeric()||b" _-:\n.".contains(b)),
                "invalid bounded compile diagnostic");
            ensure!(self.stamp()?==target.package_stamp,"outer diagnostic package changed");
            current()?;
            let log=match (target.expected_log,target.held_log){
                (Some(expected),Some(held))=>{
                    let named=self.observe_diagnostic_directory()?.context("outer diagnostic directory missing")?;
                    ensure!(id(&private_dir(&named)?)==expected&&id(&private_dir(&held)?)==expected,
                        "outer diagnostic directory changed");
                    held
                },
                (None,None)=>{
                    ensure!(self.observe_diagnostic_directory()?.is_none(),"outer diagnostic directory appeared");
                    self.verify()?;current()?;
                    // Strict create: an unexpected competing directory is
                    // never accepted as the owner's reviewed missing state.
                    mkdir(&self.package,"log")?;
                    let named=self.observe_diagnostic_directory()?.context("outer diagnostic directory missing")?;
                    ensure!(names(&named,1)?.is_empty(),"new outer diagnostic directory was populated");
                    self.package.sync_all()?;named
                },
                _=>bail!("invalid outer diagnostic review"),
            };
            let log_id=id(&private_dir(&log)?);
            let verify_named=||->Result<()>{
                self.verify()?;
                let named=self.observe_diagnostic_directory()?.context("outer diagnostic directory missing")?;
                ensure!(id(&private_dir(&named)?)==log_id&&id(&private_dir(&log)?)==log_id,
                    "outer diagnostic directory changed");
                Ok(())
            };
            verify_named()?;Self::verify_diagnostic_capacity(&log,&target.leaf)?;
            // An unnamed inode on the destination filesystem provides
            // all-or-nothing name publication without writing a named
            // temporary file elsewhere or displacing any previous log.
            let mut file=open_how(log.as_raw_fd(),b".",libc::O_TMPFILE|libc::O_RDWR|libc::O_CLOEXEC,0o600,REL_RESOLVE)
                .context("atomic outer diagnostic publication unavailable")?;
            let before=file.metadata()?;
            ensure!(before.is_file()&&before.uid()==euid()&&before.nlink()==0&&before.mode()&0o777==0o600,
                "unsafe unnamed outer diagnostic");
            file.write_all(bytes)?;file.sync_all()?;
            let prepared=file.metadata()?;
            ensure!(id(&prepared)==id(&before)&&prepared.len()==bytes.len() as u64&&prepared.nlink()==0,
                "outer diagnostic staging changed");
            let source=CString::new(format!("/proc/self/fd/{}",file.as_raw_fd()))?;
            let leaf=CString::new(target.leaf.as_str())?;
            verify_named()?;Self::verify_diagnostic_capacity(&log,&target.leaf)?;current()?;
            verify_named()?;Self::verify_diagnostic_capacity(&log,&target.leaf)?;
            // linkat never replaces an existing name. The only followed
            // link is the kernel's own reference to our still-held inode;
            // the destination is the held reviewed log directory fd.
            ensure!(unsafe{libc::linkat(libc::AT_FDCWD,source.as_ptr(),log.as_raw_fd(),leaf.as_ptr(),libc::AT_SYMLINK_FOLLOW)}==0,
                "outer diagnostic publication unavailable");
            // From this point onward a name was published. Never report
            // plain pre-publication denial or attempt an automatic replay.
            let confirmed=(||->Result<()>{
                let mut named=file_at(&log,&target.leaf)?;
                let first=ordinary_file(&named)?;
                ensure!(id(&first)==id(&prepared)&&first.len()==bytes.len() as u64,"published outer diagnostic changed");
                let mut observed=Vec::new();(&mut named).take(4097).read_to_end(&mut observed)?;
                let after=ordinary_file(&named)?;let reopened=file_at(&log,&target.leaf)?;
                ensure!(observed.as_slice()==bytes&&unchanged(&first,&after)&&unchanged(&after,&ordinary_file(&reopened)?),
                    "published outer diagnostic changed");
                log.sync_all()?;self.package.sync_all()?;verify_named()?;current()?;Ok(())
            })();
            Ok(if confirmed.is_ok(){OuterPtcDiagnosticPublication::Published{sha256:hash(bytes)}}else{OuterPtcDiagnosticPublication::PublicationUnconfirmed})
        }
        pub(super) fn read_member(&self,leaf:&str,limit:usize)->Result<Vec<u8>>{
            self.verify()?;
            let mut file=file_at(&self.package,leaf)?;let before=ordinary_file(&file)?;
            ensure!(before.len()<=limit as u64,"Outer PTC source exceeds budget");
            let mut bytes=Vec::new();(&mut file).take(limit as u64+1).read_to_end(&mut bytes)?;
            let after=ordinary_file(&file)?;let named=file_at(&self.package,leaf)?;
            ensure!(bytes.len()<=limit&&bytes.len() as u64==before.len()&&unchanged(&before,&after)&&unchanged(&after,&ordinary_file(&named)?),"Outer PTC source changed");
            self.verify()?;Ok(bytes)
        }
    }
    #[derive(Debug)]
    pub(super) struct RootBinding {
        root: File,
        root_id: (u64, u64),
        library_id: (u64, u64),
        mounts: (u64, u64),
        path: PathBuf,
        literature: PathBuf,
    }
    impl RootBinding {
        pub(super) fn inspect(root: &Path, literature: &Path) -> Result<Self> {
            let root_fd = absolute_dir(root)?;
            let root_id = id(&private_dir(&root_fd)?);
            local_fs(&root_fd)?;
            let library_fd = absolute_dir(literature)?;
            let library_id = id(&library_fd.metadata()?);
            let mounts = verify_volume_separation(&root_fd, &library_fd, literature)?;
            ensure!(
                !root.starts_with(literature)
                    && !literature.starts_with(root)
                    && root_id != library_id,
                "workspace must be independent of literature storage"
            );
            for ancestor in root.ancestors() {
                ensure!(
                    id(&std::fs::metadata(ancestor)?) != library_id,
                    "workspace root overlaps literature storage"
                );
            }
            for ancestor in literature.ancestors() {
                ensure!(
                    id(&std::fs::metadata(ancestor)?) != root_id,
                    "literature storage overlaps workspace"
                );
            }
            Ok(Self {
                root: root_fd,
                root_id,
                library_id,
                mounts,
                path: root.to_owned(),
                literature: literature.to_owned(),
            })
        }
        fn verify(&self) -> Result<()> {
            let current = Self::inspect(&self.path, &self.literature)?;
            ensure!(
                current.root_id == self.root_id
                    && current.library_id == self.library_id
                    && current.mounts == self.mounts
                    && id(&self.root.metadata()?) == self.root_id,
                "workspace root or literature binding changed after review"
            );
            Ok(())
        }
    }
    #[derive(Serialize, Deserialize, PartialEq, Eq)]
    #[serde(deny_unknown_fields)]
    struct ProjectBinding {
        schema: u32,
        project_id: Uuid,
        device: u64,
        inode: u64,
    }
    fn save_record<T: Serialize>(dir: &File, name: &str, record: &T) -> Result<()> {
        let data = serde_json::to_vec(record)?;
        ensure!(data.len() <= MAX_RECORD, "oversized workspace record");
        let staged = format!(".pending-{}", Uuid::new_v4());
        let mut file = new_file(dir, &staged)?;
        file.write_all(&data)?;
        file.sync_all()?;
        rename(dir, &staged, dir, name, libc::RENAME_NOREPLACE)?;
        dir.sync_all()?;
        Ok(())
    }
    fn read_record<T: serde::de::DeserializeOwned>(dir: &File, name: &str) -> Result<T> {
        let f = file_at(dir, name)?;
        ordinary_file(&f)?;
        let mut data = Vec::new();
        f.take((MAX_RECORD + 1) as u64).read_to_end(&mut data)?;
        ensure!(data.len() <= MAX_RECORD, "oversized workspace record");
        Ok(serde_json::from_slice(&data)?)
    }
    fn acquire_lock(control: &File) -> Result<File> {
        let f = match open_how(
            control.as_raw_fd(),
            LOCK.as_bytes(),
            libc::O_RDWR | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_CREAT | libc::O_EXCL,
            0o600,
            REL_RESOLVE,
        ) {
            Ok(f) => {
                f.sync_all()?;
                control.sync_all()?;
                f
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                reopen_file(&entry_at(control, LOCK)?, libc::O_RDWR)?
            }
            Err(e) => return Err(e.into()),
        };
        ordinary_file(&f)?;
        ensure!(
            unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            "workspace already leased"
        );
        Ok(f)
    }
    pub(super) fn acquire(
        review: WorkspaceRootReview,
        rights: WorkspaceRights,
    ) -> Result<WorkspaceLease> {
        review.root.verify()?;
        let control = private_child(&review.root.root, CONTROL, true)?;
        let lock = acquire_lock(&control)?;
        let binding = ProjectBinding {
            schema: 1,
            project_id: review.project_id,
            device: review.root.root_id.0,
            inode: review.root.root_id.1,
        };
        match file_at(&control, PROJECT) {
            Ok(_) => ensure!(
                read_record::<ProjectBinding>(&control, PROJECT)? == binding,
                "workspace already bound to another project or location"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Missing project binding beside journal data is damage, not
                // authorization to adopt an existing project's workspace.
                ensure_missing(&control, TXNS)?;
                save_record(&control, PROJECT, &binding)?
            }
            Err(e) => return Err(e.into()),
        }
        let txns = private_child(&control, TXNS, true)?;
        let inner = Lease {
            binding: review.root,
            control,
            txns,
            lock,
            project: binding,
            gate: Mutex::new(()),
        };
        let lease = WorkspaceLease {
            project_id: review.project_id,
            lease_id: Uuid::new_v4(),
            rights,
            revoked: std::sync::atomic::AtomicBool::new(false),
            inner,
        };
        lease.inner.verify(&lease)?;
        Ok(lease)
    }
    pub(super) struct Lease {
        binding: RootBinding,
        control: File,
        txns: File,
        lock: File,
        project: ProjectBinding,
        gate: Mutex<()>,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct Snapshot {
        device: u64,
        inode: u64,
        size: u64,
        mtime: i64,
        mtime_ns: i64,
        ctime: i64,
        ctime_ns: i64,
        sha256: String,
    }
    fn unchanged(a: &Metadata, b: &Metadata) -> bool {
        id(a) == id(b)
            && a.len() == b.len()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }
    fn capture(
        parent: &File,name:&str,range:Option<(u64,usize)>,
    )->Result<(Snapshot,Vec<u8>)>{capture_guarded(parent,name,range,&||true)}
    fn capture_guarded(
        parent: &File,
        name: &str,
        range: Option<(u64, usize)>,
        current:&dyn Fn()->bool,
    )->Result<(Snapshot,Vec<u8>)>{
        ensure!(current(),"workspace artifact verification revoked");
        let mut f = file_at(parent, name)?;
        let before = ordinary_file(&f)?;
        ensure!(
            before.len() <= MAX_FILE_BYTES,
            "workspace file exceeds verified read limit"
        );
        let (start, max) = range.unwrap_or((0, 0));
        ensure!(
            start <= before.len(),
            "workspace read offset beyond end of file"
        );
        let end = start.saturating_add(max as u64).min(before.len());
        let mut selected = Vec::with_capacity((end - start) as usize);
        let mut digest = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut pos = 0u64;
        loop {
            ensure!(current(),"workspace artifact verification revoked");
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            ensure!(
                pos + n as u64 <= MAX_FILE_BYTES,
                "workspace file grew beyond verified read limit"
            );
            digest.update(&buf[..n]);
            let lo = start.max(pos);
            let hi = end.min(pos + n as u64);
            if lo < hi {
                selected.extend_from_slice(&buf[(lo - pos) as usize..(hi - pos) as usize]);
            }
            pos += n as u64;
        }
        let after = ordinary_file(&f)?;
        ensure!(
            pos == before.len() && unchanged(&before, &after),
            "workspace file changed during read"
        );
        let reopened = file_at(parent, name)?;
        let reopened = ordinary_file(&reopened)?;
        ensure!(
            current() && unchanged(&after, &reopened),
            "workspace file changed during verification"
        );
        Ok((
            Snapshot {
                device: before.dev(),
                inode: before.ino(),
                size: pos,
                mtime: before.mtime(),
                mtime_ns: before.mtime_nsec(),
                ctime: before.ctime(),
                ctime_ns: before.ctime_nsec(),
                sha256: format!("{:x}", digest.finalize()),
            },
            selected,
        ))
    }
    fn same_moved(a: &Snapshot, b: &Snapshot) -> bool {
        a.device == b.device && a.inode == b.inode && a.size == b.size && a.sha256 == b.sha256
    }
    fn ensure_missing(parent: &File, name: &str) -> Result<()> {
        match entry_at(parent, name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_) => bail!("workspace destination already exists"),
            Err(_) => bail!("workspace destination is unsafe or unavailable"),
        }
    }
    fn receipt(
        lease: &WorkspaceLease,
        kind: MutationKind,
        path: &RelativePath,
        before: Option<String>,
        after: Option<String>,
        restore_of: Option<Uuid>,
    ) -> MutationReceipt {
        MutationReceipt {
            id: Uuid::new_v4(),
            project_id: lease.project_id,
            kind,
            target: path.as_str().to_owned(),
            before_sha256: before,
            after_sha256: after,
            restore_of,
            source_was_pending: false,
        }
    }
    // Linux fdopendir owns the duplicated descriptor. Resetting a shared
    // directory read offset would interfere with another operation; instead
    // reopen "." to obtain an independent open file description.
    struct DirStream(*mut libc::DIR);
    impl Drop for DirStream {
        fn drop(&mut self) {
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
    fn names(dir: &File, max_scan: usize) -> Result<Vec<String>> {
        let f = open_how(dir.as_raw_fd(), b".", DIR_FLAGS, 0, REL_RESOLVE)?;
        use std::os::fd::IntoRawFd;
        let fd = f.into_raw_fd();
        let d = unsafe { libc::fdopendir(fd) };
        if d.is_null() {
            unsafe {
                libc::close(fd);
            }
            bail!("directory listing unavailable");
        }
        let stream = DirStream(d);
        let mut values = Vec::new();
        loop {
            unsafe { *libc::__errno_location() = 0 };
            let e = unsafe { libc::readdir(stream.0) };
            if e.is_null() {
                ensure!(
                    unsafe { *libc::__errno_location() } == 0,
                    "directory listing failed"
                );
                break;
            }
            let bytes = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) }.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            ensure!(
                values.len() < max_scan,
                "workspace directory exceeds scan limit"
            );
            // Invalid UTF-8 names cannot become valid user tool paths.
            values.push(String::from_utf8(bytes.to_vec()).unwrap_or_default());
        }
        values.sort();
        Ok(values)
    }
    impl Lease {
        pub(super) fn verify(&self, lease: &WorkspaceLease) -> Result<()> {
            ensure!(!lease.is_revoked(), "workspace lease revoked");
            self.binding.verify()?;
            let current = private_child(&self.binding.root, CONTROL, false)?;
            ensure!(
                id(&current.metadata()?) == id(&private_dir(&self.control)?),
                "workspace control directory changed"
            );
            let current = private_child(&self.control, TXNS, false)?;
            ensure!(
                id(&current.metadata()?) == id(&private_dir(&self.txns)?),
                "workspace transaction directory changed"
            );
            let lock = file_at(&self.control, LOCK)?;
            ensure!(
                id(&ordinary_file(&lock)?) == id(&ordinary_file(&self.lock)?),
                "workspace lease lock changed"
            );
            ensure!(
                read_record::<ProjectBinding>(&self.control, PROJECT)? == self.project,
                "project root binding changed"
            );
            Ok(())
        }
        pub(super) fn verify_ptc_root_review(&self,lease:&WorkspaceLease,review:&WorkspaceRootReview)->Result<()>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;review.root.verify()?;
            ensure!(self.binding.path==review.root.path&&self.binding.literature==review.root.literature
                &&self.binding.root_id==review.root.root_id&&self.binding.library_id==review.root.library_id
                &&self.binding.mounts==review.root.mounts,"PTC workspace binding differs");
            self.verify(lease)
        }
        pub(super) fn ptc_workspace_stamp(&self,lease:&WorkspaceLease)->Result<String>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let stamp=hash(&serde_json::to_vec(&("litshop-ptc-workspace-linux-v1",lease.project_id,
                self.binding.path.as_os_str().as_encoded_bytes(),self.binding.literature.as_os_str().as_encoded_bytes(),
                self.binding.root_id,self.binding.library_id,self.binding.mounts,id(&self.control.metadata()?) ))?);
            self.verify(lease)?;Ok(stamp)
        }
        pub(super) fn disk_sample(&self,lease:&WorkspaceLease)->Result<crate::workspace_resources::DiskSample>{
            let _gate=self.gate.try_lock().map_err(|_|anyhow!("workspace busy"))?;
            self.verify(lease)?;
            let mut stat=std::mem::MaybeUninit::<libc::statvfs>::uninit();
            ensure!(unsafe{libc::fstatvfs(self.binding.root.as_raw_fd(),stat.as_mut_ptr())}==0,"workspace disk unavailable");
            let stat=unsafe{stat.assume_init()};
            let unit=u64::try_from(stat.f_frsize)?;
            let available=u64::try_from(stat.f_bavail)?.checked_mul(unit).context("workspace disk count overflow")?;
            let total=u64::try_from(stat.f_blocks)?.checked_mul(unit).context("workspace disk count overflow")?;
            self.verify(lease)?;
            crate::workspace_resources::DiskSample::checked(available,total).context("invalid workspace disk count")
        }
        fn parent(&self, path: &RelativePath) -> Result<(File, String)> {
            let (parent, name) = path.parent_and_name();
            let parent = dir_at(&self.binding.root, parent)?;
            Ok((parent, name.into()))
        }
        fn verify_parent(&self, path: &RelativePath, parent: &File) -> Result<()> {
            let (current, _) = self.parent(path)?;
            ensure!(
                id(&current.metadata()?) == id(&ordinary_dir(parent)?),
                "workspace parent changed"
            );
            Ok(())
        }
        pub(super) fn temporary_identity(&self,lease:&WorkspaceLease)->Result<Option<Identity>>{
            Ok(self.temporary_handle(lease)?.map(|(identity,_)|identity))
        }
        pub(super) fn temporary_handle(&self,lease:&WorkspaceLease)->Result<Option<(Identity,File)>>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let entry=match entry_at(&self.binding.root,"tmp"){
                Err(e) if e.kind()==io::ErrorKind::NotFound=>{self.verify(lease)?;return Ok(None)}
                Err(e)=>return Err(e.into()),
                Ok(entry)=>entry,
            };
            let expected=id(&private_dir(&entry)?);
            let dir=dir_at(&self.binding.root,"tmp")?;
            ensure!(id(&private_dir(&dir)?)==expected,"workspace/tmp identity changed");
            self.verify(lease)?;
            let reopened=dir_at(&self.binding.root,"tmp")?;
            ensure!(id(&private_dir(&reopened)?)==expected&&!lease.is_revoked(),"workspace/tmp identity changed");
            Ok(Some((expected,dir)))
        }
        fn dependency_observation(&self,parent:&File,name:&str,path:&RelativePath,entry:Option<&File>)
            ->Result<litshop_sync::workspace_webdav::WorkspaceDependencyLink>{
            use litshop_sync::workspace_webdav::{WorkspaceDependencyLink as Link,DependencyLinkIssue as Issue,internal_dependency_target};
            let raw_path=path.as_str().to_owned();
            let Some(entry)=entry else{return Ok(Link::unresolved(raw_path,Issue::UnsafeEntry));};
            let before=entry.metadata()?;
            if before.file_type().is_symlink(){
                // Read only the link TEXT via its pinned O_PATH fd. No
                // target path is opened until it has been lexically confined.
                let mut buffer=[0u8;1025];
                let n=unsafe{libc::readlinkat(entry.as_raw_fd(),b"\0".as_ptr().cast(),
                    buffer.as_mut_ptr().cast(),buffer.len())};
                let after=entry.metadata()?;
                let reopened=entry_at(parent,name)?;
                ensure!(unchanged(&before,&after)&&unchanged(&after,&reopened.metadata()?),
                    "dependency link changed during observation");
                if n>0&&(n as usize)<buffer.len(){
                    if let Ok(raw)=std::str::from_utf8(&buffer[..n as usize]){
                        if let Some(target)=internal_dependency_target(path.as_str(),raw){
                            let candidate=RelativePath::new(&target)?;
                            let proved=(||->Result<()>{
                                let (dir,leaf)=self.parent(&candidate)?;
                                let file=entry_at(&dir,&leaf)?;
                                ensure!(ordinary_file(&file).is_ok()||ordinary_dir(&file).is_ok(),"dependency target not ordinary");
                                self.verify_parent(&candidate,&dir)?;
                                Ok(())
                            })().is_ok();
                            if proved{return Ok(Link::internal(raw_path,target))}
                        }
                    }
                }
                return Ok(Link::unresolved(raw_path,Issue::OutsideOrUnavailable))
            }
            if before.is_file()&&before.nlink()>1{return Ok(Link::unresolved(raw_path,Issue::HardLinked))}
            ensure!(ordinary_file(entry).is_err()&&ordinary_dir(entry).is_err(),"dependency entry is now an ordinary file or directory");
            Ok(Link::unresolved(raw_path,Issue::UnsafeEntry))
        }
        pub(super) fn inspect_dependency_link(&self,lease:&WorkspaceLease,path:&RelativePath)
            ->Result<litshop_sync::workspace_webdav::WorkspaceDependencyLink>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (parent,name)=self.parent(path)?;
            let entry=entry_at(&parent,&name).ok();
            ensure!(entry.is_some()||names(&parent,MAX_SCAN)?.iter().any(|v|v==&name),"dependency entry disappeared");
            let result=self.dependency_observation(&parent,&name,path,entry.as_ref())?;
            self.verify_parent(path,&parent)?;
            self.verify(lease)?;
            Ok(result)
        }
        pub(super) fn list(
            &self,
            lease: &WorkspaceLease,
            dir: Option<&RelativePath>,
            after: Option<&RelativePath>,
            limit: usize,
            portable:bool,
        ) -> Result<WorkspaceList> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let f = dir_at(
                &self.binding.root,
                dir.map(RelativePath::as_str).unwrap_or(""),
            )?;
            let mut entries = Vec::new();
            let mut skipped = 0;
            let mut skipped_sensitive=0;
            let mut sensitive_before_page_end=0;
            let mut dependency_links=Vec::new();
            let mut links_before_page_end=0;
            for name in names(&f, MAX_SCAN)? {
                if name.eq_ignore_ascii_case(CONTROL) {
                    continue;
                }
                let path = dir
                    .map(|p| format!("{}/{name}", p.as_str()))
                    .unwrap_or_else(|| name.clone());
                if after.is_some_and(|cursor| path.as_str() <= cursor.as_str()) {
                    continue;
                }
                // Do not open or stat a classified credential entry, even
                // where a directory is otherwise within the reviewed root.
                use litshop_plugins::sensitive_locator::{classify,SensitiveLocatorKind};
                if classify(&path).is_some_and(|v|v.kind()!=SensitiveLocatorKind::InvalidLocator){
                    skipped_sensitive+=1;continue;
                }
                if RelativePath::new(&path).is_err() {
                    skipped += 1;
                    continue;
                }
                let dependency=portable&&litshop_sync::workspace_webdav::is_workspace_dependency_path(&path);
                let entry=match entry_at(&f,&name){
                    Ok(entry)=>entry,
                    Err(_) if dependency=>{
                        dependency_links.push(self.dependency_observation(&f,&name,&RelativePath::new(&path)?,None)?);
                        continue;
                    }
                    Err(_)=>{skipped+=1;continue}
                };
                let m = entry.metadata()?;
                let (kind, size) = if m.is_file() && ordinary_file(&entry).is_ok() {
                    (EntryKind::File, Some(m.len()))
                } else if m.is_dir() && ordinary_dir(&entry).is_ok() {
                    (EntryKind::Directory, None)
                } else {
                    if dependency{
                        dependency_links.push(self.dependency_observation(&f,&name,&RelativePath::new(&path)?,Some(&entry))?);
                    }else{skipped+=1;}
                    continue;
                };
                entries.push(WorkspaceEntry { path, kind, size });
                if entries.len()<=limit{sensitive_before_page_end=skipped_sensitive;links_before_page_end=dependency_links.len();}
                if entries.len() > limit {
                    break;
                }
            }
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            let truncated = entries.len() > limit;
            entries.truncate(limit);
            self.verify(lease)?;
            let current = dir_at(
                &self.binding.root,
                dir.map(RelativePath::as_str).unwrap_or(""),
            )?;
            ensure!(
                id(&current.metadata()?) == id(&f.metadata()?),
                "workspace directory changed"
            );
            Ok(WorkspaceList {
                entries,
                truncated,
                skipped_unsafe: skipped,
                skipped_sensitive:if truncated{sensitive_before_page_end}else{skipped_sensitive},
                dependency_links:{if truncated{dependency_links.truncate(links_before_page_end);}dependency_links},
            })
        }
        pub(super) fn read(
            &self,
            lease: &WorkspaceLease,
            path: &RelativePath,
            offset: u64,
            max: usize,
        ) -> Result<WorkspaceRead> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (parent, name) = self.parent(path)?;
            let (snapshot, bytes) = capture(&parent, &name, Some((offset, max)))?;
            self.verify(lease)?;
            self.verify_parent(path, &parent)?;
            Ok(WorkspaceRead {
                path: path.as_str().into(),
                offset,
                bytes,
                total_bytes: snapshot.size,
                sha256: snapshot.sha256,
            })
        }
        pub(super) fn archive_stream(
            &self,
            lease: &WorkspaceLease,
            path: &RelativePath,
            out: &mut dyn Write,
            current: &dyn Fn() -> bool,
        ) -> Result<WorkspaceArchiveRead> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            ensure!(current(), "workspace archive read canceled or revoked");
            self.verify(lease)?;
            let (parent, name) = self.parent(path)?;
            let mut file = file_at(&parent, &name)?;
            let before = ordinary_file(&file)?;
            let read = copy_archive_bytes(&mut file, out, before.len(), current)?;
            let after = ordinary_file(&file)?;
            ensure!(unchanged(&before, &after), "workspace archive file changed during read");
            self.verify_parent(path, &parent)?;
            let reopened = file_at(&parent, &name)?;
            ensure!(
                unchanged(&after, &ordinary_file(&reopened)?),
                "workspace archive file changed during verification"
            );
            self.verify_parent(path, &parent)?;
            self.verify(lease)?;
            ensure!(current(), "workspace archive read canceled or revoked");
            Ok(read)
        }
        pub(super) fn review_write(
            &self,
            lease: &WorkspaceLease,
            path: &RelativePath,
            expected: WriteExpectation,
            data: Vec<u8>,
        ) -> Result<WriteReview> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (parent, name) = self.parent(path)?;
            let snapshot = match expected {
                WriteExpectation::Missing => {
                    ensure_missing(&parent, &name)?;
                    None
                }
                WriteExpectation::Sha256(h) => {
                    let (s, _) = capture(&parent, &name, None)?;
                    ensure!(s.sha256 == h, "workspace write conflict: digest mismatch");
                    Some(s)
                }
            };
            self.verify(lease)?;
            self.verify_parent(path, &parent)?;
            let kind = if snapshot.is_some() {
                MutationKind::Replace
            } else {
                MutationKind::Create
            };
            Ok(WriteReview {
                receipt: receipt(
                    lease,
                    kind,
                    path,
                    snapshot.as_ref().map(|s| s.sha256.clone()),
                    Some(hash(&data)),
                    None,
                ),
                lease_id: lease.lease_id,
                data,
                expected: snapshot,
                parent_id: id(&parent.metadata()?),
            })
        }
        fn begin(&self, record: &MutationReceipt) -> Result<File> {
            let name = record.id.to_string();
            mkdir(&self.txns, &name)?;
            self.txns.sync_all()?;
            let d = private_child(&self.txns, &name, false)?;
            save_record(&d, INTENT, record)?;
            Ok(d)
        }
        fn finish(
            &self,
            tx: &File,
            parent: &File,
            record: &MutationReceipt,
        ) -> Result<MutationReceipt> {
            (|| -> Result<()> {
                parent.sync_all()?;
                tx.sync_all()?;
                save_record(tx, COMMITTED, record)?;
                Ok(())
            })()
            .with_context(|| {
                format!(
                    "mutation may already be committed; inspect retained transaction {}",
                    record.id
                )
            })?;
            Ok(record.clone())
        }
        fn verify_expected(
            &self,
            parent: &File,
            name: &str,
            expected: Option<&Snapshot>,
        ) -> Result<()> {
            if let Some(expected) = expected {
                ensure!(
                    capture(parent, name, None)?.0 == *expected,
                    "workspace file changed since exact review"
                );
            } else {
                ensure_missing(parent, name)?
            }
            Ok(())
        }
        fn prepare_bytes(&self, tx: &File, bytes: &[u8]) -> Result<Snapshot> {
            let mut f = new_file(tx, CONTENT)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            tx.sync_all()?;
            Ok(capture(tx, CONTENT, None)?.0)
        }
        pub(super) fn apply_write(
            &self,
            lease: &WorkspaceLease,
            review: WriteReview,
            current: &dyn Fn() -> bool,
        ) -> Result<MutationReceipt> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let path = RelativePath::new(&review.receipt.target)?;
            let (parent, name) = self.parent(&path)?;
            ensure!(
                id(&parent.metadata()?) == review.parent_id,
                "workspace parent replaced since review"
            );
            self.verify_expected(&parent, &name, review.expected.as_ref())?;
            let tx = self.begin(&review.receipt)?;
            let prepared = self.prepare_bytes(&tx, &review.data)?;
            ensure!(
                Some(&prepared.sha256) == review.receipt.after_sha256.as_ref(),
                "workspace staged digest mismatch"
            );
            self.verify_expected(&parent, &name, review.expected.as_ref())?;
            self.verify(lease)?;
            self.verify_parent(&path, &parent)?;
            ensure!(
                !lease.is_revoked() && current(),
                "workspace mutation authorization canceled before publication"
            );
            if let Some(expected) = review.expected {
                rename(&tx, CONTENT, &parent, &name, libc::RENAME_EXCHANGE)?;
                // Old bytes remain in tx/CONTENT. If an external same-UID
                // writer raced the exchange, attempt a no-loss rollback only
                // while both entries still match the observed exchanged files.
                let old = capture(&tx, CONTENT, None);
                let new = capture(&parent, &name, None);
                if !old.as_ref().is_ok_and(|(o, _)| same_moved(o, &expected))
                    || !new.as_ref().is_ok_and(|(n, _)| same_moved(n, &prepared))
                {
                    if let (Ok((old, _)), Ok((new, _))) = (&old, &new) {
                        if same_moved(new, &prepared)
                            && capture(&tx, CONTENT, None).is_ok_and(|(v, _)| same_moved(&v, old))
                            && capture(&parent, &name, None).is_ok_and(|(v, _)| same_moved(&v, new))
                        {
                            let _ = rename(&tx, CONTENT, &parent, &name, libc::RENAME_EXCHANGE);
                        }
                    }
                    let _ = parent.sync_all();
                    let _ = tx.sync_all();
                    bail!(
                        "concurrent workspace alteration; retained transaction {}",
                        review.receipt.id
                    );
                }
            } else {
                rename(&tx, CONTENT, &parent, &name, libc::RENAME_NOREPLACE)?;
                ensure!(
                    capture(&parent, &name, None).is_ok_and(|(s, _)| same_moved(&s, &prepared)),
                    "workspace file changed during creation; retained transaction {}",
                    review.receipt.id
                );
            }
            self.finish(&tx, &parent, &review.receipt)
        }
        pub(super) fn review_delete(
            &self,
            lease: &WorkspaceLease,
            path: &RelativePath,
            expected: &str,
        ) -> Result<DeleteReview> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (parent, name) = self.parent(path)?;
            let (s, _) = capture(&parent, &name, None)?;
            ensure!(
                s.sha256 == expected,
                "workspace delete conflict: digest mismatch"
            );
            self.verify(lease)?;
            self.verify_parent(path, &parent)?;
            Ok(DeleteReview {
                receipt: receipt(
                    lease,
                    MutationKind::Delete,
                    path,
                    Some(s.sha256.clone()),
                    None,
                    None,
                ),
                lease_id: lease.lease_id,
                expected: s,
                parent_id: id(&parent.metadata()?),
            })
        }
        pub(super) fn apply_delete(
            &self,
            lease: &WorkspaceLease,
            review: DeleteReview,
            current: &dyn Fn() -> bool,
        ) -> Result<MutationReceipt> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let path = RelativePath::new(&review.receipt.target)?;
            let (parent, name) = self.parent(&path)?;
            ensure!(
                id(&parent.metadata()?) == review.parent_id,
                "workspace parent replaced since review"
            );
            self.verify_expected(&parent, &name, Some(&review.expected))?;
            let tx = self.begin(&review.receipt)?;
            self.verify_expected(&parent, &name, Some(&review.expected))?;
            self.verify(lease)?;
            self.verify_parent(&path, &parent)?;
            ensure!(
                !lease.is_revoked() && current(),
                "workspace mutation authorization canceled before publication"
            );
            rename(&parent, &name, &tx, CONTENT, libc::RENAME_NOREPLACE)?;
            if !capture(&tx, CONTENT, None).is_ok_and(|(s, _)| same_moved(&s, &review.expected)) {
                // Never overwrite a newer destination while attempting rollback.
                let _ = rename(&tx, CONTENT, &parent, &name, libc::RENAME_NOREPLACE);
                let _ = parent.sync_all();
                let _ = tx.sync_all();
                bail!(
                    "concurrent workspace alteration; retained transaction {}",
                    review.receipt.id
                );
            }
            self.finish(&tx, &parent, &review.receipt)
        }
        fn transaction_record(
            &self,
            lease: &WorkspaceLease,
            receipt_id: Uuid,
        ) -> Result<(File, MutationReceipt, bool)> {
            let tx = private_child(&self.txns, &receipt_id.to_string(), false)?;
            let intent: MutationReceipt = read_record(&tx, INTENT)?;
            ensure!(
                intent.id == receipt_id && intent.project_id == lease.project_id,
                "invalid workspace transaction receipt"
            );
            RelativePath::new(&intent.target)?;
            let committed = match entry_at(&tx, COMMITTED) {
                Ok(_) => {
                    let commit: MutationReceipt = read_record(&tx, COMMITTED)?;
                    ensure!(intent == commit, "workspace transaction marker mismatch");
                    true
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.into()),
            };
            Ok((tx, intent, committed))
        }
        pub(super) fn read_committed_artifact(&self,lease:&WorkspaceLease,id:Uuid,path:&RelativePath,sha:&str,max:usize)
            ->Result<(MutationReceipt,WorkspaceRead,Option<Vec<u8>>)>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (tx,receipt,committed)=self.transaction_record(lease,id)?;
            ensure!(committed&&receipt.target==path.as_str()&&receipt.after_sha256.as_deref()==Some(sha)&&
                matches!(receipt.kind,MutationKind::Create|MutationKind::Replace|MutationKind::Restore),"artifact committed receipt mismatch");
            let (parent,name)=self.parent(path)?;
            let (current,bytes)=capture(&parent,&name,Some((0,max)))?;
            ensure!(current.sha256==sha&&current.size==bytes.len() as u64,"artifact revision changed or exceeds bound");
            let before=if receipt.kind==MutationKind::Replace{
                let (previous,data)=capture(&tx,CONTENT,Some((0,max)))?;
                ensure!(receipt.before_sha256.as_deref()==Some(previous.sha256.as_str()),"retained artifact digest mismatch");
                (previous.size==data.len() as u64).then_some(data)
            }else{None};
            let (again_current,_)=capture(&parent,&name,None)?;
            ensure!(again_current==current,"artifact changed during retained revision read");
            self.verify(lease)?;self.verify_parent(path,&parent)?;
            let (_,again,done)=self.transaction_record(lease,id)?;
            ensure!(done&&again==receipt,"artifact committed receipt changed");
            Ok((receipt,WorkspaceRead{path:path.as_str().into(),offset:0,bytes,total_bytes:current.size,sha256:current.sha256},before))
        }
        pub(super) fn verify_committed_artifact(&self,lease:&WorkspaceLease,receipt_id:Uuid,path:&RelativePath,sha:&str,expected_previous:Option<&str>,current:&dyn Fn()->bool)
            ->Result<WorkspaceArtifactVerification>{
            let _gate=self.gate.lock().map_err(|_|anyhow!("workspace gate unavailable"))?;
            let live=||current()&&!lease.is_revoked();
            ensure!(live(),"workspace artifact authorization unavailable");
            self.verify(lease)?;
            let (tx,receipt,committed)=self.transaction_record(lease,receipt_id)?;
            ensure!(committed,"workspace artifact transaction not committed");
            validate_workspace_artifact_receipt(&receipt,lease.project_id,receipt_id,path,sha,expected_previous)?;
            let (parent,name)=self.parent(path)?;
            let (snapshot,_)=capture_guarded(&parent,&name,None,&live)?;
            ensure!(snapshot.sha256==sha,"workspace artifact current digest mismatch");
            let previous=if receipt.kind==MutationKind::Replace{
                let (previous,_)=capture_guarded(&tx,CONTENT,None,&live)?;
                ensure!(receipt.before_sha256.as_deref()==Some(previous.sha256.as_str()),"retained workspace artifact digest mismatch");
                Some(previous)
            }else{None};
            let (again_current,_)=capture_guarded(&parent,&name,None,&live)?;
            ensure!(again_current==snapshot,"workspace artifact current bytes changed");
            if let Some(previous)=&previous{
                ensure!(capture_guarded(&tx,CONTENT,None,&live)?.0==*previous,"retained workspace artifact changed");
            }
            self.verify(lease)?;self.verify_parent(path,&parent)?;
            let (again_tx,again,done)=self.transaction_record(lease,receipt_id)?;
            ensure!(done&&again==receipt&&id(&again_tx.metadata()?)==id(&tx.metadata()?)&&live(),
                "workspace artifact committed receipt changed");
            Ok(WorkspaceArtifactVerification{receipt,current_bytes:snapshot.size,previous_bytes:previous.map(|p|p.size)})
        }
        pub(super) fn transactions(
            &self,
            lease: &WorkspaceLease,
            after: Option<Uuid>,
            limit: usize,
        ) -> Result<TransactionList> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let mut entries = Vec::new();
            let mut skipped = 0;
            for name in names(&self.txns, MAX_TRANSACTION_SCAN)? {
                let Ok(id) = Uuid::parse_str(&name) else {
                    skipped += 1;
                    continue;
                };
                if id.to_string() != name {
                    skipped += 1;
                    continue;
                }
                if after.is_some_and(|cursor| id <= cursor) {
                    continue;
                }
                let Ok((tx, receipt, committed)) = self.transaction_record(lease, id) else {
                    skipped += 1;
                    continue;
                };
                let retained_content = entry_at(&tx, CONTENT)
                    .ok()
                    .is_some_and(|f| ordinary_file(&f).is_ok());
                entries.push(TransactionEntry {
                    receipt,
                    committed,
                    retained_content,
                });
                if entries.len() > limit {
                    break;
                }
            }
            entries.sort_by_key(|e| e.receipt.id);
            let truncated = entries.len() > limit;
            entries.truncate(limit);
            self.verify(lease)?;
            Ok(TransactionList {
                entries,
                truncated,
                skipped_invalid: skipped,
            })
        }
        fn restore_source(
            &self,
            lease: &WorkspaceLease,
            receipt_id: Uuid,
        ) -> Result<(File, MutationReceipt, Snapshot, bool)> {
            let (tx, intent, committed) = self.transaction_record(lease, receipt_id)?;
            ensure!(
                matches!(intent.kind, MutationKind::Delete | MutationKind::Replace),
                "transaction has no original content for restore"
            );
            let (s, _) = capture(&tx, CONTENT, None)?;
            ensure!(
                Some(&s.sha256) == intent.before_sha256.as_ref(),
                "workspace trash content failed verification"
            );
            Ok((tx, intent, s, !committed))
        }
        pub(super) fn review_restore(
            &self,
            lease: &WorkspaceLease,
            receipt_id: Uuid,
            path: &RelativePath,
            expected: &str,
        ) -> Result<RestoreReview> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (_, _, s, pending) = self.restore_source(lease, receipt_id)?;
            ensure!(s.sha256 == expected, "workspace restore digest mismatch");
            let (parent, name) = self.parent(path)?;
            ensure_missing(&parent, &name)?;
            self.verify(lease)?;
            self.verify_parent(path, &parent)?;
            let mut record = receipt(
                lease,
                MutationKind::Restore,
                path,
                None,
                Some(s.sha256.clone()),
                Some(receipt_id),
            );
            record.source_was_pending = pending;
            Ok(RestoreReview {
                receipt: record,
                lease_id: lease.lease_id,
                expected: s,
                parent_id: id(&parent.metadata()?),
            })
        }
        pub(super) fn apply_restore(
            &self,
            lease: &WorkspaceLease,
            review: RestoreReview,
            current: &dyn Fn() -> bool,
        ) -> Result<MutationReceipt> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let path = RelativePath::new(&review.receipt.target)?;
            let (parent, name) = self.parent(&path)?;
            ensure!(
                id(&parent.metadata()?) == review.parent_id,
                "workspace parent replaced since review"
            );
            ensure_missing(&parent, &name)?;
            let (source, _, s, pending) = self.restore_source(
                lease,
                review
                    .receipt
                    .restore_of
                    .context("missing restore source")?,
            )?;
            ensure!(
                s == review.expected && pending == review.receipt.source_was_pending,
                "workspace trash changed since review"
            );
            let tx = self.begin(&review.receipt)?;
            // Preserve original tombstone and content across every restore.
            let mut input = file_at(&source, CONTENT)?;
            let mut output = new_file(&tx, CONTENT)?;
            ordinary_file(&input)?;
            let n = io::copy(&mut (&mut input).take(MAX_FILE_BYTES + 1), &mut output)?;
            ensure!(n == review.expected.size, "workspace trash size mismatch");
            output.sync_all()?;
            tx.sync_all()?;
            let prepared = capture(&tx, CONTENT, None)?.0;
            ensure!(
                prepared.sha256 == review.expected.sha256
                    && capture(&source, CONTENT, None)?.0 == review.expected,
                "workspace trash changed during restore"
            );
            ensure_missing(&parent, &name)?;
            self.verify(lease)?;
            self.verify_parent(&path, &parent)?;
            ensure!(
                !lease.is_revoked() && current(),
                "workspace mutation authorization canceled before publication"
            );
            rename(&tx, CONTENT, &parent, &name, libc::RENAME_NOREPLACE)?;
            ensure!(
                capture(&parent, &name, None).is_ok_and(|(v, _)| same_moved(&v, &prepared)),
                "workspace file changed during restore; retained transaction {}",
                review.receipt.id
            );
            self.finish(&tx, &parent, &review.receipt)
        }
        pub(super) fn review_create_dir(
            &self,
            lease: &WorkspaceLease,
            path: &RelativePath,
        ) -> Result<DirectoryReview> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let (parent, name) = self.parent(path)?;
            ensure_missing(&parent, &name)?;
            self.verify(lease)?;
            self.verify_parent(path, &parent)?;
            Ok(DirectoryReview {
                receipt: receipt(lease, MutationKind::CreateDirectory, path, None, None, None),
                lease_id: lease.lease_id,
                parent_id: id(&parent.metadata()?),
            })
        }
        pub(super) fn apply_create_dir(
            &self,
            lease: &WorkspaceLease,
            review: DirectoryReview,
            current: &dyn Fn() -> bool,
        ) -> Result<MutationReceipt> {
            let _gate = self
                .gate
                .lock()
                .map_err(|_| anyhow!("workspace gate unavailable"))?;
            self.verify(lease)?;
            let path = RelativePath::new(&review.receipt.target)?;
            let (parent, name) = self.parent(&path)?;
            ensure!(
                id(&parent.metadata()?) == review.parent_id,
                "workspace parent replaced since review"
            );
            ensure_missing(&parent, &name)?;
            let tx = self.begin(&review.receipt)?;
            ensure_missing(&parent, &name)?;
            self.verify(lease)?;
            self.verify_parent(&path, &parent)?;
            ensure!(
                !lease.is_revoked() && current(),
                "workspace mutation authorization canceled before publication"
            );
            mkdir(&parent, &name)?;
            let new = dir_at(&parent, &name)?;
            private_dir(&new)?;
            new.sync_all()?;
            self.finish(&tx, &parent, &review.receipt)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_strict_and_portable() {
        for bad in [
            "",
            "/abs",
            "a//b",
            "a/",
            "..",
            "../outside",
            "a/../b",
            "./a",
            "a/./b",
            "a\\b",
            "C:hi",
            "a:stream",
            "a\0b",
            "a\nb",
            "a.",
            "a ",
            "a/NUL.txt",
            "COM¹.txt",
            "a/CONOUT$",
            ".litshop-workspace",
            "a/.LITSHOP-WORKSPACE/x",
            "a/<bad>",
        ] {
            assert!(RelativePath::new(bad).is_err(), "accepted {bad:?}");
        }
        assert!(RelativePath::new("data/结果.csv").is_ok());
        assert!(RelativePath::new(".gitignore").is_ok());
    }

    #[cfg(target_os = "linux")]
    mod linux_tests {
        use super::*;
        use std::{
            fs,
            os::unix::{
                fs::{symlink, DirBuilderExt, PermissionsExt},
                io::AsRawFd,
            },
        };

        struct Fixture {
            _temp: tempfile::TempDir,
            root: PathBuf,
            library: PathBuf,
            project: Uuid,
        }
        impl Fixture {
            fn new() -> Self {
                // The implementation deliberately refuses group/world-writable
                // ancestors, including the usual system /tmp.
                let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
                let root = temp.path().join("project");
                let library = temp.path().join("library");
                fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
                fs::DirBuilder::new().mode(0o700).create(&library).unwrap();
                Self {
                    _temp: temp,
                    root,
                    library,
                    project: Uuid::new_v4(),
                }
            }
            fn review(&self) -> WorkspaceRootReview {
                WorkspaceRootReview::new(self.project, &self.root, &self.library).unwrap()
            }
            fn lease(&self, rights: WorkspaceRights) -> WorkspaceLease {
                self.review().approve(true, rights).unwrap()
            }
            fn write(&self, name: &str, bytes: &[u8]) {
                fs::write(self.root.join(name), bytes).unwrap();
            }
        }
        fn p(path: &str) -> RelativePath {
            RelativePath::new(path).unwrap()
        }

        #[test]
        fn deny_no_side_effect_and_scope_permissions_revocation() {
            let f = Fixture::new();
            assert!(f.review().approve(false, WorkspaceRights::ALL).is_err());
            assert!(!f.root.join(CONTROL).exists());
            f.write("a.txt", b"hello");
            let lease = f.lease(WorkspaceRights::READ_ONLY);
            assert_eq!(lease.read(&p("a.txt"), 1, 2).unwrap().bytes, b"el");
            assert_eq!(lease.list(None, 8).unwrap().entries.len(), 1);
            assert!(lease
                .review_write(&p("b"), WriteExpectation::Missing, b"no".to_vec())
                .is_err());
            assert!(lease.review_delete(&p("a.txt"), &hash(b"hello")).is_err());
            assert!(f.review().approve(true, WorkspaceRights::ALL).is_err());
            lease.revoke();
            assert!(lease.read(&p("a.txt"), 0, 2).is_err());
            assert!(lease.list(None, 8).is_err());
            drop(lease);
            let lease = f.lease(WorkspaceRights::ALL);
            let review = lease
                .review_write(&p("b"), WriteExpectation::Missing, b"yes".to_vec())
                .unwrap();
            assert!(lease.apply_write(review, false).is_err());
            assert!(!f.root.join("b").exists());
            let review = lease
                .review_write(&p("b"), WriteExpectation::Missing, b"yes".to_vec())
                .unwrap();
            lease.revoke();
            assert!(lease.apply_write(review, true).is_err());
            assert!(!f.root.join("b").exists());
        }

        #[test]
        fn owner_tmp_preparation_is_private_fixed_and_identity_fenced(){
            let f=Fixture::new();
            let sentinel=f.library.join("outside-sentinel");
            fs::write(&sentinel,b"outside").unwrap();
            let readonly=f.lease(WorkspaceRights::READ_ONLY);
            assert!(readonly.prepare_temporary_directory(true,&||true).is_err());
            assert!(!f.root.join("tmp").exists());
            drop(readonly);
            let lease=f.lease(WorkspaceRights::ALL);
            assert!(lease.prepare_temporary_directory(false,&||true).is_err());
            assert!(!f.root.join("tmp").exists());
            assert!(lease.prepare_temporary_directory(true,&||false).is_err());
            let proof=lease.prepare_temporary_directory(true,&||true).unwrap();
            lease.revalidate_temporary_directory(&proof).unwrap();
            f.write("tmp/live.log",b"preserve running file");
            lease.prepare_temporary_directory(true,&||true).unwrap();
            assert_eq!(fs::read(f.root.join("tmp/live.log")).unwrap(),b"preserve running file");
            let retained=f.root.join("retained-original-tmp");
            fs::rename(f.root.join("tmp"),&retained).unwrap();
            std::os::unix::fs::symlink(&f.library,f.root.join("tmp")).unwrap();
            assert!(lease.revalidate_temporary_directory(&proof).is_err());
            assert!(lease.prepare_temporary_directory(true,&||true).is_err());
            assert_eq!(fs::read(&sentinel).unwrap(),b"outside");
            assert_eq!(fs::read(retained.join("live.log")).unwrap(),b"preserve running file");
            // Explicitly chosen existing directory with an unrelated name at
            // tmp is never replaced, even after owner setup approval.
            fs::remove_file(f.root.join("tmp")).unwrap();
            fs::write(f.root.join("tmp"),b"existing data").unwrap();
            assert!(lease.prepare_temporary_directory(true,&||true).is_err());
            assert_eq!(fs::read(f.root.join("tmp")).unwrap(),b"existing data");
        }

        #[test]
        fn credential_locations_do_not_enter_listings_or_workspace_access(){
            let f=Fixture::new();
            fs::DirBuilder::new().mode(0o700).create(f.root.join(".ssh")).unwrap();
            f.write(".ssh/id_ed25519",b"private fixture");
            f.write(".env.example",b"KEY=not-safe-by-name");
            f.write("credentials.rs",b"pub struct Credentials;");
            f.write("z.txt",b"safe");
            let lease=f.lease(WorkspaceRights::READ_ONLY);
            for name in [".ssh",".ssh/id_ed25519",".env.example","nested/.AWS/config"]{
                assert!(RelativePath::new(name).is_err());
            }
            let first=lease.list(None,1).unwrap();
            assert_eq!(first.entries[0].path,"credentials.rs");
            assert_eq!(first.skipped_sensitive,2);
            assert!(first.truncated);
            assert_eq!(first.skipped_unsafe,0);
            let next=lease.list_after(None,Some(&p("credentials.rs")),1).unwrap();
            assert_eq!(next.entries[0].path,"z.txt");
            assert_eq!(next.skipped_sensitive,0);
            assert!(!next.truncated);
            assert_eq!(lease.read(&p("credentials.rs"),0,128).unwrap().bytes,b"pub struct Credentials;");
        }

        #[test]
        fn portable_dependency_links_are_observations_not_agent_follow_grants(){
            use litshop_sync::workspace_webdav::DependencyLinkIssue;
            let f=Fixture::new();
            fs::create_dir_all(f.root.join("node_modules/.bin")).unwrap();
            f.write("node_modules/real.js",b"actual dependency");
            let outside=f.library.join("external");
            fs::write(&outside,b"outside bytes").unwrap();
            symlink("../real.js",f.root.join("node_modules/.bin/internal")).unwrap();
            symlink(&outside,f.root.join("node_modules/.bin/external")).unwrap();
            fs::hard_link(&outside,f.root.join("node_modules/.bin/hard")).unwrap();
            let lease=f.lease(WorkspaceRights::READ_ONLY);
            let dir=p("node_modules/.bin");
            let normal=lease.list(Some(&dir),32).unwrap();
            assert!(normal.entries.is_empty()&&normal.dependency_links.is_empty());
            assert!(lease.read(&p("node_modules/.bin/internal"),0,64).is_err());
            let portable=lease.portable_list_after(Some(&dir),None,32).unwrap();
            assert_eq!(portable.dependency_links.len(),3);
            assert_eq!(portable.skipped_unsafe,0);
            let internal=lease.inspect_dependency_link(&p("node_modules/.bin/internal")).unwrap();
            assert_eq!(internal.target_path.as_deref(),Some("node_modules/real.js"));
            let external=lease.inspect_dependency_link(&p("node_modules/.bin/external")).unwrap();
            assert_eq!(external.issue,Some(DependencyLinkIssue::OutsideOrUnavailable));
            assert!(external.target_path.is_none());
            assert_eq!(lease.inspect_dependency_link(&p("node_modules/.bin/hard")).unwrap().issue,Some(DependencyLinkIssue::HardLinked));
            assert!(!serde_json::to_string(&portable).unwrap().contains("external"));
            assert_eq!(fs::read(outside).unwrap(),b"outside bytes");
        }

        #[test]
        fn archive_stream_large_file_keeps_agent_limit_and_exact_digest() {
            use std::io::Write;
            let f = Fixture::new();
            let path = p("large.bin");
            let file_path = f.root.join(path.as_str());
            let block: Vec<_> = (0..64 * 1024).map(|i| (i % 251) as u8).collect();
            let mut file = fs::File::create(&file_path).unwrap();
            let mut expected = Sha256::new();
            // A real >64 MiB file, generated in small blocks; no whole-file
            // allocation on either side of the archive stream.
            for _ in 0..1025 {
                file.write_all(&block).unwrap();
                expected.update(&block);
            }
            drop(file);
            let expected = format!("{:x}", expected.finalize());
            let lease = f.lease(WorkspaceRights::READ_ONLY);
            assert!(lease.read(&path, 0, 1).is_err());
            assert!(lease.snapshot_read_file(&path).is_err());
            struct DigestWriter {
                digest: Sha256,
                count: u64,
                largest_write: usize,
            }
            impl Write for DigestWriter {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                    self.digest.update(b);
                    self.count += b.len() as u64;
                    self.largest_write = self.largest_write.max(b.len());
                    Ok(b.len())
                }
                fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            let mut writer = DigestWriter {digest: Sha256::new(), count: 0, largest_write: 0};
            let receipt = lease.archive_stream(&path, &mut writer, &|| true).unwrap();
            assert_eq!(receipt.total_bytes, MAX_FILE_BYTES + 64 * 1024);
            assert_eq!(receipt.total_bytes, writer.count);
            assert_eq!(receipt.sha256, expected);
            assert_eq!(format!("{:x}", writer.digest.finalize()), expected);
            assert!(writer.largest_write <= 64 * 1024);
            assert_eq!(fs::metadata(&file_path).unwrap().len(), receipt.total_bytes);
        }

        #[test]
        fn archive_stream_checks_scope_cancellation_and_revoke() {
            use std::{cell::Cell, io::Write};
            let f = Fixture::new();
            f.write("a", &vec![42; 2 * 64 * 1024]);
            let path = p("a");
            let mut sink = Vec::new();
            let lease = f.lease(WorkspaceRights {read: false, ..WorkspaceRights::READ_ONLY});
            assert!(lease.archive_stream(&path, &mut sink, &|| true).is_err());
            drop(lease);
            let lease = f.lease(WorkspaceRights::READ_ONLY);
            assert!(lease.archive_stream(&path, &mut sink, &|| false).is_err());
            assert!(sink.is_empty());
            struct StopWriter<'a> { live: &'a Cell<bool>, lease: Option<&'a WorkspaceLease>, bytes: usize }
            impl Write for StopWriter<'_> {
                fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                    self.bytes += b.len();
                    if let Some(lease) = self.lease {
                        lease.revoke();
                    } else {
                        self.live.set(false);
                    }
                    Ok(b.len())
                }
                fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            let live = Cell::new(true);
            let mut writer = StopWriter {live: &live, lease: None, bytes: 0};
            assert!(lease.archive_stream(&path, &mut writer, &|| live.get()).is_err());
            assert_eq!(writer.bytes, 64 * 1024);
            live.set(true);
            let mut writer = StopWriter {live: &live, lease: Some(&lease), bytes: 0};
            assert!(lease.archive_stream(&path, &mut writer, &|| live.get()).is_err());
            assert_eq!(writer.bytes, 64 * 1024);
            assert!(lease.archive_stream(&path, &mut sink, &|| true).is_err());
            assert_eq!(fs::metadata(f.root.join("a")).unwrap().len(), 128 * 1024);
        }

        #[test]
        fn archive_stream_rejects_links_special_files_and_oversize_before_output() {
            let f = Fixture::new();
            let secret = f.library.join("secret");
            fs::write(&secret, b"outside").unwrap();
            symlink(&secret, f.root.join("symlink")).unwrap();
            symlink(&f.library, f.root.join("linkdir")).unwrap();
            fs::hard_link(&secret, f.root.join("hard")).unwrap();
            let fifo = std::ffi::CString::new(f.root.join("fifo").as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            fs::File::create(f.root.join("huge")).unwrap()
                .set_len(MAX_ARCHIVE_FILE_BYTES + 1).unwrap();
            let lease = f.lease(WorkspaceRights::READ_ONLY);
            for path in ["symlink", "linkdir/secret", "hard", "fifo", "huge"] {
                let mut sink = Vec::new();
                assert!(lease.archive_stream(&p(path), &mut sink, &|| true).is_err(), "{path}");
                assert!(sink.is_empty(), "{path}");
            }
        }

        #[test]
        fn archive_stream_rejects_midstream_content_and_path_replacement() {
            use std::io::Write;
            let f = Fixture::new();
            fs::DirBuilder::new().mode(0o700).create(f.root.join("data")).unwrap();
            let file = f.root.join("data/a");
            let lease = f.lease(WorkspaceRights::READ_ONLY);
            let path = p("data/a");
            let original = vec![17; 128 * 1024];
            struct ModifyWriter<F: FnOnce()> { action: Option<F>, bytes: usize }
            impl<F: FnOnce()> Write for ModifyWriter<F> {
                fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                    if let Some(action) = self.action.take() { action(); }
                    self.bytes += bytes.len();
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
            }
            fs::write(&file, &original).unwrap();
            let mut writer = ModifyWriter {action: Some(|| {
                // Same length, different contents; metadata changed.
                fs::write(&file, vec![93; 128 * 1024]).unwrap();
            }), bytes: 0};
            assert!(lease.archive_stream(&path, &mut writer, &|| true).is_err());
            assert!(writer.bytes > 0);
            fs::write(&file, &original).unwrap();
            let mut writer = ModifyWriter {action: Some(|| {
                // A new inode at the same path and with identical bytes
                // must not satisfy the original handle identity proof.
                fs::rename(&file, f.root.join("displaced")).unwrap();
                fs::write(&file, &original).unwrap();
            }), bytes: 0};
            assert!(lease.archive_stream(&path, &mut writer, &|| true).is_err());
            assert_eq!(fs::read(f.root.join("displaced")).unwrap(), original);
            let mut writer = ModifyWriter {action: Some(|| {
                fs::rename(f.root.join("data"), f.root.join("old-data")).unwrap();
                fs::DirBuilder::new().mode(0o700).create(f.root.join("data")).unwrap();
                fs::write(&file, &original).unwrap();
            }), bytes: 0};
            assert!(lease.archive_stream(&path, &mut writer, &|| true).is_err());
            assert_eq!(fs::read(f.root.join("old-data/a")).unwrap(), original);
        }

        #[test]
        fn create_replace_delete_restore_and_reopen() {
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            let dir = lease.review_create_dir(&p("data")).unwrap();
            lease.apply_create_dir(dir, true).unwrap();
            let path = p("data/result.csv");
            let r = lease
                .review_write(&path, WriteExpectation::Missing, b"original".to_vec())
                .unwrap();
            assert_eq!(r.data(), b"original");
            let created = lease.apply_write(r, true).unwrap();
            assert_eq!(created.kind, MutationKind::Create);
            assert_eq!(lease.read(&path, 0, 64).unwrap().sha256, hash(b"original"));
            let r = lease
                .review_write(
                    &path,
                    WriteExpectation::Sha256(hash(b"original")),
                    b"revision".to_vec(),
                )
                .unwrap();
            let changed = lease.apply_write(r, true).unwrap();
            assert_eq!(changed.kind, MutationKind::Replace);
            assert_eq!(fs::read(f.root.join(path.as_str())).unwrap(), b"revision");
            let r = lease.review_delete(&path, &hash(b"revision")).unwrap();
            let deleted = lease.apply_delete(r, true).unwrap();
            assert!(!f.root.join(path.as_str()).exists());
            assert_eq!(deleted.kind, MutationKind::Delete);
            let txns = lease.transactions(32).unwrap();
            assert_eq!(txns.entries.len(), 4);
            assert!(txns.entries.iter().all(|e| e.committed));
            assert!(txns
                .entries
                .iter()
                .any(|e| e.receipt.id == changed.id && e.retained_content));
            drop(lease);
            let lease = f.lease(WorkspaceRights::ALL);
            let r = lease
                .review_restore(deleted.id, &path, &hash(b"revision"))
                .unwrap();
            assert!(!r.receipt().source_was_pending);
            let restored = lease.apply_restore(r, true).unwrap();
            assert_eq!(restored.restore_of, Some(deleted.id));
            assert_eq!(fs::read(f.root.join(path.as_str())).unwrap(), b"revision");
            let old = p("data/original.csv");
            let r = lease
                .review_restore(changed.id, &old, &hash(b"original"))
                .unwrap();
            lease.apply_restore(r, true).unwrap();
            assert_eq!(fs::read(f.root.join(old.as_str())).unwrap(), b"original");
            assert!(lease
                .review_restore(changed.id, &old, &hash(b"original"))
                .is_err());
            // Restoring does not consume backup or tombstone metadata.
            assert!(lease
                .transactions(32)
                .unwrap()
                .entries
                .iter()
                .any(|e| e.receipt.id == changed.id && e.retained_content));
            assert!(
                WorkspaceRootReview::new(Uuid::new_v4(), &f.root, &f.library)
                    .unwrap()
                    .approve(true, WorkspaceRights::ALL)
                    .is_err()
            );
        }

        #[test]
        fn stale_reviews_cannot_overwrite_new_file_or_replaced_parent() {
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            let a = p("a");
            let r = lease
                .review_write(&a, WriteExpectation::Missing, b"ours".to_vec())
                .unwrap();
            f.write("a", b"theirs");
            assert!(lease.apply_write(r, true).is_err());
            assert_eq!(fs::read(f.root.join("a")).unwrap(), b"theirs");
            let r = lease
                .review_write(
                    &a,
                    WriteExpectation::Sha256(hash(b"theirs")),
                    b"ours".to_vec(),
                )
                .unwrap();
            f.write("a", b"other!");
            assert!(lease.apply_write(r, true).is_err());
            assert_eq!(fs::read(f.root.join("a")).unwrap(), b"other!");
            let d = lease.review_delete(&a, &hash(b"other!")).unwrap();
            fs::rename(f.root.join("a"), f.root.join("moved")).unwrap();
            f.write("a", b"other!");
            assert!(lease.apply_delete(d, true).is_err());
            assert!(f.root.join("a").exists());
            fs::DirBuilder::new()
                .mode(0o700)
                .create(f.root.join("dir"))
                .unwrap();
            let pending = lease
                .review_write(&p("dir/new"), WriteExpectation::Missing, b"data".to_vec())
                .unwrap();
            fs::rename(f.root.join("dir"), f.root.join("dir-old")).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(f.root.join("dir"))
                .unwrap();
            assert!(lease.apply_write(pending, true).is_err());
            assert!(!f.root.join("dir/new").exists());
        }

        #[test]
        fn symlink_hardlink_fifo_and_unsafe_directories_fail_closed() {
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            let secret = f.library.join("secret");
            fs::write(&secret, b"outside").unwrap();
            symlink(&secret, f.root.join("symlink")).unwrap();
            symlink(&f.library, f.root.join("linkdir")).unwrap();
            symlink(f.library.join("missing"), f.root.join("dangling")).unwrap();
            fs::hard_link(&secret, f.root.join("hard")).unwrap();
            let fifo =
                std::ffi::CString::new(f.root.join("fifo").as_os_str().as_encoded_bytes()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            fs::create_dir(f.root.join("public")).unwrap();
            fs::set_permissions(f.root.join("public"), fs::Permissions::from_mode(0o777)).unwrap();
            fs::create_dir(f.root.join("public/sub")).unwrap();
            f.write("public/sub/inner", b"safe?");
            for path in [
                "symlink",
                "linkdir/secret",
                "hard",
                "fifo",
                "public/sub/inner",
            ] {
                assert!(lease.read(&p(path), 0, 64).is_err(), "{path}");
                assert!(
                    lease.review_delete(&p(path), &hash(b"outside")).is_err(),
                    "{path}"
                );
            }
            for path in ["symlink", "linkdir/new", "dangling", "hard", "fifo"] {
                assert!(
                    lease
                        .review_write(&p(path), WriteExpectation::Missing, b"bad".to_vec())
                        .is_err(),
                    "{path}"
                );
            }
            assert!(lease.list(Some(&p("linkdir")), 8).is_err());
            let listing = lease.list(None, 32).unwrap();
            assert!(listing.entries.is_empty());
            assert_eq!(listing.skipped_unsafe, 6);
            assert_eq!(fs::read(secret).unwrap(), b"outside");
            assert!(!f.library.join("new").exists());
        }

        #[test]
        fn approved_root_replacement_and_cross_lease_review_are_denied() {
            let f = Fixture::new();
            let review = f.review();
            fs::rename(&f.root, f.root.with_file_name("old-root")).unwrap();
            fs::DirBuilder::new().mode(0o700).create(&f.root).unwrap();
            assert!(review.approve(true, WorkspaceRights::ALL).is_err());
            assert!(!f.root.join(CONTROL).exists());
            let lease = f.lease(WorkspaceRights::ALL);
            let r = lease
                .review_write(&p("file"), WriteExpectation::Missing, b"hi".to_vec())
                .unwrap();
            drop(lease);
            let lease = f.lease(WorkspaceRights::ALL);
            assert!(lease.apply_write(r, true).is_err());
            fs::rename(&f.root, f.root.with_file_name("another-root")).unwrap();
            symlink(&f.library, &f.root).unwrap();
            assert!(lease.list(None, 8).is_err());
            assert!(WorkspaceRootReview::new(Uuid::new_v4(), &f.library, &f.library).is_err());
        }

        #[test]
        fn pending_delete_can_restore_but_tampered_trash_is_denied() {
            let f = Fixture::new();
            f.write("gone", b"original");
            let lease = f.lease(WorkspaceRights::ALL);
            let r = lease.review_delete(&p("gone"), &hash(b"original")).unwrap();
            let deletion = lease.apply_delete(r, true).unwrap();
            drop(lease);
            // Simulate interruption after source move, before durable commit.
            let tx = f
                .root
                .join(CONTROL)
                .join("transactions")
                .join(deletion.id.to_string());
            fs::remove_file(tx.join("committed.json")).unwrap();
            let lease = f.lease(WorkspaceRights::ALL);
            let row = lease.transactions(8).unwrap().entries.pop().unwrap();
            assert!(!row.committed && row.retained_content);
            let r = lease
                .review_restore(deletion.id, &p("recovered"), &hash(b"original"))
                .unwrap();
            assert!(r.receipt().source_was_pending);
            lease.apply_restore(r, true).unwrap();
            assert_eq!(fs::read(f.root.join("recovered")).unwrap(), b"original");
            let review = lease
                .review_restore(deletion.id, &p("again"), &hash(b"original"))
                .unwrap();
            fs::write(tx.join("content"), b"tampered").unwrap();
            assert!(lease.apply_restore(review, true).is_err());
            assert!(lease
                .review_restore(deletion.id, &p("again"), &hash(b"original"))
                .is_err());
            assert!(!f.root.join("again").exists());
        }

        #[test]
        fn stable_ordered_pages_and_lost_binding_are_not_silently_adopted() {
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            for name in ["c", "a", "b"] {
                let r = lease
                    .review_write(
                        &p(name),
                        WriteExpectation::Missing,
                        name.as_bytes().to_vec(),
                    )
                    .unwrap();
                lease.apply_write(r, true).unwrap();
            }
            let page = lease.list(None, 2).unwrap();
            assert!(page.truncated);
            assert_eq!(
                page.entries
                    .iter()
                    .map(|e| e.path.as_str())
                    .collect::<Vec<_>>(),
                vec!["a", "b"]
            );
            let next = lease.list_after(None, Some(&p("b")), 2).unwrap();
            assert!(!next.truncated);
            assert_eq!(next.entries[0].path, "c");
            assert!(lease
                .list_after(None, Some(&p("elsewhere/file")), 2)
                .is_err());
            let page = lease.transactions(2).unwrap();
            assert!(page.truncated);
            let cursor = page.entries.last().unwrap().receipt.id;
            let next = lease.transactions_after(Some(cursor), 2).unwrap();
            assert!(!next.truncated);
            assert_eq!(next.entries.len(), 1);
            assert!(next.entries[0].receipt.id > cursor);
            drop(lease);
            fs::remove_file(f.root.join(CONTROL).join("project.json")).unwrap();
            assert!(f.review().approve(true, WorkspaceRights::ALL).is_err());
            assert!(!f.root.join(CONTROL).join("project.json").exists());
            assert_eq!(fs::read(f.root.join("a")).unwrap(), b"a");
        }

        #[test]
        fn guarded_commit_rechecks_after_staging_before_target_publication() {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            let target = p("cancel-before-publication");
            let preview = lease
                .review_write(&target, WriteExpectation::Missing, b"staged".to_vec())
                .unwrap();
            let ticks = AtomicUsize::new(0);
            // Entry check passes, final check after intent/staging fails.
            assert!(lease
                .apply_write_guarded(preview, true, &|| ticks.fetch_add(1, Ordering::AcqRel) == 0)
                .is_err());
            assert!(ticks.load(Ordering::Acquire) >= 2);
            assert!(!f.root.join(target.as_str()).exists());
            let entries = lease.transactions(8).unwrap().entries;
            assert_eq!(entries.len(), 1);
            assert!(!entries[0].committed);
        }

        #[test]
        fn bounded_read_and_hidden_transaction_metadata() {
            let f = Fixture::new();
            let lease = f.lease(WorkspaceRights::ALL);
            let bytes = vec![7; MAX_READ_BYTES + 1];
            f.write("big", &bytes);
            let part = lease.read(&p("big"), MAX_READ_BYTES as u64, 2).unwrap();
            assert_eq!(part.bytes, vec![7]);
            assert_eq!(part.sha256, hash(&bytes));
            assert!(lease.read(&p("big"), 0, MAX_READ_BYTES + 1).is_err());
            assert!(lease
                .read(&p("big"), (MAX_READ_BYTES + 2) as u64, 1)
                .is_err());
            let file = fs::OpenOptions::new()
                .write(true)
                .open(f.root.join("big"))
                .unwrap();
            file.set_len(MAX_FILE_BYTES + 1).unwrap();
            assert!(lease.read(&p("big"), 0, 1).is_err());
            assert!(!lease
                .list(None, 8)
                .unwrap()
                .entries
                .iter()
                .any(|e| e.path == CONTROL));
            assert!(lease
                .review_write(
                    &p("huge"),
                    WriteExpectation::Missing,
                    vec![0; MAX_WRITE_BYTES + 1]
                )
                .is_err());
            let _ = file.as_raw_fd();
        }
    }
}


#[cfg(all(test,target_os="linux"))]
mod resource_volume_tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;
    #[test]
    fn actual_reviewed_volume_and_revocation()->Result<()>{
        let temp=tempfile::tempdir_in(std::env::current_dir()?)?;
        let workspace=temp.path().join("workspace");
        let literature=temp.path().join("library");
        for p in [&workspace,&literature]{std::fs::DirBuilder::new().mode(0o700).create(p)?;}
        let id=Uuid::new_v4();
        let lease=WorkspaceRootReview::new(id,&workspace,&literature)?.approve(true,WorkspaceRights::READ_ONLY)?;
        let sample=lease.disk_sample().expect("actual reviewed volume");
        assert!(sample.total_bytes>0&&sample.available_bytes<=sample.total_bytes);
        assert_eq!(sample.low_space,sample.available_bytes<crate::workspace_resources::LOW_DISK_BYTES);
        lease.revoke();assert!(lease.disk_sample().is_none());
        drop(lease);
        let denied=WorkspaceRootReview::new(id,&workspace,&literature)?.approve(true,WorkspaceRights{list:false,read:false,write:false,delete:false})?;
        assert!(denied.disk_sample().is_none());
        Ok(())
    }
}
