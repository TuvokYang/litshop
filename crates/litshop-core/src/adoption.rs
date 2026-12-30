//! Canonical convergence after a remote semantic merge. The remote must contain
//! an authenticated, fully verified archive of the exact local current history.
//! Publication switches directory trees under a durable intent; original local
//! files are retained, and crash recovery happens before SQLite projection opens.
use super::*;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdoptMergedPreview {
    pub unit_id: String,
    pub local_revision: u64,
    pub local_sha256: String,
    pub local_inventory_sha256: String,
    pub remote_revision: u64,
    pub remote_sha256: String,
    pub remote_inventory_sha256: String,
    pub archived_local_branch_path: String,
    pub remote_deleted: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdoptMergedResult {
    pub unit_id: String,
    pub revision: u64,
    pub manifest_sha256: String,
    pub inventory_sha256: String,
    pub preserved_local_relative_path: Option<String>,
    pub deleted: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Intent {
    format_version: u32,
    transaction_id: String,
    preview: AdoptMergedPreview,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_physical_sha256: Option<String>,
}
#[derive(Debug, Clone)]
pub(crate) struct Recovery {
    pub(crate) unit_id: String,
    transaction_id: String,
    pub(crate) adopted: bool,
}
fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn expected_digest(files: &BTreeMap<String, StoredFile>) -> Result<String> {
    unit_inventory_digest(&files.values().cloned().collect::<Vec<_>>())
}
fn head_digest(m: &UnitManifest, files: &BTreeMap<String, StoredFile>) -> Result<String> {
    Ok(files
        .get(&revision_path(m.revision))
        .ok_or_else(|| anyhow!("missing unit head"))?
        .sha256
        .clone())
}
fn head_info(path: &Path) -> Result<(UnitManifest, String, String, BTreeMap<String, StoredFile>)> {
    let (m, files) = verify_directory(path)?;
    let head = head_digest(&m, &files)?;
    let digest = expected_digest(&files)?;
    Ok((m, head, digest, files))
}
fn exact_archive(remote: &UnitManifest, preview: &AdoptMergedPreview) -> Result<()> {
    ensure!(
        remote.id == preview.unit_id
            && remote.revision == preview.remote_revision
            && remote.deleted == preview.remote_deleted,
        "remote canonical identity/tombstone mismatch"
    );
    let branches = remote
        .merge_branches
        .iter()
        .filter(|b| {
            b.remote_revision == preview.local_revision
                && b.remote_sha256 == preview.local_sha256
                && b.remote_inventory_sha256 == preview.local_inventory_sha256
        })
        .collect::<Vec<_>>();
    ensure!(
        branches.len() == 1,
        "remote canonical unit does not archive exact local history"
    );
    ensure!(
        branches[0].archive.relative_path == preview.archived_local_branch_path,
        "remote archived branch path changed"
    );
    Ok(())
}
fn preview_paths(local: &Path, remote: &Path, id: &str) -> Result<AdoptMergedPreview> {
    let (l, lh, ld, _) = head_info(local)?;
    let (r, rh, rd, _) = head_info(remote)?;
    ensure!(l.id == id && r.id == id, "unit ID mismatch");
    ensure!(!is_sealed_research_result(&l)&&!is_sealed_research_result(&r),"Archived research result cannot adopt another branch");
    ensure!(ld != rd, "unit already has identical canonical history");
    let proofs = r
        .merge_branches
        .iter()
        .filter(|b| {
            b.remote_revision == l.revision
                && b.remote_sha256 == lh
                && b.remote_inventory_sha256 == ld
        })
        .collect::<Vec<_>>();
    ensure!(
        proofs.len() == 1,
        "remote does not retain exactly this local history as a verified merge parent"
    );
    let preview = AdoptMergedPreview {
        unit_id: id.into(),
        local_revision: l.revision,
        local_sha256: lh,
        local_inventory_sha256: ld,
        remote_revision: r.revision,
        remote_sha256: rh,
        remote_inventory_sha256: rd,
        archived_local_branch_path: proofs[0].archive.relative_path.clone(),
        remote_deleted: r.deleted,
    };
    exact_archive(&r, &preview)?;
    Ok(preview)
}
fn ensure_subdir(root: &Path, name: &str) -> Result<PathBuf> {
    let path = root.join(name);
    if !exists(&path)? {
        fs::create_dir(&path)?;
        sync_dir(root)?;
    }
    checked_dir(&path)?;
    Ok(path)
}
fn txn_root(root: &Path) -> PathBuf {
    root.join("adoptions")
}
fn read_intent(path: &Path, txid: &str) -> Result<Intent> {
    let intent: Intent = read_json(&checked_file(path, "intent.json")?)?;
    ensure!(
        intent.format_version == 1 && intent.transaction_id == txid,
        "invalid adoption recovery intent"
    );
    validate_id(&intent.transaction_id)?;
    validate_id(&intent.preview.unit_id)?;
    ensure!(
        intent.preview.local_inventory_sha256 != intent.preview.remote_inventory_sha256,
        "invalid identical adoption intent"
    );
    Ok(intent)
}
fn verify_old(path: &Path, p: &AdoptMergedPreview) -> Result<()> {
    let (m, head, digest, _) = head_info(path)?;
    ensure!(
        m.id == p.unit_id
            && m.revision == p.local_revision
            && head == p.local_sha256
            && digest == p.local_inventory_sha256,
        "old local tree differs from adoption intent"
    );
    Ok(())
}
fn verify_new(path: &Path, p: &AdoptMergedPreview) -> Result<UnitManifest> {
    let (m, head, digest, _) = head_info(path)?;
    ensure!(
        head == p.remote_sha256 && digest == p.remote_inventory_sha256,
        "new canonical tree differs from adoption intent"
    );
    exact_archive(&m, p)?;
    Ok(m)
}
fn verify_intent_new(path: &Path, intent: &Intent) -> Result<UnitManifest> {
    let m = verify_new(path, &intent.preview)?;
    if let Some(expected) = &intent.remote_physical_sha256 {
        let physical = unit_pack::inspect_unit_pack_directory(path)?;
        ensure!(
            unit_pack::unit_pack_inventory_digest(&physical.files)? == *expected,
            "packed canonical physical receipt mismatch"
        );
    }
    Ok(m)
}
fn sync_switch(root: &Path, txn: &Path) -> Result<()> {
    sync_dir(&root.join("units"))?;
    sync_dir(txn)
}
/// Resume a single intent. Only directory renames occur. If the staged new tree
/// is damaged before publication, restore the exact original from its backup.
fn perform(root: &Path, txn: &Path, intent: &Intent) -> Result<Recovery> {
    let p = &intent.preview;
    let active = root.join("units").join(&p.unit_id);
    let old = txn.join("old");
    let new = txn.join("new");
    let active_exists = exists(&active)?;
    let old_exists = exists(&old)?;
    let new_exists = exists(&new)?;
    let result = if active_exists {
        if verify_intent_new(&active, intent).is_ok() {
            // Published canonical tree contains verified exact old branch archive.
            // If physical old backup exists, validate it too and keep it unchanged.
            if old_exists {
                verify_old(&old, p)?;
            }
            true
        } else {
            // Never move aside an unrecognized active tree.
            verify_old(&active, p)?;
            ensure!(
                !old_exists,
                "ambiguous duplicate original during adoption recovery"
            );
            if !new_exists || verify_intent_new(&new, intent).is_err() {
                false // verified original remains active, preserve failed staged data
            } else {
                fs::rename(&active, &old)?;
                sync_switch(root, txn)?;
                fs::rename(&new, &active)?;
                sync_switch(root, txn)?;
                verify_intent_new(&active, intent)?;
                true
            }
        }
    } else {
        ensure!(
            old_exists,
            "adoption recovery has neither active unit nor original backup"
        );
        verify_old(&old, p)?;
        if new_exists && verify_intent_new(&new, intent).is_ok() {
            fs::rename(&new, &active)?;
            sync_switch(root, txn)?;
            verify_intent_new(&active, intent)?;
            true
        } else {
            // The new tree cannot be proven valid. Restore verified original; never
            // replace it with damaged staged content or erase the recovery evidence.
            fs::rename(&old, &active)?;
            sync_switch(root, txn)?;
            verify_old(&active, p)?;
            false
        }
    };
    Ok(Recovery {
        unit_id: p.unit_id.clone(),
        transaction_id: intent.transaction_id.clone(),
        adopted: result,
    })
}
pub(crate) fn has_pending(root: &Path) -> Result<bool> {
    let dir = txn_root(root);
    if !exists(&dir)? {
        return Ok(false);
    }
    checked_dir(&dir)?;
    for e in fs::read_dir(&dir)? {
        let e = e?;
        let kind = e.file_type()?;
        ensure!(
            kind.is_dir() && !kind.is_symlink(),
            "invalid adoption staging entry"
        );
        if exists(&e.path().join("intent.json"))? {
            return Ok(true);
        }
    }
    Ok(false)
}
pub(crate) fn recover_pending(root: &Path) -> Result<Vec<Recovery>> {
    let dir = txn_root(root);
    if !exists(&dir)? {
        return Ok(vec![]);
    }
    checked_dir(&dir)?;
    let mut intents = Vec::new();
    let mut ids = BTreeSet::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        ensure!(
            kind.is_dir() && !kind.is_symlink(),
            "invalid adoption staging entry"
        );
        let path = entry.path();
        if !exists(&path.join("intent.json"))? {
            continue;
        } // abandoned pre-intent stage, never publish
        let transaction_id = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("invalid adoption transaction ID"))?;
        let intent = read_intent(&path, &transaction_id)?;
        ensure!(
            ids.insert(intent.preview.unit_id.clone()),
            "multiple pending canonical adoptions for one unit"
        );
        intents.push((path, intent));
    }
    intents.sort_by(|a, b| a.1.transaction_id.cmp(&b.1.transaction_id));
    intents
        .into_iter()
        .map(|(path, intent)| perform(root, &path, &intent))
        .collect()
}
pub(crate) fn finish_pending(root: &Path, recovered: &[Recovery]) -> Result<()> {
    if recovered.is_empty() {
        return Ok(());
    }
    let recovery = ensure_subdir(root, "recovery")?;
    for r in recovered {
        validate_id(&r.transaction_id)?;
        let destination =
            ensure_subdir(&recovery, if r.adopted { "adopted" } else { "rolled-back" })?
                .join(&r.transaction_id);
        let source = txn_root(root).join(&r.transaction_id);
        ensure!(
            !exists(&destination)?,
            "adoption recovery destination already exists"
        );
        fs::rename(&source, &destination)?;
        sync_dir(&txn_root(root))?;
        sync_dir(destination.parent().unwrap())?;
    }
    Ok(())
}
fn stage_adoption(
    root: &Path,
    remote_dir: &Path,
    p: &AdoptMergedPreview,
) -> Result<(PathBuf, Intent)> {
    let adoptions = ensure_subdir(root, "adoptions")?;
    let transaction_id = Uuid::new_v4().to_string();
    let txn = adoptions.join(&transaction_id);
    fs::create_dir(&txn)?;
    let new = txn.join("new");
    fs::create_dir(&new)?;
    sync_dir(&adoptions)?;
    let (m, head, digest, files) = head_info(remote_dir)?;
    ensure!(
        head == p.remote_sha256 && digest == p.remote_inventory_sha256,
        "remote changed while staging"
    );
    exact_archive(&m, p)?;
    let remote_physical_sha256 = if unit_pack::is_packed(remote_dir) {
        let info = unit_pack::inspect_unit_pack_directory(remote_dir)?;
        unit_pack::copy_physical(remote_dir, &new, &files)?;
        Some(unit_pack::unit_pack_inventory_digest(&info.files)?)
    } else {
        for (rel, file) in &files {
            ensure!(
                copy_unit_file(&new, rel, remote_dir, rel)? == *file,
                "remote file changed while staging"
            );
        }
        None
    };
    verify_new(&new, p)?;
    sync_tree_directories(&new)?;
    sync_dir(&txn)?;
    Ok((
        txn,
        Intent {
            format_version: 1,
            transaction_id,
            preview: p.clone(),
            remote_physical_sha256,
        },
    ))
}
fn write_intent(txn: &Path, intent: &Intent) -> Result<()> {
    let temp = txn.join(".intent.tmp");
    write_json_new(&temp, intent)?;
    fs::rename(temp, txn.join("intent.json"))?;
    sync_dir(txn)?;
    sync_dir(txn.parent().unwrap())?;
    Ok(())
}
impl Library {
    pub fn preview_adopt_merged_unit(
        &self,
        id: &str,
        remote_dir: &Path,
    ) -> Result<AdoptMergedPreview> {
        let local = self.unit_path(id)?;
        let remote = fs::canonicalize(remote_dir)?;
        ensure!(
            !remote.starts_with(fs::canonicalize(&local)?),
            "incoming canonical stage must be separate"
        );
        preview_paths(&local, &remote, id)
    }
    pub fn adopt_merged_unit(
        &mut self,
        id: &str,
        remote_dir: &Path,
        expected_remote_inventory: &[StoredFile],
    ) -> Result<()> {
        let expected = unit_inventory_digest(expected_remote_inventory)?;
        let preview = self.preview_adopt_merged_unit(id, remote_dir)?;
        ensure!(
            preview.remote_inventory_sha256 == expected,
            "remote directory does not match authenticated catalog inventory"
        );
        self.apply_adopt_merged_unit(&preview, remote_dir)?;
        Ok(())
    }
    pub fn apply_adopt_merged_unit(
        &mut self,
        preview: &AdoptMergedPreview,
        remote_dir: &Path,
    ) -> Result<AdoptMergedResult> {
        let fresh = self.preview_adopt_merged_unit(&preview.unit_id, remote_dir)?;
        ensure!(&fresh == preview, "stale canonical adoption preview");
        let (txn, intent) = stage_adoption(&self.root, remote_dir, preview)?;
        // The durable dirty commit must precede any directory switch. Staging without
        // intent is never recovered as a publication.
        self.begin_mutation()?;
        write_intent(&txn, &intent)?;
        let recovery = perform(&self.root, &txn, &intent)?;
        if !recovery.adopted {
            self.refresh_index()?;
            finish_pending(&self.root, &[recovery])?;
            bail!("canonical adoption rolled back; original retained");
        }
        let active = self.unit_path(&preview.unit_id)?;
        let m = verify_new(&active, preview)?;
        // The canonical history is a verified DAG descendant, not necessarily a
        // numeric or byte-prefix descendant of the prior local main chain.
        self.project(&m)?;
        self.verify_unit(&m.id)?;
        let transaction_id = recovery.transaction_id.clone();
        finish_pending(&self.root, &[recovery])?;
        let preserved_local_relative_path = format!("recovery/adopted/{transaction_id}/old");
        Ok(AdoptMergedResult {
            unit_id: m.id,
            revision: m.revision,
            manifest_sha256: preview.remote_sha256.clone(),
            inventory_sha256: preview.remote_inventory_sha256.clone(),
            preserved_local_relative_path: self
                .root
                .join(&preserved_local_relative_path)
                .exists()
                .then_some(preserved_local_relative_path),
            deleted: m.deleted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    fn fixture(t: &Path) -> Result<(Library, Library, String, PathBuf)> {
        let mut a = Library::open(t.join("a"))?;
        let id = a.create("base")?;
        let original = t.join("original.pdf");
        fs::write(&original, b"%PDF-1.7 immutable bytes")?;
        a.add_attachment(&id, &original)?;
        let initial = t.join("initial");
        a.export_unit_directory(&id, &initial)?;
        let mut b = Library::open(t.join("b"))?;
        b.recover_unit_expected(&initial, &id)?;
        // A has numerically longer branch; B's merged canonical revision is allowed
        // to be numerically lower while its archive proves A exact current lineage.
        a.add_note(&id, "A note one")?;
        a.add_note(&id, "A note two")?;
        a.add_note(&id, "A note three")?;
        let attachment = a.load(&id)?.attachments[0].clone();
        let machine = "OCR machine";
        let machine_hash = hex::encode(Sha256::digest(machine.as_bytes()));
        a.store_page_text(
            &id,
            &PageText {
                attachment_id: attachment.id.clone(),
                attachment_version: attachment.version,
                page: 1,
                text: machine.into(),
                extractor: "fixture".into(),
            },
        )?;
        a.store_page_text(
            &id,
            &PageText {
                attachment_id: attachment.id,
                attachment_version: attachment.version,
                page: 1,
                text: "A reviewed OCR correction".into(),
                extractor: format!(
                    "{}{}:{machine_hash}:1",
                    crate::ocr_corrections::CORRECTED_EXTRACTOR,
                    attachment.sha256
                ),
            },
        )?;
        b.set_title(&id, "B title")?;
        let a_branch = t.join("a-branch");
        a.export_unit_directory(&id, &a_branch)?;
        let preview = b.preview_unit_merge(&id, &a_branch)?;
        assert!(preview.conflicts.is_empty());
        b.merge_unit(&preview, &a_branch, &BTreeMap::new())?;
        let canonical = t.join("canonical");
        b.export_unit_directory(&id, &canonical)?;
        assert!(a.load(&id)?.revision > b.load(&id)?.revision);
        Ok((a, b, id, canonical))
    }
    #[test]
    fn exact_archived_branch_adopts_canonical_without_numeric_ordering_or_overwrite() -> Result<()>
    {
        let t = tempdir()?;
        let (mut a, b, id, canonical) = fixture(t.path())?;
        let old = a.load(&id)?;
        let p = a.preview_adopt_merged_unit(&id, &canonical)?;
        assert!(p.remote_revision < p.local_revision);
        let result = a.apply_adopt_merged_unit(&p, &canonical)?;
        assert_eq!(a.load(&id)?, b.load(&id)?);
        assert_eq!(a.unit_inventory(&id, true)?, b.unit_inventory(&id, true)?);
        assert_eq!(a.search("A note three")?[0].id, id);
        assert_eq!(a.search("A reviewed OCR correction")?[0].id, id);
        assert_eq!(a.load(&id)?.ocr_corrections.len(), 1);
        let old_dir = a.root().join(result.preserved_local_relative_path.unwrap());
        let (old_head, _) = verify_directory(&old_dir)?;
        assert_eq!(old_head, old);
        assert!(
            a.preview_adopt_merged_unit(&id, &canonical).is_err(),
            "already canonical"
        );
        let root = a.root().to_path_buf();
        drop(a);
        let reopened = Library::open(root)?;
        assert_eq!(reopened.load(&id)?, b.load(&id)?);
        reopened.verify_index()?;
        Ok(())
    }
    #[test]
    fn crash_after_old_rename_recovers_new_canonical_before_index_open() -> Result<()> {
        let t = tempdir()?;
        let (mut a, b, id, canonical) = fixture(t.path())?;
        let p = a.preview_adopt_merged_unit(&id, &canonical)?;
        let root = a.root().to_path_buf();
        let (txn, intent) = stage_adoption(&root, &canonical, &p)?;
        a.begin_mutation()?;
        write_intent(&txn, &intent)?;
        fs::rename(a.unit_path(&id)?, txn.join("old"))?;
        sync_switch(&root, &txn)?;
        // No active unit, old SQLite still projects the exact archived A branch.
        drop(a);
        let recovered = Library::open(&root)?;
        assert_eq!(recovered.load(&id)?, b.load(&id)?);
        assert_eq!(
            recovered.unit_inventory(&id, true)?,
            b.unit_inventory(&id, true)?
        );
        assert!(root
            .join("recovery/adopted")
            .join(&intent.transaction_id)
            .join("old")
            .is_dir());
        assert!(!has_pending(&root)?);
        recovered.verify_index()?;
        Ok(())
    }
    #[test]
    fn failed_stage_after_old_rename_rolls_back_verified_original() -> Result<()> {
        let t = tempdir()?;
        let (mut a, _b, id, canonical) = fixture(t.path())?;
        let old = a.load(&id)?;
        let p = a.preview_adopt_merged_unit(&id, &canonical)?;
        let root = a.root().to_path_buf();
        let (txn, intent) = stage_adoption(&root, &canonical, &p)?;
        a.begin_mutation()?;
        write_intent(&txn, &intent)?;
        fs::rename(a.unit_path(&id)?, txn.join("old"))?;
        sync_switch(&root, &txn)?;
        // Staged remote corruption is discovered before publication.
        fs::write(txn.join("new/unit.json"), b"damaged")?;
        drop(a);
        let recovered = Library::open(&root)?;
        assert_eq!(recovered.load(&id)?, old);
        assert!(root
            .join("recovery/rolled-back")
            .join(&intent.transaction_id)
            .join("new")
            .exists());
        assert!(!has_pending(&root)?);
        recovered.verify_index()?;
        Ok(())
    }
    #[test]
    fn stale_local_or_wrong_authenticated_inventory_refuse_adoption() -> Result<()> {
        let t = tempdir()?;
        let (mut a, b, id, canonical) = fixture(t.path())?;
        let p = a.preview_adopt_merged_unit(&id, &canonical)?;
        let mut inventory = b.unit_inventory(&id, true)?.files;
        inventory[0].sha256 = "0".repeat(64);
        let old = a.load(&id)?;
        assert!(a.adopt_merged_unit(&id, &canonical, &inventory).is_err());
        assert_eq!(a.load(&id)?, old);
        a.add_note(&id, "A changed after remote archive")?;
        let current = a.load(&id)?;
        assert!(a.apply_adopt_merged_unit(&p, &canonical).is_err());
        assert_eq!(a.load(&id)?, current);
        Ok(())
    }
}
