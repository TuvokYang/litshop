//! Owner-reviewed research artifact provenance. A receipt proves that selected
//! bytes matched a review at commit time, NOT that code ran or results are
//! scientifically correct. Reopening a persisted receipt requires a new local
//! review and explicit approval; its digest is only an integrity check, not
//! evidence of historical authorization. Method text is inert; no process is spawned.
//! Managed workspace support is deliberately Linux-only until the Windows
//! managed workspace prerequisite passes a real native test.
use serde::{Deserialize, Serialize};

/// Deliberately minimal path-free projection, suitable for further explicit
/// review before sharing. Neither method text nor local paths are included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactRole { Input, Output }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ArtifactEvidence {
    pub id: String,
    pub role: ArtifactRole,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct VerificationSummary {
    pub receipt_id: String,
    pub status: &'static str,
    pub artifacts: Vec<ArtifactEvidence>,
}

#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use crate::{agent_profiles::AgentLaunchReview, managed_workspace::ManagedLease};
    use anyhow::{ensure, Context, Result};
    use sha2::{Digest, Sha256};
    use std::{
        collections::BTreeSet,
        ffi::CString,
        fs::{File, Metadata, OpenOptions},
        io::{Read, Write},
        os::{fd::{AsRawFd, FromRawFd}, unix::fs::{MetadataExt, OpenOptionsExt}},
        path::Path,
        time::{Duration, Instant},
    };

    const FILE_LIMIT: u64 = 16 * 1024 * 1024;
    const TOTAL_LIMIT: u64 = 64 * 1024 * 1024;
    const ARTIFACT_LIMIT: usize = 32;
    const RECEIPT_LIMIT: u64 = 128 * 1024;
    const REVIEW_LIFETIME: Duration = Duration::from_secs(180);

    /// An owner-only selection, deliberately not deserializable or part of an
    /// external Agent tool schema. Paths are relative to the held workspace.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ArtifactSelection {
        relative_path: String,
        role: ArtifactRole,
    }
    impl ArtifactSelection {
        pub fn new(relative_path: String, role: ArtifactRole) -> Result<Self> {
            components(&relative_path)?;
            Ok(Self { relative_path, role })
        }
        pub fn relative_path(&self) -> &str { &self.relative_path }
        pub fn role(&self) -> &ArtifactRole { &self.role }
    }

    fn components(path: &str) -> Result<Vec<&str>> {
        ensure!(!path.is_empty() && path.len() <= 1024 && !path.contains('\\')
            && !path.contains(':') && !path.chars().any(char::is_control),
            "invalid local artifact path");
        let parts: Vec<_> = path.split('/').collect();
        ensure!(parts.len() <= 16 && parts.iter().all(|p| !p.is_empty()
            && *p != "." && *p != ".." && p.len() <= 255),
            "artifact must be a bounded explicit relative file path");
        Ok(parts)
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FileIdentity {
        dev: u64, ino: u64, size: u64, mtime: i64, mtime_ns: i64,
        ctime: i64, ctime_ns: i64,
    }
    impl FileIdentity {
        fn from_metadata(m: &Metadata) -> Result<Self> {
            ensure!(m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() }
                && m.mode() & 0o022 == 0 && m.ino() != 0, "unsafe artifact file identity");
            Ok(Self { dev: m.dev(), ino: m.ino(), size: m.len(), mtime: m.mtime(),
                mtime_ns: m.mtime_nsec(), ctime: m.ctime(), ctime_ns: m.ctime_nsec() })
        }
    }

    fn ordinary_directory(f: &File, dev: Option<u64>) -> Result<u64> {
        let m = f.metadata()?;
        ensure!(m.is_dir() && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o022 == 0 && dev.is_none_or(|d| d == m.dev()),
            "unsafe artifact directory or mounted volume");
        Ok(m.dev())
    }

    fn open_dir(path: &Path) -> Result<File> {
        let f = OpenOptions::new().read(true).custom_flags(
            libc::O_NOFOLLOW | libc::O_DIRECTORY | libc::O_CLOEXEC).open(path)?;
        ordinary_directory(&f, None)?;
        Ok(f)
    }

    fn same_current_dir(f: &File, path: &Path) -> Result<()> {
        let a = f.metadata()?;
        let b = open_dir(path)?.metadata()?;
        ensure!(a.dev() == b.dev() && a.ino() == b.ino(), "review directory replaced");
        Ok(())
    }

    fn open_at(dir: &File, name: &str, flags: libc::c_int, mode: libc::mode_t) -> Result<File> {
        let name = CString::new(name)?;
        // Safety: arguments are valid and a nonnegative fd is transferred to File exactly once.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, mode) };
        if fd < 0 { return Err(std::io::Error::last_os_error().into()); }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn open_selected(root: &File, path: &str) -> Result<File> {
        let parts = components(path)?;
        let dev = ordinary_directory(root, None)?;
        let mut dir = root.try_clone()?;
        for part in &parts[..parts.len()-1] {
            dir = open_at(&dir, part, libc::O_RDONLY | libc::O_NOFOLLOW
                | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)?;
            ordinary_directory(&dir, Some(dev))?;
        }
        // Nonblocking prevents an unexpected FIFO from hanging the owner.
        let f = open_at(&dir, parts[parts.len()-1], libc::O_RDONLY | libc::O_NOFOLLOW
            | libc::O_CLOEXEC | libc::O_NONBLOCK, 0)?;
        let identity = FileIdentity::from_metadata(&f.metadata()?)?;
        ensure!(identity.dev == dev, "artifact crosses a mounted volume");
        Ok(f)
    }

    fn file_hash(root: &File, path: &str, remaining: u64) -> Result<(FileIdentity, String)> {
        let f = open_selected(root, path)?;
        let identity = FileIdentity::from_metadata(&f.metadata()?)?;
        let bound = FILE_LIMIT.min(remaining);
        ensure!(identity.size <= bound, "artifact byte budget exceeded");
        let mut reader = (&f).take(bound + 1);
        let mut sha = Sha256::new();
        let mut buffer = [0u8; 65536];
        let mut len = 0u64;
        loop {
            let n = reader.read(&mut buffer)?;
            if n == 0 { break; }
            len += n as u64;
            ensure!(len <= bound, "artifact byte budget exceeded");
            sha.update(&buffer[..n]);
        }
        ensure!(len == identity.size && FileIdentity::from_metadata(&f.metadata()?)? == identity
            && FileIdentity::from_metadata(&open_selected(root, path)?.metadata()?)? == identity,
            "selected artifact changed while reading");
        Ok((identity, format!("{:x}", sha.finalize())))
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LocalArtifact {
        id: String,
        relative_path: String,
        role: ArtifactRole,
        sha256: String,
        identity: FileIdentity,
    }
    impl LocalArtifact {
        fn evidence(&self) -> ArtifactEvidence {
            ArtifactEvidence { id: self.id.clone(), role: self.role.clone(),
                sha256: self.sha256.clone(), bytes: self.identity.size }
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LocalReceipt {
        schema: u32,
        receipt_id: String,
        workspace_id: String,
        profile_id: String,
        profile_revision: u64,
        executable_sha256: String,
        method: String,
        status: String,
        artifacts: Vec<LocalArtifact>,
    }

    fn check_binding(lease: &ManagedLease, launch: &AgentLaunchReview, receipt: &LocalReceipt) -> Result<()> {
        lease.verify(launch)?;
        ensure!(receipt.schema == 1 && receipt.workspace_id == lease.id()
            && receipt.profile_id == launch.profile().id
            && receipt.profile_revision == launch.profile().revision
            && receipt.executable_sha256 == launch.sha256(),
            "verification review belongs to another workspace or profile");
        Ok(())
    }

    // Receipts on disk are untrusted even when their bytes match a selected
    // digest. Check all bounds, identity fields and paths before opening any
    // receipt-derived artifact. Semantic file identity and byte equality are
    // then checked against the live held workspace by `recheck`.
    fn validate_receipt(receipt: &LocalReceipt, selected_id: &str) -> Result<()> {
        ensure!(receipt.schema == 1 && receipt.receipt_id == selected_id
            && receipt.status == "owner_reviewed_artifact_hashes",
            "invalid verification receipt schema, ID or status");
        valid_uuid(&receipt.receipt_id)?;
        ensure!(!receipt.method.trim().is_empty() && receipt.method.len() <= 4096
            && !receipt.method.chars().any(char::is_control), "invalid bounded method description");
        ensure!((2..=ARTIFACT_LIMIT).contains(&receipt.artifacts.len())
            && receipt.artifacts.iter().any(|a| a.role == ArtifactRole::Input)
            && receipt.artifacts.iter().any(|a| a.role == ArtifactRole::Output),
            "invalid verification artifact count or roles");
        let mut ids = BTreeSet::new();
        let mut paths = BTreeSet::new();
        let mut identities = BTreeSet::new();
        let mut remaining = TOTAL_LIMIT;
        for a in &receipt.artifacts {
            valid_uuid(&a.id)?;
            components(&a.relative_path)?;
            valid_digest(&a.sha256)?;
            ensure!(ids.insert(&a.id) && paths.insert(&a.relative_path)
                && identities.insert((a.identity.dev, a.identity.ino)),
                "duplicate verification artifact ID, path or identity");
            ensure!(a.identity.ino != 0 && a.identity.size <= FILE_LIMIT.min(remaining)
                && (0..1_000_000_000).contains(&a.identity.mtime_ns)
                && (0..1_000_000_000).contains(&a.identity.ctime_ns),
                "invalid verification artifact identity or byte budget");
            remaining -= a.identity.size;
        }
        Ok(())
    }

    fn recheck(root: &File, records: &[LocalArtifact]) -> Result<()> {
        let mut remaining = TOTAL_LIMIT;
        for a in records {
            let (identity, sha) = file_hash(root, &a.relative_path, remaining)?;
            ensure!(identity == a.identity && sha == a.sha256,
                "reviewed artifact changed or was replaced");
            remaining -= identity.size;
        }
        Ok(())
    }

    fn summary(receipt: &LocalReceipt, status: &'static str) -> VerificationSummary {
        VerificationSummary { receipt_id: receipt.receipt_id.clone(),
            status, artifacts: receipt.artifacts.iter().map(LocalArtifact::evidence).collect() }
    }

    /// The local UI may show exact selected paths and inert method alongside
    /// the path-free hash preview. A preview writes nothing and grants no
    /// external process capability.
    pub struct VerificationReview {
        receipt: LocalReceipt,
        deadline: Instant,
        revoked: bool,
    }
    impl VerificationReview {
        pub fn prepare(lease: &ManagedLease, launch: &AgentLaunchReview,
            selected: Vec<ArtifactSelection>, method: String) -> Result<Self> {
            lease.verify(launch)?;
            ensure!(!method.trim().is_empty() && method.len() <= 4096
                && !method.chars().any(char::is_control), "invalid bounded method description");
            ensure!((2..=ARTIFACT_LIMIT).contains(&selected.len())
                && selected.iter().any(|a| a.role == ArtifactRole::Input)
                && selected.iter().any(|a| a.role == ArtifactRole::Output),
                "select at least one input and one output artifact");
            let root = open_dir(lease.path())?;
            let mut remaining = TOTAL_LIMIT;
            let mut seen = BTreeSet::new();
            let mut files = BTreeSet::new();
            let mut artifacts = Vec::with_capacity(selected.len());
            for s in selected {
                ensure!(seen.insert(s.relative_path.clone()), "duplicate selected path");
                let (identity, sha256) = file_hash(&root, &s.relative_path, remaining)?;
                ensure!(files.insert((identity.dev, identity.ino)), "duplicate selected file");
                remaining -= identity.size;
                artifacts.push(LocalArtifact { id: uuid::Uuid::new_v4().to_string(),
                    relative_path: s.relative_path, role: s.role, sha256, identity });
            }
            recheck(&root, &artifacts)?;
            same_current_dir(&root, lease.path())?;
            lease.verify(launch)?;
            Ok(Self { receipt: LocalReceipt { schema: 1, receipt_id: uuid::Uuid::new_v4().to_string(),
                workspace_id: lease.id(), profile_id: launch.profile().id.clone(),
                profile_revision: launch.profile().revision, executable_sha256: launch.sha256().into(),
                method, status: "owner_reviewed_artifact_hashes".into(), artifacts },
                deadline: Instant::now() + REVIEW_LIFETIME, revoked: false })
        }
        pub fn method_for_local_review(&self) -> &str { &self.receipt.method }
        pub fn local_paths(&self) -> impl Iterator<Item = (&str, ArtifactEvidence)> {
            self.receipt.artifacts.iter().map(|a| (a.relative_path.as_str(), a.evidence()))
        }
        /// No "reviewed" status is emitted before owner approval.
        pub fn preview_evidence(&self) -> Vec<ArtifactEvidence> {
            self.receipt.artifacts.iter().map(LocalArtifact::evidence).collect()
        }
        pub fn revoke(&mut self) { self.revoked = true; }

        /// Exact explicit native approval; consumes the review. No execution.
        pub fn approve(self, lease: &ManagedLease, launch: &AgentLaunchReview,
            explicitly_approved: bool) -> Result<CommittedVerification> {
            self.approve_with_gate(lease, launch, explicitly_approved, |commit| commit())
        }
        // Only the owner session worker may supply a gate. It linearizes
        // its current session/cancellation check with receipt publication.
        pub(crate) fn approve_with_gate(self, lease: &ManagedLease, launch: &AgentLaunchReview,
            explicitly_approved: bool, gate: impl FnOnce(&mut dyn FnMut() -> Result<()>) -> Result<()>) -> Result<CommittedVerification> {
            ensure!(explicitly_approved && !self.revoked && Instant::now() < self.deadline,
                "current explicit verification approval required");
            check_binding(lease, launch, &self.receipt)?;
            let root = open_dir(lease.path())?;
            recheck(&root, &self.receipt.artifacts)?;
            same_current_dir(&root, lease.path())?;
            check_binding(lease, launch, &self.receipt)?;
            let parent = lease.path().parent().context("managed registration directory absent")?;
            let dir = open_dir(parent)?;
            let name = receipt_name(&self.receipt.receipt_id)?;
            let bytes = serde_json::to_vec(&self.receipt)?;
            ensure!(bytes.len() as u64 <= RECEIPT_LIMIT, "verification receipt too large");
            let digest = sha(&bytes);
            // One final owner review/identity check before committing. There
            // is no OS-level sandbox; a same-user actor can always alter later
            // files. Reverification detects drift and explicitly fails closed.
            ensure!(Instant::now() < self.deadline, "verification approval expired");
            same_current_dir(&dir, parent)?;
            check_binding(lease, launch, &self.receipt)?;
            gate(&mut || persist_noclobber(&dir, &name, &bytes))?;
            same_current_dir(&dir, parent)?;
            let (stored, receipt_identity) = read_receipt(&dir, &name, &digest)?;
            ensure!(stored == self.receipt, "verification receipt differs after commit");
            let mut committed = CommittedVerification { record: ReceiptSnapshot {
                receipt: self.receipt, digest, receipt_identity }, revoked: false };
            committed.reverify(lease, launch)?;
            Ok(committed)
        }
    }

    fn sha(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }
    fn valid_uuid(id: &str) -> Result<()> {
        ensure!(id.len() == 36, "invalid verification ID length");
        let parsed = uuid::Uuid::parse_str(id)?;
        ensure!(parsed.to_string() == id && parsed.get_version_num() == 4
            && parsed.get_variant() == uuid::Variant::RFC4122, "invalid verification ID");
        Ok(())
    }
    fn valid_digest(digest: &str) -> Result<()> {
        ensure!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit()
            || (b'a'..=b'f').contains(&b)), "invalid verification SHA-256");
        Ok(())
    }
    fn receipt_name(id: &str) -> Result<String> {
        valid_uuid(id)?;
        Ok(format!("verification-{id}.json"))
    }

    fn persist_noclobber(dir: &File, name: &str, bytes: &[u8]) -> Result<()> {
        let temp = format!(".verification-pending-{}", uuid::Uuid::new_v4());
        let tmp = CString::new(temp.as_str())?;
        let target = CString::new(name)?;
        let f = open_at(dir, &temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL
            | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o600)?;
        let commit = (|| -> Result<()> {
            let mut f = f;
            f.write_all(bytes)?;
            f.sync_all()?;
            // linkat is atomic and never replaces an existing destination.
            // Only our unique temporary file and destination are referenced.
            ensure!(unsafe { libc::linkat(dir.as_raw_fd(), tmp.as_ptr(),
                dir.as_raw_fd(), target.as_ptr(), 0) } == 0,
                "verification receipt already exists or cannot commit");
            Ok(())
        })();
        let removed = unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        // Even after a post-commit error there is no destructive rollback of
        // a possibly committed receipt. The caller receives no trusted token.
        commit?;
        ensure!(removed == 0, "verification temporary cleanup failed");
        dir.sync_all()?;
        Ok(())
    }

    fn receipt_file(dir: &File, name: &str) -> Result<(File, FileIdentity)> {
        let f = open_at(dir, name, libc::O_RDONLY | libc::O_NOFOLLOW
            | libc::O_CLOEXEC | libc::O_NONBLOCK, 0)?;
        let m = f.metadata()?;
        let identity = FileIdentity::from_metadata(&m)?;
        ensure!(identity.dev == ordinary_directory(dir, None)?
            && m.mode() & 0o7777 == 0o600 && m.len() <= RECEIPT_LIMIT,
            "invalid local verification receipt");
        Ok((f, identity))
    }

    /// The expected digest constrains only the locally selected bytes. It does
    /// not authenticate the file author, owner approval, or method statements.
    fn read_receipt(dir: &File, name: &str, digest: &str) -> Result<(LocalReceipt, FileIdentity)> {
        valid_digest(digest)?;
        let (f, identity) = receipt_file(dir, name)?;
        let mut bytes = Vec::new();
        (&f).take(RECEIPT_LIMIT + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 == identity.size && sha(&bytes) == digest
            && FileIdentity::from_metadata(&f.metadata()?)? == identity
            && receipt_file(dir, name)?.1 == identity,
            "verification receipt changed or digest differs");
        let stored = serde_json::from_slice(&bytes)?;
        Ok((stored, identity))
    }

    struct ReceiptSnapshot {
        receipt: LocalReceipt,
        digest: String,
        receipt_identity: FileIdentity,
    }
    impl ReceiptSnapshot {
        fn reverify(&self, lease: &ManagedLease, launch: &AgentLaunchReview) -> Result<()> {
            check_binding(lease, launch, &self.receipt)?;
            let dir_path = lease.path().parent().context("managed registration directory absent")?;
            let dir = open_dir(dir_path)?;
            let name = receipt_name(&self.receipt.receipt_id)?;
            let (stored, identity) = read_receipt(&dir, &name, &self.digest)?;
            ensure!(identity == self.receipt_identity && stored == self.receipt,
                "local receipt was replaced or edited");
            validate_receipt(&stored, &self.receipt.receipt_id)?;
            let root = open_dir(lease.path())?;
            recheck(&root, &self.receipt.artifacts)?;
            same_current_dir(&root, lease.path())?;
            same_current_dir(&dir, dir_path)?;
            check_binding(lease, launch, &self.receipt)?;
            ensure!(receipt_file(&dir, &name)?.1 == identity, "local receipt changed during recheck");
            Ok(())
        }
    }

    /// App-owned opaque witness for an original commit. No deserializer and
    /// no reopen constructor: the fresh review below produces a DISTINCT
    /// witness rather than resurrecting historic approval from persisted data.
    pub struct CommittedVerification {
        record: ReceiptSnapshot,
        revoked: bool,
    }
    impl CommittedVerification {
        pub fn receipt_id(&self) -> &str { &self.record.receipt.receipt_id }
        pub fn receipt_sha256(&self) -> &str { &self.record.digest }
        /// Disable further summary releases while retaining the durable receipt.
        pub fn revoke(&mut self) { self.revoked = true; }
        /// Reverify before releasing even the path-free summary. A stale or
        /// modified receipt never produces a current verified summary.
        pub fn public_summary(&mut self, lease: &ManagedLease, launch: &AgentLaunchReview)
            -> Result<VerificationSummary> {
            self.reverify(lease, launch)?;
            Ok(summary(&self.record.receipt, "owner_reviewed_artifact_hashes"))
        }
        pub fn reverify(&mut self, lease: &ManagedLease, launch: &AgentLaunchReview) -> Result<()> {
            ensure!(!self.revoked, "verification witness revoked");
            self.record.reverify(lease, launch)
        }
    }

    /// Exact locally selected durable receipt reference. Not deserializable,
    /// not part of any Agent tool API. A caller must choose this locally, not
    /// trust a reference supplied by an external Agent. A selected digest
    /// checks integrity only; it cannot prove the historic review occurred.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ReceiptSelection {
        receipt_id: String,
        expected_sha256: String,
    }
    impl ReceiptSelection {
        pub fn new(receipt_id: String, expected_sha256: String) -> Result<Self> {
            valid_uuid(&receipt_id)?;
            valid_digest(&expected_sha256)?;
            Ok(Self { receipt_id, expected_sha256 })
        }
        pub fn receipt_id(&self) -> &str { &self.receipt_id }
        pub fn expected_sha256(&self) -> &str { &self.expected_sha256 }
    }

    /// Read-only reopen for a fresh *local* owner review. The held managed
    /// lease and exact launch must already have been approved. Every receipt
    /// field is untrusted until checked against the selected ID, bounded digest,
    /// current lease, and exact selected file identities/hashes. No original
    /// authority, process capability, or public verification status is issued.
    pub struct VerificationReopenReview {
        record: ReceiptSnapshot,
        deadline: Instant,
        revoked: bool,
    }
    impl VerificationReopenReview {
        pub fn prepare(lease: &ManagedLease, launch: &AgentLaunchReview,
            selected: ReceiptSelection) -> Result<Self> {
            lease.verify(launch)?;
            let dir_path = lease.path().parent().context("managed registration directory absent")?;
            let dir = open_dir(dir_path)?;
            let name = receipt_name(&selected.receipt_id)?;
            let (receipt, receipt_identity) = read_receipt(&dir, &name, &selected.expected_sha256)?;
            validate_receipt(&receipt, &selected.receipt_id)?;
            check_binding(lease, launch, &receipt)?;
            same_current_dir(&dir, dir_path)?;
            let record = ReceiptSnapshot { receipt, digest: selected.expected_sha256, receipt_identity };
            record.reverify(lease, launch)?;
            Ok(Self { record, deadline: Instant::now() + REVIEW_LIFETIME, revoked: false })
        }
        pub fn receipt_id(&self) -> &str { &self.record.receipt.receipt_id }
        pub fn receipt_sha256(&self) -> &str { &self.record.digest }
        /// The local UI must render this as inert historical text, not a
        /// command or a verified scientific method.
        pub fn method_for_local_review(&self) -> &str { &self.record.receipt.method }
        pub fn local_paths(&self) -> impl Iterator<Item = (&str, ArtifactEvidence)> {
            self.record.receipt.artifacts.iter().map(|a| (a.relative_path.as_str(), a.evidence()))
        }
        pub fn preview_evidence(&self) -> Vec<ArtifactEvidence> {
            self.record.receipt.artifacts.iter().map(LocalArtifact::evidence).collect()
        }
        pub fn revoke(&mut self) { self.revoked = true; }

        /// A fresh, exact approval is required; a receipt's stored status and
        /// a matching digest never satisfy this. No bytes are written, even
        /// on success. The resulting witness cannot claim historical approval.
        pub fn approve(self, lease: &ManagedLease, launch: &AgentLaunchReview,
            explicitly_approved: bool) -> Result<ReverifiedVerification> {
            ensure!(explicitly_approved && !self.revoked && Instant::now() < self.deadline,
                "current explicit verification reapproval required");
            self.record.reverify(lease, launch)?;
            ensure!(Instant::now() < self.deadline, "verification reapproval expired");
            Ok(ReverifiedVerification { record: self.record, revoked: false })
        }
    }

    /// Opaque, separately labeled *current* re-verification witness. The
    /// historical receipt stays unchanged. It is proof of matching bytes at
    /// the fresh review only, NOT old authorization, execution, or correctness.
    pub struct ReverifiedVerification {
        record: ReceiptSnapshot,
        revoked: bool,
    }
    impl ReverifiedVerification {
        pub fn receipt_id(&self) -> &str { &self.record.receipt.receipt_id }
        pub fn receipt_sha256(&self) -> &str { &self.record.digest }
        pub fn revoke(&mut self) { self.revoked = true; }
        pub fn public_summary(&mut self, lease: &ManagedLease, launch: &AgentLaunchReview)
            -> Result<VerificationSummary> {
            self.reverify(lease, launch)?;
            Ok(summary(&self.record.receipt, "owner_reverified_artifact_hashes"))
        }
        pub fn reverify(&mut self, lease: &ManagedLease, launch: &AgentLaunchReview) -> Result<()> {
            ensure!(!self.revoked, "reverification witness revoked");
            self.record.reverify(lease, launch)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::{agent_profiles::AgentProfile, managed_workspace::WorkspacePreview};
        use std::{fs, os::unix::fs::{DirBuilderExt, symlink}, path::PathBuf};
        struct Fixture {
            _temp: tempfile::TempDir, root: PathBuf, library: PathBuf, review: AgentLaunchReview,
        }
        impl Fixture {
            fn new() -> Result<Self> {
                let temp = tempfile::Builder::new().prefix(".verification-test-")
                    .tempdir_in(std::env::current_dir()?.canonicalize()?)?;
                let root = temp.path().join("managed");
                let library = temp.path().join("library");
                fs::DirBuilder::new().mode(0o700).create(&root)?;
                fs::DirBuilder::new().mode(0o700).create(&library)?;
                let review = AgentProfile::new("test".into(), std::env::current_exe()?)?.review()?;
                Ok(Self { _temp: temp, root, library, review })
            }
            fn lease(&self) -> Result<ManagedLease> {
                let l = WorkspacePreview::new(&self.root, &self.library, self.review.clone())?
                    .approve(true)?;
                fs::write(l.path().join("source.txt"), b"owned source")?;
                fs::write(l.path().join("result.txt"), b"owned result")?;
                Ok(l)
            }
            fn prepare(&self, l: &ManagedLease) -> Result<VerificationReview> {
                VerificationReview::prepare(l, &self.review,
                    vec![ArtifactSelection::new("source.txt".into(), ArtifactRole::Input)?,
                        ArtifactSelection::new("result.txt".into(), ArtifactRole::Output)?],
                    "inert descriptive method; no command execution".into())
            }
        }
        fn receipt_path(l: &ManagedLease, id: &str) -> Result<PathBuf> {
            Ok(l.path().parent().unwrap().join(receipt_name(id)?))
        }
        #[test]
        fn exact_hashes_persist_and_summary_excludes_paths_or_method() -> Result<()> {
            let f = Fixture::new()?; let l = f.lease()?;
            let preview = f.prepare(&l)?;
            assert_eq!(preview.preview_evidence()[0].sha256, sha(b"owned source"));
            assert_eq!(preview.preview_evidence()[1].sha256, sha(b"owned result"));
            let mut receipt = preview.approve(&l, &f.review, true)?;
            let bytes = fs::read(receipt_path(&l, receipt.receipt_id())?)?;
            assert_eq!(sha(&bytes), receipt.receipt_sha256());
            let model = serde_json::to_string(&receipt.public_summary(&l, &f.review)?)?;
            assert!(model.contains("owner_reviewed_artifact_hashes"));
            assert!(!model.contains("source.txt") && !model.contains("result.txt")
                && !model.contains("descriptive") && !model.contains(&l.path().display().to_string()));
            // Changes after commit invalidate any current public summary.
            fs::write(l.path().join("result.txt"), b"altered result")?;
            assert!(receipt.public_summary(&l, &f.review).is_err());
            assert_eq!(fs::read(receipt_path(&l, receipt.receipt_id())?)?, bytes);
            Ok(())
        }
        #[test]
        fn deny_revoke_stale_scope_and_duplicate_selection() -> Result<()> {
            let f = Fixture::new()?; let l = f.lease()?;
            let directory = l.path().parent().unwrap();
            let before = fs::read_dir(directory)?.count();
            assert!(f.prepare(&l)?.approve(&l, &f.review, false).is_err());
            let mut p = f.prepare(&l)?; p.revoke();
            assert!(p.approve(&l, &f.review, true).is_err());
            let p = f.prepare(&l)?;
            fs::write(l.path().join("source.txt"), b"changed")?;
            assert!(p.approve(&l, &f.review, true).is_err());
            let p = f.prepare(&l)?; let other = f.lease()?;
            assert!(p.approve(&other, &f.review, true).is_err());
            assert_eq!(fs::read_dir(directory)?.count(), before);
            let s = vec![ArtifactSelection::new("source.txt".into(), ArtifactRole::Input)?,
                ArtifactSelection::new("source.txt".into(), ArtifactRole::Output)?];
            assert!(VerificationReview::prepare(&l, &f.review, s, "method".into()).is_err());
            Ok(())
        }
        #[test]
        fn refuses_traversal_symlink_hardlink_and_file_budget() -> Result<()> {
            for p in ["../other", "/tmp/other", "a//b", "a/./b", "C:\\other", "a\\b"] {
                assert!(ArtifactSelection::new(p.into(), ArtifactRole::Input).is_err());
            }
            let f = Fixture::new()?; let l = f.lease()?;
            let root = open_dir(l.path())?;
            fs::write(f._temp.path().join("outside"), b"outside")?;
            symlink(f._temp.path().join("outside"), l.path().join("link"))?;
            assert!(file_hash(&root, "link", TOTAL_LIMIT).is_err());
            symlink(f._temp.path(), l.path().join("dir-link"))?;
            assert!(file_hash(&root, "dir-link/outside", TOTAL_LIMIT).is_err());
            fs::hard_link(l.path().join("source.txt"), l.path().join("hard"))?;
            assert!(file_hash(&root, "source.txt", TOTAL_LIMIT).is_err());
            let huge = File::create(l.path().join("huge"))?; huge.set_len(FILE_LIMIT + 1)?;
            assert!(file_hash(&root, "huge", TOTAL_LIMIT).is_err());
            Ok(())
        }
        #[test]
        fn receipt_no_clobber_and_tamper_cannot_release_summary() -> Result<()> {
            let f = Fixture::new()?; let l = f.lease()?;
            let mut receipt = f.prepare(&l)?.approve(&l, &f.review, true)?;
            let path = receipt_path(&l, receipt.receipt_id())?;
            let bytes = fs::read(&path)?;
            let parent = open_dir(path.parent().unwrap())?;
            assert!(persist_noclobber(&parent, path.file_name().unwrap().to_str().unwrap(), b"forged").is_err());
            assert_eq!(fs::read(&path)?, bytes);
            fs::write(&path, b"{\"forged\":true}")?;
            assert!(receipt.public_summary(&l, &f.review).is_err());
            // Restoring bytes cannot restore the original reviewed file identity.
            fs::write(&path, bytes)?;
            assert!(receipt.public_summary(&l, &f.review).is_err());
            let mut new = f.prepare(&l)?.approve(&l, &f.review, true)?;
            let retained = receipt_path(&l, new.receipt_id())?;
            new.revoke();
            assert!(new.public_summary(&l, &f.review).is_err());
            assert!(retained.exists());
            Ok(())
        }

        fn selection(witness: &CommittedVerification) -> Result<ReceiptSelection> {
            ReceiptSelection::new(witness.receipt_id().to_owned(), witness.receipt_sha256().to_owned())
        }
        #[test]
        fn fresh_reopen_after_release_needs_approval_and_never_rewrites_receipt() -> Result<()> {
            let f = Fixture::new()?;
            let old_lease = f.lease()?;
            let mut original = f.prepare(&old_lease)?.approve(&old_lease, &f.review, true)?;
            let selected = selection(&original)?;
            let path = receipt_path(&old_lease, original.receipt_id())?;
            let original_bytes = fs::read(&path)?;
            let original_identity = FileIdentity::from_metadata(&fs::metadata(&path)?)?;
            assert_eq!(original.public_summary(&old_lease, &f.review)?.status, "owner_reviewed_artifact_hashes");
            original.revoke(); // Losing/revoking the old witness never restores old approval.
            drop(original);
            let workspace = old_lease.id();
            drop(old_lease);
            let lease = ManagedLease::reopen(&f.root, &f.library, &workspace, &f.review, true)?;
            let preview = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            assert_eq!(preview.receipt_id(), selected.receipt_id());
            assert_eq!(preview.receipt_sha256(), selected.expected_sha256());
            assert_eq!(preview.preview_evidence()[0].sha256, sha(b"owned source"));
            assert_eq!(preview.local_paths().map(|(p, _)| p).collect::<Vec<_>>(), vec!["source.txt", "result.txt"]);
            assert!(preview.method_for_local_review().contains("inert"));
            assert!(preview.approve(&lease, &f.review, false).is_err());
            let mut revoked = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            revoked.revoke();
            assert!(revoked.approve(&lease, &f.review, true).is_err());
            let mut expired = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            expired.deadline = Instant::now();
            assert!(expired.approve(&lease, &f.review, true).is_err());
            let mut current = VerificationReopenReview::prepare(&lease, &f.review, selected)?
                .approve(&lease, &f.review, true)?;
            let report = current.public_summary(&lease, &f.review)?;
            assert_eq!(report.status, "owner_reverified_artifact_hashes");
            assert_eq!(report.receipt_id, current.receipt_id());
            assert_eq!(current.receipt_sha256(), sha(&original_bytes));
            let serialized = serde_json::to_string(&report)?;
            assert!(!serialized.contains("owner_reviewed_artifact_hashes")
                && !serialized.contains("source.txt") && !serialized.contains("result.txt")
                && !serialized.contains("inert") && !serialized.contains(&lease.path().display().to_string()));
            assert_eq!(fs::read(&path)?, original_bytes);
            assert_eq!(FileIdentity::from_metadata(&fs::metadata(&path)?)?, original_identity);
            current.revoke();
            assert!(current.public_summary(&lease, &f.review).is_err());
            assert_eq!(fs::read(&path)?, original_bytes);
            Ok(())
        }

        #[test]
        fn reopen_rejects_wrong_digest_and_forged_receipt_even_with_matching_digest() -> Result<()> {
            let f = Fixture::new()?;
            let lease = f.lease()?;
            let original = f.prepare(&lease)?.approve(&lease, &f.review, true)?;
            let selected = selection(&original)?;
            let path = receipt_path(&lease, original.receipt_id())?;
            let original_bytes = fs::read(&path)?;
            assert!(ReceiptSelection::new("../other".into(), selected.expected_sha256().into()).is_err());
            assert!(ReceiptSelection::new(selected.receipt_id().into(), "A".repeat(64)).is_err());
            assert!(ReceiptSelection::new(selected.receipt_id().into(), "a".repeat(65)).is_err());
            let mismatch = ReceiptSelection::new(selected.receipt_id().into(), "0".repeat(64))?;
            assert!(VerificationReopenReview::prepare(&lease, &f.review, mismatch).is_err());

            // The matching digest of a mutated receipt is deliberately supplied
            // in each case: failure must be from the actual schema validation.
            let value: serde_json::Value = serde_json::from_slice(&original_bytes)?;
            let mut variants = Vec::new();
            for (key, bad) in [
                ("schema", serde_json::json!(2)),
                ("receipt_id", serde_json::json!(uuid::Uuid::new_v4().to_string())),
                ("status", serde_json::json!("owner_reverified_artifact_hashes")),
                ("method", serde_json::json!("forged\ncontrol")),
                ("workspace_id", serde_json::json!(uuid::Uuid::new_v4().to_string())),
                ("profile_revision", serde_json::json!(f.review.profile().revision + 1)),
                ("executable_sha256", serde_json::json!("0".repeat(64))),
                ("unknown", serde_json::json!(true)),
            ] {
                let mut bad_value = value.clone();
                bad_value[key] = bad;
                variants.push(bad_value);
            }
            for (key, bad) in [
                ("relative_path", serde_json::json!("../verification-other.json")),
                ("relative_path", serde_json::json!("/etc/passwd")),
                ("sha256", serde_json::json!("invalid")),
                ("id", value["artifacts"][1]["id"].clone()),
                ("role", serde_json::json!("output")),
            ] {
                let mut bad_value = value.clone();
                bad_value["artifacts"][0][key] = bad;
                variants.push(bad_value);
            }
            let mut duplicate_path = value.clone();
            duplicate_path["artifacts"][0]["relative_path"] = value["artifacts"][1]["relative_path"].clone();
            variants.push(duplicate_path);
            let mut oversized = value.clone();
            oversized["artifacts"][0]["identity"]["size"] = serde_json::json!(FILE_LIMIT + 1);
            variants.push(oversized);
            for variant in variants {
                let bytes = serde_json::to_vec(&variant)?;
                fs::write(&path, &bytes)?;
                let forged = ReceiptSelection::new(selected.receipt_id().into(), sha(&bytes))?;
                assert!(VerificationReopenReview::prepare(&lease, &f.review, forged).is_err(),
                    "forged receipt accepted despite matching selected digest: {variant}");
                assert_eq!(fs::read(&path)?, bytes);
            }
            fs::write(&path, &original_bytes)?;
            // Fresh review of the exact bytes is possible, but an historic
            // witness tied to the old receipt file identity remains invalid.
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected).is_ok());
            Ok(())
        }

        #[test]
        fn reopen_refuses_receipt_links_replacement_and_wrong_lease_or_profile() -> Result<()> {
            let f = Fixture::new()?;
            let lease = f.lease()?;
            let original = f.prepare(&lease)?.approve(&lease, &f.review, true)?;
            let selected = selection(&original)?;
            let path = receipt_path(&lease, original.receipt_id())?;
            let prior = path.with_extension("retained");
            let original_bytes = fs::read(&path)?;
            let other_lease = f.lease()?;
            let wrong_review = AgentProfile::new("another".into(), std::env::current_exe()?)?.review()?;
            assert!(VerificationReopenReview::prepare(&lease, &wrong_review, selected.clone()).is_err());
            // Identical bytes under another registration directory do not
            // transfer the receipt's workspace or profile binding.
            let other_dir = open_dir(other_lease.path().parent().unwrap())?;
            persist_noclobber(&other_dir, &receipt_name(selected.receipt_id())?, &original_bytes)?;
            assert!(VerificationReopenReview::prepare(&other_lease, &f.review, selected.clone()).is_err());
            fs::rename(&path, &prior)?;
            symlink(&prior, &path)?;
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected.clone()).is_err());
            fs::remove_file(&path)?;
            fs::hard_link(&prior, &path)?;
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected.clone()).is_err());
            fs::remove_file(&path)?;
            fs::rename(&prior, &path)?;

            let preview = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            assert!(preview.approve(&other_lease, &f.review, true).is_err());
            let preview = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            // Same bytes, different inode: approval must target the exact
            // previewed receipt, not a replacement with an equal digest.
            fs::rename(&path, &prior)?;
            persist_noclobber(&open_dir(path.parent().unwrap())?, &receipt_name(selected.receipt_id())?, &original_bytes)?;
            assert!(preview.approve(&lease, &f.review, true).is_err());
            assert_eq!(fs::read(&path)?, original_bytes);
            Ok(())
        }

        #[test]
        fn reopen_checks_artifact_links_changes_before_and_after_approval() -> Result<()> {
            let f = Fixture::new()?;
            let lease = f.lease()?;
            let original = f.prepare(&lease)?.approve(&lease, &f.review, true)?;
            let selected = selection(&original)?;
            let path = receipt_path(&lease, selected.receipt_id())?;
            let bytes = fs::read(&path)?;

            let preview = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?;
            fs::write(lease.path().join("result.txt"), b"changed output")?;
            assert!(preview.approve(&lease, &f.review, true).is_err());
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected).is_err());
            assert_eq!(fs::read(&path)?, bytes);

            let original = f.prepare(&lease)?.approve(&lease, &f.review, true)?;
            let selected = selection(&original)?;
            let path = receipt_path(&lease, selected.receipt_id())?;
            let bytes = fs::read(&path)?;
            let mut current = VerificationReopenReview::prepare(&lease, &f.review, selected.clone())?
                .approve(&lease, &f.review, true)?;
            let input = lease.path().join("source.txt");
            let backup = lease.path().join("backup.txt");
            fs::rename(&input, &backup)?;
            symlink(&backup, &input)?;
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected.clone()).is_err());
            assert!(current.public_summary(&lease, &f.review).is_err());
            fs::remove_file(&input)?;
            fs::hard_link(&backup, &input)?;
            assert!(VerificationReopenReview::prepare(&lease, &f.review, selected).is_err());
            assert!(current.public_summary(&lease, &f.review).is_err());
            assert_eq!(fs::read(&path)?, bytes);
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
pub use native::{ArtifactSelection, VerificationReview, CommittedVerification,
    ReceiptSelection, VerificationReopenReview, ReverifiedVerification};
