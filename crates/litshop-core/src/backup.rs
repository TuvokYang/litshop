//! Full-library snapshots of authoritative units only. Restore never relies on a live SQLite copy
//! and never overwrites an existing library root. All local source histories remain retained.
use super::*;
use crate::maintenance::UnitDirectoryInfo;
const SNAPSHOT_MAGIC: &str = "LIT-LIBRARY-SNAPSHOT";
const SNAPSHOT_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotUnit {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub deleted: bool,
    pub file_count: usize,
    pub total_bytes: u64,
    /// SHA-256 of deterministic sorted unit inventory (including all manifests/resources).
    pub inventory_sha256: String,
    /// V3 snapshots authenticate physical V2 pack bytes as well as logical history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_inventory_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_file_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_total_bytes: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySnapshotCatalog {
    pub format: String,
    pub format_version: u32,
    pub snapshot_id: String,
    pub created_unix_seconds: u64,
    pub units: Vec<SnapshotUnit>,
    /// Version 2 includes the immutable library organization journal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization: Vec<StoredFile>,
    /// Authenticated independent organization control pack history retained
    /// after a remote-only recovery or an accepted sync. Optional for v1/v2.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organization_control: Vec<StoredFile>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryRestoreReport {
    pub snapshot_id: String,
    pub installed_or_advanced: Vec<String>,
    pub unchanged: Vec<String>,
    /// Same-ID conflicting histories or damaged/unavailable local units are never overwritten.
    pub conflicts: BTreeMap<String, String>,
    /// Local units not represented in the snapshot are untouched.
    pub local_only: Vec<String>,
    #[serde(default)]
    pub organization_restored: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_conflict: Option<String>,
}
fn unit_record(
    path: &Path,
    m: &UnitManifest,
    files: &BTreeMap<String, StoredFile>,
) -> Result<SnapshotUnit> {
    let mut bytes = 0u64;
    for f in files.values() {
        bytes = bytes
            .checked_add(f.size)
            .ok_or_else(|| anyhow!("unit bytes overflow"))?;
    }
    let info = UnitDirectoryInfo {
        id: m.id.clone(),
        title: m.title.clone(),
        revision: m.revision,
        files: files.values().cloned().collect(),
    };
    let physical = if unit_pack::is_packed(path) {
        Some(unit_pack::physical_inventory(path, files, true)?)
    } else {
        None
    };
    let physical_inventory_sha256 = physical
        .as_ref()
        .map(|p| unit_pack::unit_pack_inventory_digest(&p.values().cloned().collect::<Vec<_>>()))
        .transpose()?;
    let physical_file_count = physical.as_ref().map(|p| p.len());
    let physical_total_bytes = physical
        .as_ref()
        .map(|p| {
            p.values().try_fold(0u64, |sum, f| {
                sum.checked_add(f.size)
                    .ok_or_else(|| anyhow!("physical unit size overflow"))
            })
        })
        .transpose()?;
    Ok(SnapshotUnit {
        id: m.id.clone(),
        title: m.title.clone(),
        revision: m.revision,
        deleted: m.deleted,
        file_count: files.len(),
        total_bytes: bytes,
        inventory_sha256: hex::encode(Sha256::digest(serde_json::to_vec(&info)?)),
        physical_inventory_sha256,
        physical_file_count,
        physical_total_bytes,
    })
}
fn current_records(root: &Path) -> Result<Vec<String>> {
    checked_dir(root)?;
    checked_dir(&root.join("units"))?;
    let mut ids = Vec::new();
    for ent in fs::read_dir(root.join("units"))? {
        let ent = ent?;
        let ft = ent.file_type()?;
        ensure!(
            ft.is_dir() && !ft.is_symlink(),
            "unexpected entry in library units: {}",
            ent.path().display()
        );
        let id = ent
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("unit directory ID is not UTF-8"))?;
        validate_id(&id)?;
        ids.push(id);
    }
    ids.sort();
    Ok(ids)
}
fn verify_snapshot_unit(
    root: &Path,
    expected: &SnapshotUnit,
) -> Result<(UnitManifest, BTreeMap<String, StoredFile>)> {
    let path = root.join("units").join(&expected.id);
    let (m, files) = verify_directory(&path)?;
    ensure!(
        unit_record(&path, &m, &files)? == *expected,
        "snapshot catalog does not match unit {}",
        expected.id
    );
    let mut actual = Vec::new();
    collect_source_files(&path, &path, &mut actual)?;
    let paths = actual.into_iter().map(|(p, _)| p).collect::<BTreeSet<_>>();
    let declared = if unit_pack::is_packed(&path) {
        let physical = unit_pack::physical_inventory(&path, &files, true)?;
        for (rel, f) in &physical {
            ensure!(
                fs::metadata(checked_file(&path, rel)?)?.len() == f.size,
                "snapshot physical file length mismatch"
            );
        }
        physical.into_keys().collect()
    } else {
        files.keys().cloned().collect::<BTreeSet<_>>()
    };
    ensure!(paths == declared, "snapshot unit contains unexpected files");
    Ok((m, files))
}
fn read_catalog(path: &Path) -> Result<LibrarySnapshotCatalog> {
    checked_dir(path)?;
    let catalog: LibrarySnapshotCatalog = read_json(&checked_file(path, "catalog.json")?)?;
    ensure!(
        catalog.format == SNAPSHOT_MAGIC
            && matches!(catalog.format_version, 1 | SNAPSHOT_VERSION | 3),
        "unsupported library snapshot"
    );
    validate_id(&catalog.snapshot_id)?;
    let mut ids = BTreeSet::new();
    for u in &catalog.units {
        validate_id(&u.id)?;
        ensure!(
            ids.insert(u.id.clone())
                && u.revision > 0
                && u.file_count > 0
                && u.file_count <= MAX_PACKAGE_ENTRIES
                && u.total_bytes <= MAX_PACKAGE_BYTES,
            "invalid snapshot unit record"
        );
        ensure!(
            u.physical_inventory_sha256.is_some() == u.physical_file_count.is_some()
                && u.physical_inventory_sha256.is_some() == u.physical_total_bytes.is_some(),
            "incomplete physical snapshot receipt"
        );
        if let Some(sha) = &u.physical_inventory_sha256 {
            ensure!(
                catalog.format_version == 3
                    && sha.len() == 64
                    && sha.bytes().all(|b| b.is_ascii_hexdigit())
                    && sha == &sha.to_ascii_lowercase()
                    && u.physical_file_count
                        .is_some_and(|n| n > 0 && n <= MAX_PACKAGE_ENTRIES)
                    && u.physical_total_bytes
                        .is_some_and(|n| n <= MAX_PACKAGE_BYTES),
                "invalid packed snapshot receipt"
            );
        }
        ensure!(
            u.inventory_sha256.len() == 64
                && u.inventory_sha256.bytes().all(|b| b.is_ascii_hexdigit())
                && u.inventory_sha256 == u.inventory_sha256.to_ascii_lowercase(),
            "invalid snapshot digest"
        );
    }
    let actual = current_records(path)?.into_iter().collect::<BTreeSet<_>>();
    ensure!(ids == actual, "snapshot catalog/unit directories mismatch");
    let root_entries = fs::read_dir(path)?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<BTreeSet<_>>>()?;
    let mut expected_entries = BTreeSet::from(["catalog.json".to_string(), "units".to_string()]);
    ensure!(
        catalog.format_version != 1 || catalog.organization.is_empty(),
        "legacy snapshot cannot declare organization"
    );
    if !catalog.organization.is_empty() {
        expected_entries.insert("organization".into());
        ensure!(
            organization::inventory(path)? == catalog.organization,
            "snapshot organization inventory mismatch"
        );
        let mut files = Vec::new();
        collect_source_files(path, &path.join("organization"), &mut files)?;
        ensure!(
            files
                .into_iter()
                .map(|(rel, _)| rel)
                .collect::<BTreeSet<_>>()
                == catalog
                    .organization
                    .iter()
                    .map(|f| f.relative_path.clone())
                    .collect::<BTreeSet<_>>(),
            "snapshot organization contains undeclared files"
        );
    }
    ensure!(
        catalog.format_version == 3 || catalog.organization_control.is_empty(),
        "old snapshot cannot declare organization control"
    );
    if !catalog.organization_control.is_empty() {
        expected_entries.insert("organization-control".into());
        ensure!(
            organization::retained_inventory(path)? == catalog.organization_control,
            "snapshot organization control inventory mismatch"
        );
        let mut files = Vec::new();
        collect_source_files(path, &path.join("organization-control"), &mut files)?;
        ensure!(
            files
                .into_iter()
                .map(|(rel, _)| rel)
                .collect::<BTreeSet<_>>()
                == catalog
                    .organization_control
                    .iter()
                    .map(|f| f.relative_path.clone())
                    .collect(),
            "snapshot organization control contains undeclared files"
        );
    }
    ensure!(
        root_entries == expected_entries,
        "snapshot contains undeclared root entries"
    );
    Ok(catalog)
}
pub fn verify_library_snapshot(path: &Path) -> Result<LibrarySnapshotCatalog> {
    let catalog = read_catalog(path)?;
    for record in &catalog.units {
        verify_snapshot_unit(path, record)?;
    }
    Ok(catalog)
}
fn make_stage(dest: &Path) -> Result<(Stage, PathBuf)> {
    ensure!(
        !dest.exists(),
        "destination already exists; never replace a library"
    );
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    checked_dir(&parent)?;
    let stage = Stage {
        path: parent.join(format!(".lit-library-{}", Uuid::new_v4())),
    };
    fs::create_dir(&stage.path)?;
    fs::create_dir(stage.path.join("units"))?;
    Ok((stage, parent))
}
fn copy_verified_unit(
    source: &Path,
    dest: &Path,
    files: &BTreeMap<String, StoredFile>,
    expected: &SnapshotUnit,
) -> Result<()> {
    fs::create_dir(dest)?;
    if unit_pack::is_packed(source) {
        unit_pack::copy_physical(source, dest, files)?;
    } else {
        for (rel, f) in files {
            ensure!(
                copy_unit_file(dest, rel, source, rel)? == *f,
                "source unit changed during copy"
            );
        }
    }
    let (m, copied) = verify_directory(dest)?;
    ensure!(
        unit_record(dest, &m, &copied)? == *expected,
        "copied snapshot unit differs"
    );
    sync_tree_directories(dest)?;
    Ok(())
}
/// Same authoritative exporter for a held Core writer and a reviewed existing
/// library inspected under its existing writer lock without opening the index.
pub(crate) fn export_snapshot_at(root: &Path, dest: &Path) -> Result<LibrarySnapshotCatalog> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure!(
        !fs::canonicalize(parent)?.starts_with(root),
        "snapshot destination must be outside source library"
    );
    let (stage, parent) = make_stage(dest)?;
    let organization_control = organization::retained_inventory(root)?;
    let mut catalog = LibrarySnapshotCatalog {
        format: SNAPSHOT_MAGIC.into(),
        format_version: if organization_control.is_empty() {
            SNAPSHOT_VERSION
        } else {
            3
        },
        snapshot_id: Uuid::new_v4().to_string(),
        created_unix_seconds: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        units: vec![],
        organization: organization::inventory(root)?,
        organization_control,
    };
    organization::copy_history(root, &stage.path, &catalog.organization)?;
    organization::copy_retained(root, &stage.path, &catalog.organization_control)?;
    for id in current_records(root)? {
        let source = root.join("units").join(&id);
        let (m, files) = verify_directory(&source)?;
        ensure!(m.id == id, "unit identity mismatch");
        let record = unit_record(&source, &m, &files)?;
        if record.physical_inventory_sha256.is_some() {
            catalog.format_version = 3;
        }
        copy_verified_unit(&source, &stage.path.join("units").join(id), &files, &record)?;
        catalog.units.push(record);
    }
    write_json_new(&stage.path.join("catalog.json"), &catalog)?;
    sync_tree_directories(&stage.path)?;
    ensure!(!dest.exists(), "snapshot destination exists");
    crate::library_transfer::publish_new_directory(&stage.path, dest)?;
    sync_dir(&parent)?;
    Ok(catalog)
}
impl Library {
    /// A full-library portable directory snapshot, frozen by this Library's exclusive
    /// writer lock. Includes all finalized history and tombstones, not device secrets,
    /// caches, credentials, SQLite or unpublished staging files.
    pub fn export_library_snapshot(&self, dest: &Path) -> Result<LibrarySnapshotCatalog> {
        export_snapshot_at(&self.root, dest)
    }
    /// All-or-nothing restore to a new directory. A damaged snapshot or failed index
    /// creation leaves the requested destination absent. Original snapshot unchanged.
    pub fn restore_snapshot_new(snapshot: &Path, dest: &Path) -> Result<LibraryRestoreReport> {
        let catalog = read_catalog(snapshot)?;
        let (stage, parent) = make_stage(dest)?;
        for record in &catalog.units {
            let (_, files) = verify_snapshot_unit(snapshot, record)?;
            copy_verified_unit(
                &snapshot.join("units").join(&record.id),
                &stage.path.join("units").join(&record.id),
                &files,
                record,
            )?;
        }
        organization::copy_history(snapshot, &stage.path, &catalog.organization)?;
        organization::copy_retained(snapshot, &stage.path, &catalog.organization_control)?;
        // Build from authoritative units, never import a SQLite file from backup.
        {
            let lib = Library::open(&stage.path)?;
            ensure!(
                lib.warnings().is_empty(),
                "restored library index contains warnings"
            );
            lib.verify_index()?;
        }
        sync_tree_directories(&stage.path)?;
        ensure!(!dest.exists(), "library destination exists");
        crate::library_transfer::publish_new_directory(&stage.path, dest)?;
        sync_dir(&parent)?;
        Ok(LibraryRestoreReport {
            snapshot_id: catalog.snapshot_id,
            installed_or_advanced: catalog.units.into_iter().map(|u| u.id).collect(),
            organization_restored: !catalog.organization.is_empty(),
            ..Default::default()
        })
    }
    /// Restore or fast-forward only compatible units after verifying the entire
    /// snapshot. Conflicts and local-only units remain untouched; no destructive reset.
    pub fn restore_snapshot_into(&mut self, snapshot: &Path) -> Result<LibraryRestoreReport> {
        let catalog = verify_library_snapshot(snapshot)?;
        let incoming = catalog
            .units
            .iter()
            .map(|u| u.id.clone())
            .collect::<BTreeSet<_>>();
        let mut report = LibraryRestoreReport {
            snapshot_id: catalog.snapshot_id,
            local_only: current_records(&self.root)?
                .into_iter()
                .filter(|id| !incoming.contains(id))
                .collect(),
            ..Default::default()
        };
        match organization::restore_history(snapshot, self, &catalog.organization) {
            Ok(restored) => report.organization_restored = restored,
            Err(e) => report.organization_conflict = Some(format!("{e:#}")),
        }
        // Keep all validated remote provenance even if local organization
        // conflicts. The live revision is never overwritten by this copy.
        if let Err(e) =
            organization::copy_retained(snapshot, self.root(), &catalog.organization_control)
        {
            let prior = report.organization_conflict.take();
            report.organization_conflict = Some(match prior {
                Some(p) => format!("{p}; control retention: {e:#}"),
                None => format!("control retention: {e:#}"),
            });
        }
        for record in catalog.units {
            let already = if let Ok(current) = self.load(&record.id) {
                if let Ok(info) = self.unit_inventory(&record.id, false) {
                    let digest = hex::encode(Sha256::digest(serde_json::to_vec(&info)?));
                    current.revision == record.revision && digest == record.inventory_sha256
                } else {
                    false
                }
            } else {
                false
            };
            match self.recover_unit_expected(&snapshot.join("units").join(&record.id), &record.id) {
                Ok(id) if already => report.unchanged.push(id),
                Ok(id) => report.installed_or_advanced.push(id),
                Err(e) => {
                    report.conflicts.insert(record.id, format!("{e:#}"));
                }
            }
        }
        Ok(report)
    }
}
