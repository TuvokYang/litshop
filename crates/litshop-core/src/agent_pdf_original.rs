//! Owner-local, bounded full-original PDF proof and staging. The only source
//! selector is a current exact scoped unit/attachment identity. No path from
//! an Agent is accepted, and no path or original bytes are a wire response.
use super::*;

pub const MAX_AGENT_PDF_ORIGINAL: u64 = 256 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
#[derive(Clone, Debug, PartialEq)]
pub struct AgentPdfOriginalProof {
    pub manifest: UnitManifest,
    pub fingerprint: String,
    pub correction: Option<(String, u64, String)>,
    source_file_identity: String,
}
/// Owner-only private staging handle. Dropping it deletes its one bounded
/// temporary original; never persist or send this path to an Agent.
pub struct AgentPdfOriginalStage {
    file: File,
    _dir: tempfile::TempDir,
    path: PathBuf,
    file_identity: String,
    source_sha: String,
    size: u64,
    pub proof: AgentPdfOriginalProof,
}
impl AgentPdfOriginalStage {
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Re-prove the exact staged bytes and ordinary file identity after the
    /// native parser returns. Do not rely solely on length or timestamps.
    pub fn check(&self, current: &dyn Fn() -> bool) -> Result<()> {
        ensure!(current(), "PDF staging authority revoked");
        checked_dir(self._dir.path())?;
        ensure!(
            checked_file(self._dir.path(), "source.pdf")? == self.path,
            "PDF staging path changed"
        );
        let before = fs::symlink_metadata(&self.path)?;
        reject_reparse(&before)?;
        let mut read = File::open(&self.path)?;
        let actual = read.metadata()?;
        reject_reparse(&actual)?;
        ensure!(
            before.len() == self.size
                && actual.len() == self.size
                && index::stat_identity_metadata(&self.path, &before, false)? == self.file_identity
                && index::stat_identity_metadata(&self.path, &actual, false)? == self.file_identity
                && index::stat_identity_metadata(&self.path, &self.file.metadata()?, false)?
                    == self.file_identity,
            "PDF staging identity differs"
        );
        stream_exact(&mut read, self.size, &self.source_sha, None, current)?;
        ensure!(
            index::stat_identity_metadata(&self.path, &fs::symlink_metadata(&self.path)?, false)?
                == self.file_identity
                && index::stat_identity_metadata(&self.path, &read.metadata()?, false)?
                    == self.file_identity
                && current(),
            "PDF staging changed before release"
        );
        Ok(())
    }
}
impl Drop for AgentPdfOriginalStage {
    fn drop(&mut self) {
        // Windows cannot unlink read-only files; alter only the handle we
        // created, never a path which might have been substituted.
        #[cfg(windows)]
        if let Ok(md) = self.file.metadata() {
            let mut p = md.permissions();
            p.set_readonly(false);
            let _ = self.file.set_permissions(p);
        }
    }
}
fn stream_exact(
    file: &mut File,
    size: u64,
    expected_sha: &str,
    mut copy: Option<&mut File>,
    current: &dyn Fn() -> bool,
) -> Result<()> {
    let mut buffer = [0u8; CHUNK];
    let mut digest = Sha256::new();
    let mut pos = 0u64;
    while pos < size {
        ensure!(current(), "PDF original verification revoked");
        let n = (size - pos).min(CHUNK as u64) as usize;
        file.read_exact(&mut buffer[..n])?;
        digest.update(&buffer[..n]);
        if let Some(out) = copy.as_deref_mut() {
            out.write_all(&buffer[..n])?;
        }
        pos += n as u64;
    }
    ensure!(
        current()
            && file.read(&mut buffer[..1])? == 0
            && hex::encode(digest.finalize()) == expected_sha,
        "PDF original checksum or size differs"
    );
    Ok(())
}
fn read_correction(
    unit: &Path,
    m: &UnitManifest,
    attachment_id: &str,
    version: u64,
    source_sha: &str,
    page: Option<u32>,
) -> Result<Option<(String, u64, String)>> {
    let Some(page) = page else { return Ok(None) };
    m.ocr_corrections
        .iter()
        .find(|c| {
            c.attachment_id == attachment_id && c.attachment_version == version && c.page == page
        })
        .map(|c| -> Result<_> {
            ensure!(
                c.source_sha256 == source_sha,
                "PDF OCR correction original differs"
            );
            ocr_corrections::verify_correction_record_unit(unit, c)?;
            Ok((c.corrected_text.clone(), c.revision, c.sha256.clone()))
        })
        .transpose()
}
impl LibraryReader {
    #[allow(clippy::too_many_arguments)]
    fn prove_agent_pdf(
        &self,
        id: &str,
        revision: u64,
        attachment_id: &str,
        version: u64,
        source_sha: &str,
        page: Option<u32>,
        approved: Option<&BTreeSet<String>>,
        keys: Option<&BTreeSet<String>>,
        copy: Option<&mut File>,
        current: &dyn Fn() -> bool,
    ) -> Result<AgentPdfOriginalProof> {
        validate_id(id)?;
        validate_id(attachment_id)?;
        ensure!(
            revision > 0
                && version > 0
                && source_sha.len() == 64
                && source_sha
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && page.is_none_or(|p| p > 0)
                && current(),
            "invalid or revoked PDF identity"
        );
        let expected = [(id.to_owned(), revision)];
        let m = self
            .load_many_exact(&expected, approved, keys)?
            .pop()
            .context("PDF unit unavailable")?;
        ensure!(
            m.id == id && m.revision == revision && !m.deleted,
            "PDF manifest differs"
        );
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .context("PDF attachment unavailable")?;
        let mime = a.media_type.to_ascii_lowercase();
        ensure!(
            (mime == "application/pdf"
                || (mime == "application/octet-stream"
                    && a.file_name.to_ascii_lowercase().ends_with(".pdf")))
                && a.resources.is_empty()
                && a.version == version
                && a.sha256 == source_sha
                && a.size <= MAX_AGENT_PDF_ORIGINAL,
            "PDF original identity or streaming budget differs"
        );
        validate_stored(&a.stored_file(), "attachments/")?;
        checked_dir(&self.root)?;
        let units = self.root.join("units");
        checked_dir(&units)?;
        let unit = units.join(id);
        let path = checked_file(&unit, &a.relative_path)?;
        let md = fs::symlink_metadata(&path)?;
        reject_reparse(&md)?;
        let stamp = index::stat_identity_metadata(&path, &md, false)?;
        let mut file = File::open(&path)?;
        let md = file.metadata()?;
        reject_reparse(&md)?;
        ensure!(
            md.len() == a.size && index::stat_identity_metadata(&path, &md, false)? == stamp,
            "PDF original changed before read"
        );
        stream_exact(&mut file, a.size, source_sha, copy, current)?;
        // Only an actual PDF MIME receives OCR correction claims, preserving
        // prior source semantics for generic octet-stream imports.
        let page = page.filter(|_| a.media_type == "application/pdf");
        let correction = read_correction(&unit, &m, attachment_id, version, source_sha, page)?;
        let fingerprint = hex::encode(Sha256::digest(unit_pack::serialize_manifest(&m)?));
        let late = self
            .load_many_exact(&expected, approved, keys)?
            .pop()
            .context("PDF unit disappeared")?;
        ensure!(
            late == m
                && hex::encode(Sha256::digest(unit_pack::serialize_manifest(&late)?))
                    == fingerprint,
            "PDF current authority changed"
        );
        checked_dir(&units)?;
        ensure!(
            checked_file(&unit, &a.relative_path)? == path,
            "PDF original path changed"
        );
        let md = fs::symlink_metadata(&path)?;
        reject_reparse(&md)?;
        let handle = file.metadata()?;
        reject_reparse(&handle)?;
        ensure!(
            index::stat_identity_metadata(&path, &md, false)? == stamp
                && index::stat_identity_metadata(&path, &handle, false)? == stamp
                && current(),
            "PDF original file changed during verification"
        );
        ensure!(
            read_correction(&unit, &m, attachment_id, version, source_sha, page)? == correction,
            "PDF OCR correction changed before release"
        );
        Ok(AgentPdfOriginalProof {
            manifest: m,
            fingerprint,
            correction,
            source_file_identity: stamp,
        })
    }
    /// Verify complete current original with fixed-size hashing, without a
    /// second staging copy. Exact collection/selected scope is enforced by
    /// the owner caller and the existing paired Core loader.
    #[allow(clippy::too_many_arguments)]
    pub fn verify_agent_pdf_original_exact(
        &self,
        id: &str,
        revision: u64,
        attachment_id: &str,
        version: u64,
        source_sha: &str,
        page: Option<u32>,
        approved: Option<&BTreeSet<String>>,
        keys: Option<&BTreeSet<String>>,
        current: &dyn Fn() -> bool,
    ) -> Result<AgentPdfOriginalProof> {
        self.prove_agent_pdf(
            id,
            revision,
            attachment_id,
            version,
            source_sha,
            page,
            approved,
            keys,
            None,
            current,
        )
    }
    /// One temporary PDF, outside the authoritative library, created only by
    /// this owner API; full hash while copying and recheck before handing to
    /// an in-process path-based PDF reader. No caller-supplied output path.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_agent_pdf_original_exact(
        &self,
        id: &str,
        revision: u64,
        attachment_id: &str,
        version: u64,
        source_sha: &str,
        page: Option<u32>,
        approved: Option<&BTreeSet<String>>,
        keys: Option<&BTreeSet<String>>,
        current: &dyn Fn() -> bool,
    ) -> Result<AgentPdfOriginalStage> {
        // Unix mode 0700/0600 below is checked before opening the source.
        // Do not imply inherited Windows ACLs establish owner-only staging.
        ensure!(
            cfg!(unix),
            "owner-private PDF streaming stage unavailable on this platform"
        );
        ensure!(current(), "PDF staging revoked");
        let temp_root = fs::canonicalize(std::env::temp_dir())?;
        checked_dir(&temp_root)?;
        ensure!(
            !temp_root.starts_with(fs::canonicalize(&self.root)?),
            "PDF staging must be outside library"
        );
        let mut builder = tempfile::Builder::new();
        builder.prefix("litshop-pdf-evidence-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // At creation, not chmod afterward: no period with inherited
            // umask permissions and a staged path visible to other users.
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir_in(&temp_root)?;
        checked_dir(dir.path())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                fs::symlink_metadata(dir.path())?.permissions().mode() & 0o077 == 0,
                "PDF staging directory not private"
            );
        }
        let path = dir.path().join("source.pdf");
        let mut options = OpenOptions::new();
        options.write(true).read(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        let proof = self.prove_agent_pdf(
            id,
            revision,
            attachment_id,
            version,
            source_sha,
            page,
            approved,
            keys,
            Some(&mut file),
            current,
        )?;
        file.flush()?;
        let size = proof
            .manifest
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .context("staged PDF absent")?
            .size;
        // Mark the owned descriptor read-only only after all writes succeed.
        let mut staged = AgentPdfOriginalStage {
            file,
            _dir: dir,
            path,
            file_identity: String::new(),
            source_sha: source_sha.into(),
            size,
            proof,
        };
        let mut permissions = staged.file.metadata()?.permissions();
        permissions.set_readonly(true);
        staged.file.set_permissions(permissions)?;
        staged.file_identity =
            index::stat_identity_metadata(&staged.path, &staged.file.metadata()?, false)?;
        staged.check(current)?;
        Ok(staged)
    }
}
