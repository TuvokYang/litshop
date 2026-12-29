//! Verified sparse fast-forward: new bytes are staged privately, existing immutable
//! files stay in their own unit. Remote inventories must be authenticated by transport.
use super::*;
use crate::maintenance::UnitDirectoryInfo;
mod verified_cache;
pub use verified_cache::VerificationCacheReport;
#[derive(Debug, Clone)]
pub(crate) struct VerifiedReceipt {
    entries: BTreeMap<String, VerifiedEntry>,
    #[cfg(test)]
    reused_physical: usize,
    #[cfg(test)]
    hashed_physical_bytes: u64,
}
#[derive(Debug, Clone)]
struct VerifiedEntry {
    file: StoredFile,
    identity: String,
    // Set only when the bytes were actually verified; a hit does not renew it.
    verified_at: Option<i64>,
}
impl VerifiedReceipt {
    /// Recheck the same identities immediately before publishing an incoming
    /// revision; external changes fail closed. Pack logical records still
    /// undergo the exact pack proof and descriptor comparisons.
    pub(crate) fn recheck(&self, unit: &Path) -> Result<()> {
        for (rel, entry) in &self.entries {
            ensure!(
                unit_file_identity(unit, rel)? == entry.identity,
                "local immutable file changed after verification: {rel}"
            );
        }
        Ok(())
    }
}
#[cfg(test)]
thread_local! { static IMPORT_PROOF_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
pub(crate) fn take_import_proof_hits() -> usize { IMPORT_PROOF_HITS.with(|count|count.replace(0)) }
/// Disposable proof from the immediately preceding *full* verification of
/// a private initial import, before the same-volume authority rename.
/// Never loaded from a persistent cache, never usable for another library or
/// unit, and never a replacement for the final full destination verification.
pub(crate) struct ImportSourceProof<'a> {
    root: &'a Path,
    id: &'a str,
    files: &'a BTreeMap<String, StoredFile>,
    identities: &'a BTreeMap<String, String>,
    scope: Option<verified_cache::Scope>,
}
impl<'a> ImportSourceProof<'a> {
    pub(crate) fn new(
        root: &'a Path,
        id: &'a str,
        files: &'a BTreeMap<String, StoredFile>,
        identities: &'a BTreeMap<String, String>,
    ) -> Self {
        Self { root, id, files, identities, scope: verified_cache::scope(root, id).ok() }
    }
    /// A new PDF's pending/derived coverage projection needs source
    /// integrity, not a third identical byte scan between the two complete
    /// import verifications. The tested local-filesystem proof requires the
    /// exact opened single-link inode, device, size, mtime and ctime after
    /// rename. Any mismatch, unsupported filesystem/OS or path failure
    /// falls back to the ordinary cryptographic source verification.
    pub(crate) fn verified_pdf_path(&self, root: &Path, m: &UnitManifest, unit: &Path, a: &Attachment) -> Option<PathBuf> {
        if self.root != root || self.id != m.id || unit != root.join("units").join(&m.id)
            || a.media_type != "application/pdf" {
            return None;
        }
        let file = self.files.get(&a.relative_path)?;
        let identity = self.identities.get(&a.relative_path)?;
        if file != &a.stored_file() || !verified_cache::cacheable(self.scope.as_ref()?, unit, &a.relative_path, identity) {
            return None;
        }
        let path=checked_file(unit, &a.relative_path).ok()?;
        #[cfg(test)] IMPORT_PROOF_HITS.with(|count|count.set(count.get()+1));
        Some(path)
    }
    #[cfg(test)]
    pub(crate) fn supports_local_reuse(&self)->bool {
        self.scope.as_ref().is_some_and(|s|s.local_device.is_some())
    }
}
/// Match the existing restricted local-filesystem trust policy. A stage's
/// separate ephemeral tree witness also verifies mount ID of each entry.
pub(crate) fn supports_import_stage_witness(root: &Path, id: &str) -> bool {
    verified_cache::scope(root, id).is_ok_and(|scope| scope.local_device.is_some())
}
/// Create a cache record only from pre/post identities captured by actual full verification.
pub(crate) fn remember_verified(
    root: &Path,
    id: &str,
    files: &BTreeMap<String, StoredFile>,
    identities: &BTreeMap<String, String>,
) {
    let Ok(scope) = verified_cache::scope(root, id) else {
        return;
    };
    let entries = files
        .iter()
        .filter_map(|(path, file)| {
            identities.get(path).map(|identity| {
                (
                    path.clone(),
                    VerifiedEntry {
                        file: file.clone(),
                        identity: identity.clone(),
                        verified_at: verified_cache::now(),
                    },
                )
            })
        })
        .collect::<BTreeMap<_, _>>();
    if entries.len() == files.len() {
        let _ = verified_cache::write(root, id, &scope, &entries);
    }
}
pub(crate) fn verify_existing(
    root: &Path,
    id: &str,
    unit: &Path,
    files: &BTreeMap<String, StoredFile>,
) -> Result<VerifiedReceipt> {
    let scope = verified_cache::scope(root, id).ok();
    let old = scope
        .as_ref()
        .and_then(|s| verified_cache::load(root, id, s).ok())
        .unwrap_or_default();
    let mut entries = BTreeMap::new();
    let mut reused = 0usize;
    let mut physical = 0usize;
    #[cfg(test)]
    let mut hashed_physical_bytes = 0u64;
    for (rel, file) in files {
        let identity = unit_file_identity(unit, rel)?;
        if !identity.starts_with("pack-record:") {
            physical += 1;
        }
        if let Some(e) = old.get(rel) {
            if e.file == *file
                && e.identity == identity
                && scope
                    .as_ref()
                    .is_some_and(|s| verified_cache::cacheable(s, unit, rel, &identity))
            {
                reused += 1;
                entries.insert(rel.clone(), e.clone());
                continue;
            }
        }
        // V2 virtual metadata records expose authenticated digest/length from
        // their current verified pack. Never persist redundant per-record receipts.
        ensure!(
            hash_unit_file(unit, rel)? == *file,
            "local immutable file checksum differs: {rel}"
        );
        ensure!(
            unit_file_identity(unit, rel)? == identity,
            "local file changed while verifying: {rel}"
        );
        #[cfg(test)]
        if !identity.starts_with("pack-record:") {
            hashed_physical_bytes = hashed_physical_bytes
                .checked_add(file.size)
                .ok_or_else(|| anyhow!("cache test bytes overflow"))?;
        }
        entries.insert(
            rel.clone(),
            VerifiedEntry {
                file: file.clone(),
                identity,
                verified_at: verified_cache::now(),
            },
        );
    }
    if let Some(scope) = scope.as_ref() {
        // On a pure warm hit, avoid needless cache transactions and never
        // renew the age. Unsupported scopes still hash all physical files.
        if reused != physical
            || old.len() != reused
            || !root.join("indexes/verified-files.sqlite").is_file()
        {
            let _ = verified_cache::write(root, id, scope, &entries);
        }
    }
    Ok(VerifiedReceipt {
        entries,
        #[cfg(test)]
        reused_physical: reused,
        #[cfg(test)]
        hashed_physical_bytes,
    })
}
impl Library {
    /// Read only: report local disposable verification cache and legacy files.
    pub fn verification_cache_report(&self) -> Result<VerificationCacheReport> {
        verified_cache::report(&self.root, false)
    }
    /// Initialize the new derived cache, retire only recognized legacy receipt
    /// files; no old receipt is reused without a fresh hash.
    pub fn consolidate_verification_cache(&self) -> Result<VerificationCacheReport> {
        verified_cache::report(&self.root, true)
    }
    /// Preserve the old derived cache bytes, make a fresh empty cache.
    /// This never touches authoritative units or library.sqlite.
    pub fn reset_verification_cache(&self) -> Result<VerificationCacheReport> {
        verified_cache::reset(&self.root)
    }
}
fn map_inventory(files: &[StoredFile]) -> Result<BTreeMap<String, StoredFile>> {
    ensure!(
        !files.is_empty() && files.len() <= MAX_PACKAGE_ENTRIES,
        "invalid inventory size"
    );
    let mut map = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut total = 0u64;
    for file in files {
        validate_relative(&file.relative_path)?;
        ensure!(
            file.sha256.len() == 64
                && file.sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && file.sha256 == file.sha256.to_ascii_lowercase(),
            "invalid inventory digest"
        );
        ensure!(
            folded.insert(file.relative_path.to_lowercase()),
            "duplicate inventory path"
        );
        total = total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("inventory size overflow"))?;
        ensure!(
            total <= MAX_PACKAGE_BYTES,
            "inventory exceeds unit size limit"
        );
        map.insert(file.relative_path.clone(), file.clone());
    }
    ensure!(
        map.contains_key("unit.json"),
        "inventory missing unit header"
    );
    Ok(map)
}
fn revision_of_path(rel: &str) -> Option<u64> {
    let rest = rel.strip_prefix("revisions/")?;
    let n = rest.strip_suffix("/manifest.json")?;
    if n.len() != 20 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}
