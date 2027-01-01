//! Non-advancing, exact .lit restoration for portable research imports.
//! This mode is deliberately stricter than authenticated synchronization:
//! no merge, fast-forward, remapping or resurrection of tombstones.
use super::*;

/// Owns a verified disposable stage, bound to one library. No authority has
/// been published. Drop only removes the stage, never canonical history.
pub struct StrictLitRestore {
    root: PathBuf,
    stage: Stage,
    latest: UnitManifest,
    inventory: BTreeMap<String, StoredFile>,
    duplicate: bool,
}

impl StrictLitRestore {
    pub fn manifest(&self) -> &UnitManifest {
        &self.latest
    }

    pub fn is_exact_reuse(&self) -> bool {
        self.duplicate
    }

    /// Budget uses logical inventory including every retained historical file.
    pub fn expanded_bytes(&self) -> Result<u64> {
        self.inventory.values().try_fold(0u64, |total, f| {
            total.checked_add(f.size).context("Literature restore size overflow")
        })
    }

    /// Access only verified historical revisions of the input unit.
    pub fn revision(&self, revision: u64) -> Result<UnitManifest> {
        ensure!(revision > 0 && revision <= self.latest.revision, "Reference revision absent from literature package");
        let rel = revision_path(revision);
        let expected = self.inventory.get(&rel).context("Reference revision absent from verified inventory")?;
        let raw = read_unit_bytes(&self.stage.path, &rel, expected.size)?;
        ensure!(raw.len() as u64 == expected.size
            && hex::encode(Sha256::digest(&raw)) == expected.sha256,
            "Staged reference manifest changed");
        let m:UnitManifest = serde_json::from_slice(&raw)?;
        ensure!(m.id == self.latest.id && m.revision == revision, "Reference revision differs");
        validate_manifest(&m)?;
        Ok(m)
    }

    // Compare an actual canonical directory, not a potentially stale SQLite
    // search result. Even two matching DOIs/revision counts are insufficient.
    fn duplicate_at(root:&Path, manifest:&UnitManifest, inventory:&BTreeMap<String, StoredFile>) -> Result<bool> {
        import_recovery::guard_unit(root, &manifest.id)?;
        let target = root.join("units").join(&manifest.id);
        match fs::symlink_metadata(&target) {
            Ok(_) => {
                checked_dir(&target)?;
                let (current, actual) = verify_directory(&target)?;
                ensure!(current == *manifest && !current.deleted && actual == *inventory,
                    "Literature unit {} conflicts with the package; existing history was not changed", manifest.id);
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
}

impl Library {
    /// Verify archive identity, every retained revision/resource and complete
    /// physical closure with the native .lit reader. This mode stages but
    /// never calls begin_mutation or changes any destination unit/index.
    pub fn prepare_strict_lit_restore(
        &self,
        path:&Path,
        expected_id:&str,
        mut check:impl FnMut()->Result<()>,
    )->Result<StrictLitRestore>{
        validate_id(expected_id)?;
        ensure!(!self.private_import_stage, "Research restore requires a destination library writer");
        let (stage,latest,inventory)=self.stage_lit_checked(path,Some(expected_id),&mut check)?;
        ensure!(!latest.deleted, "Cannot restore a deleted literature package as an active reference");
        let duplicate = StrictLitRestore::duplicate_at(&self.root,&latest,&inventory)?;
        check()?;
        Ok(StrictLitRestore{root:self.root.clone(),stage,latest,inventory,duplicate})
    }

    /// Commit exactly one prepared unit. Research metadata publication is a
    /// separate transaction. A later I/O error cannot roll the visible unit
    /// back by deleting authority; retry reuses the same exact unit.
    pub fn commit_strict_lit_restore(&mut self, prepared:StrictLitRestore, check:&dyn Fn()->Result<()>)
        ->Result<String>
    {
        check()?;
        ensure!(!self.private_import_stage && prepared.root == self.root, "Literature stage belongs to another library");
        checked_dir(&prepared.stage.path)?;
        let (latest, inventory) = verify_directory(&prepared.stage.path)?;
        ensure!(latest == prepared.latest && inventory == prepared.inventory, "Prepared literature bytes changed");
        let duplicate = StrictLitRestore::duplicate_at(&self.root,&latest,&inventory)?;
        ensure!(duplicate==prepared.duplicate, "Literature destination changed after preflight");
        check()?;
        if !duplicate {
            sync_tree_directories(&prepared.stage.path)?;
            self.begin_mutation()?;
            self.check_import_commit_guard(check)?;
            // Unlike ordinary install_stage, never accept the fast-forward
            // branch even if a canonical destination appears after review.
            if let Err(error)=library_transfer::publish_new_path(
                &prepared.stage.path,&self.root.join("units").join(&latest.id),
            ){
                self.refresh_index().context("Restore was not published; index reconciliation failed")?;
                return Err(error.context("Literature publication failed without overwriting the destination"));
            }
            sync_dir(&self.root.join("units"))
                .context("Complete literature unit published; reconcile before retrying")?;
        } else {
            self.begin_mutation()?;
            self.check_import_commit_guard(check)?;
        }
        self.project(&latest).context("Verified literature authority retained; index needs reconciliation before retry")?;
        self.verify_unit(&latest.id)?;
        Ok(latest.id)
    }
}