fn latest_remote_revision(files: &BTreeMap<String, StoredFile>) -> Result<u64> {
    let mut max = 0;
    for rel in files.keys() {
        if let Some(rev) = revision_of_path(rel) {
            max = max.max(rev);
        }
    }
    ensure!(max > 0, "remote inventory lacks revisions");
    Ok(max)
}
fn resolve_root<'a>(
    unit: &'a Path,
    sparse: &'a Path,
    existing: &BTreeMap<String, StoredFile>,
    rel: &str,
) -> &'a Path {
    if existing.contains_key(rel) {
        unit
    } else {
        sparse
    }
}
fn verify_structured_sources(
    unit: &Path,
    sparse: &Path,
    existing: &BTreeMap<String, StoredFile>,
    m: &UnitManifest,
) -> Result<()> {
    for ann in &m.annotations {
        let source = resolve_root(unit, sparse, existing, &ann.relative_path);
        let input: AnnotationInput = read_unit_json(source, &ann.relative_path)?;
        ensure!(
            input.attachment_id == ann.attachment_id
                && input.kind == ann.kind
                && input.text == ann.text
                && input.comment == ann.comment
                && input.page == ann.page
                && input.timestamp_ms == ann.timestamp_ms
                && input.anchor == ann.anchor
                && input.color == ann.color,
            "annotation and revision differ"
        );
    }
    for note in &m.notes {
        if let Some(doc) = &note.document {
            let source = resolve_root(unit, sparse, existing, &doc.relative_path);
            rich_notes::verify_note_document(source, note)?;
        }
    }
    for correction in &m.ocr_corrections {
        let source = resolve_root(unit, sparse, existing, &correction.relative_path);
        ocr_corrections::verify_correction_record_unit(source, correction)?;
    }
    Ok(())
}
impl Library {
    /// Apply a transport-authenticated complete remote inventory and sparse staging tree.
    /// This accepts only a byte-identical immutable prefix; it does not merge diverging histories.
    /// For a first-time unit or disaster recovery use recover_unit_expected on a complete directory.
    pub fn apply_unit_changes(
        &mut self,
        id: &str,
        stage_dir: &Path,
        expected_remote_inventory: &[StoredFile],
    ) -> Result<String> {
        let current = self.unit_inventory(id, false)?;
        let files = map_inventory(expected_remote_inventory)?;
        let remote_revision = latest_remote_revision(&files)?;
        ensure!(
            remote_revision >= current.revision,
            "remote history is older than local"
        );
        let latest = if remote_revision == current.revision {
            self.load(id)?
        } else {
            read_json::<UnitManifest>(&checked_file(stage_dir, &revision_path(remote_revision))?)?
        };
        let remote = UnitDirectoryInfo {
            id: id.into(),
            title: latest.title,
            revision: remote_revision,
            files: files.into_values().collect(),
        };
        self.apply_sparse_unit(&current, &remote, stage_dir)
    }
    pub fn apply_sparse_unit(
        &mut self,
        expected_prior: &UnitDirectoryInfo,
        remote: &UnitDirectoryInfo,
        sparse: &Path,
    ) -> Result<String> {
        ensure!(
            expected_prior.id == remote.id,
            "remote unit identity mismatch"
        );
        validate_id(&remote.id)?;
        let id = &remote.id;
        let unit = self.unit_path(id)?;
        checked_dir(sparse)?;
        let actual_stage = fs::canonicalize(sparse)?;
        ensure!(
            !actual_stage.starts_with(fs::canonicalize(&unit)?),
            "sparse stage must not be inside live unit"
        );
        let prior = map_inventory(&expected_prior.files)?;
        let remote_files = map_inventory(&remote.files)?;
        ensure!(
            latest_remote_revision(&prior)? == expected_prior.revision
                && latest_remote_revision(&remote_files)? == remote.revision,
            "inventory revision mismatch"
        );
        let current = self.unit_inventory(id, false)?;
        let existing = map_inventory(&current.files)?;
        ensure!(
            current.revision >= expected_prior.revision && remote.revision >= current.revision,
            "local history diverged or is newer"
        );
        ensure!(
            prior.iter().all(|(p, f)| existing.get(p) == Some(f)),
            "current history differs from expected prior"
        );
        ensure!(
            existing.iter().all(|(p, f)| remote_files.get(p) == Some(f)),
            "remote history is not an exact local prefix"
        );
        // Verify existing content with per-file identity cache; unchanged media is not copied
        // or hashed on every pull, but absent/stale receipts require byte verification.
        let receipt = verify_existing(&self.root, id, &unit, &existing)?;
        let mut stage_files = Vec::new();
        collect_source_files(sparse, sparse, &mut stage_files)?;
        let mut seen = BTreeSet::new();
        for (rel, path) in &stage_files {
            ensure!(seen.insert(rel.clone()), "duplicate staged path");
            let expected = remote_files
                .get(rel)
                .ok_or_else(|| anyhow!("unexpected staged file: {rel}"))?;
            ensure!(
                hash_file(path, rel)? == *expected,
                "staged file hash mismatch: {rel}"
            );
        }
        for rel in remote_files.keys() {
            if !existing.contains_key(rel) {
                ensure!(seen.contains(rel), "missing new file: {rel}");
            }
        }
        let current_manifest = self.load(id)?;
        if current.revision == remote.revision {
            ensure!(
                existing == remote_files && current.title == remote.title,
                "same-revision inventory differs"
            );
            return Ok(id.clone());
        }
        // Verify the complete staged manifest ancestry and that no extra remote resource is
        // omitted from, or invented outside, the immutable manifest closure.
        let mut closure = existing.clone();
        let mut latest = None;
        for rev in (current.revision + 1)..=remote.revision {
            let rel = revision_path(rev);
            let expected = remote_files
                .get(&rel)
                .ok_or_else(|| anyhow!("remote revision gap"))?;
            let path = checked_file(sparse, &rel)?;
            let m: UnitManifest = read_json(&path)?;
            ensure!(
                m.id == *id && m.revision == rev,
                "remote revision identity mismatch"
            );
            validate_manifest(&m)?;
            collect_manifest_files(&m, &mut closure)?;
            verify_structured_sources(&unit, sparse, &existing, &m)?;
            closure.insert(rel, expected.clone());
            latest = Some(m);
        }
        ensure!(
            closure == remote_files,
            "remote inventory differs from complete manifest closure"
        );
        let latest = latest.ok_or_else(|| anyhow!("missing incoming revision"))?;
        ensure!(latest.title == remote.title, "remote title mismatch");
        receipt.recheck(&unit)?;
        self.begin_mutation()?;
        if let Err(e) = fast_forward_unit(
            &unit,
            sparse,
            &current_manifest,
            &latest,
            &existing,
            &remote_files,
            Some(&receipt),
        ) {
            let _ = self.refresh_index();
            return Err(e.context("sparse apply interrupted; finalized prefix recoverable"));
        }
        // New immutable files were checked during copy; refresh receipt and projection.
        // verify_existing only rehashes newly added or externally changed files.
        verify_existing(&self.root, id, &unit, &remote_files)?;
        self.project(&latest)?;
        Ok(id.clone())
    }
}
