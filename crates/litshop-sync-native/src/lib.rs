//! Adapter between the protocol-only sync coordinator and the authoritative native
//! library. Owns a borrowed exclusive Core writer, never writes SQLite directly.
//! The device identity and transaction journal are neither unit data nor backup data.
pub mod recovery_history;
use anyhow::{anyhow, ensure, Context, Result};
use litshop_core::{Library, StoredFile, UnitManifest};
use litshop_sync::{DirectoryManifest, InventoryFile};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_MANIFEST: u64 = 64 * 1024 * 1024;
const DEVICE_FORMAT: &str = "lit-device-sync-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceIdentity {
    format: String,
    id: String,
}
fn canonical_id(id: &str) -> Result<()> {
    ensure!(
        Uuid::parse_str(id)?.to_string() == id,
        "invalid native UUID"
    );
    Ok(())
}
fn checked_dir(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "invalid or linked directory: {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "directory cannot be a reparse point"
        );
    }
    Ok(())
}
fn checked_file(path: &Path, cap: u64) -> Result<Vec<u8>> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() <= cap,
        "invalid, linked or oversized file: {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "file cannot be a reparse point"
        );
    }
    let data = fs::read(path)?;
    ensure!(data.len() as u64 == m.len(), "file changed during read");
    Ok(data)
}
fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    checked_dir(path)
}
fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        File::open(path)?.sync_all()?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}
/// Bind maintenance journals to the selected wire mode and the exact public
/// plaintext library identity; preserve existing encrypted journal names.
pub fn maintenance_server_identity(base_url: &str, key: &dyn litshop_sync::WireKey) -> String {
    match key.encoding() {
        litshop_sync::WireEncoding::Encrypted(_) => base_url.to_owned(),
        litshop_sync::WireEncoding::Plaintext(token) => format!(
            "{}/lit-plaintext-v1/#{}",
            base_url.trim_end_matches('/'),
            token.library_id()
        ),
    }
}

/// A stable private encrypted-protocol-journal location for a reviewed
/// compaction plan. No credentials, plaintext unit metadata or sync authority
/// are stored here; the protocol binds the actual journal to the unit/server/key.
/// The plan digest makes independent approvals/journals noncolliding.
pub fn unit_compaction_journal(
    library: &Library,
    approved: &litshop_sync::UnitCompactionPlan,
    server: &str,
) -> Result<PathBuf> {
    canonical_id(&approved.unit_id)?;
    canonical_id(&approved.directory_plan_id)?;
    if let Some(generation) = &approved.storage_generation {
        canonical_id(generation)?;
    }
    // Maintenance can be the first sync action in a native library. Create
    // the device identity before any journal so later coordinator startup
    // does not mistake the maintenance directory for lost baseline identity.
    let (_, state) = device_identity(library.root())?;
    let compaction = state.join("compaction");
    private_dir(&compaction)?;
    sync_parent(&state)?;
    let encoded = serde_json::to_vec(approved)?;
    ensure!(
        encoded.len() <= MAX_MANIFEST as usize,
        "reviewed compaction plan too large"
    );
    let mut hash = Sha256::new();
    hash.update(b"lit-native-compaction-plan-v1");
    hash.update((server.len() as u64).to_be_bytes());
    hash.update(server.as_bytes());
    hash.update(&encoded);
    let name = format!("{}-{}", approved.unit_id, hex::encode(hash.finalize()));
    Ok(compaction.join(format!("{name}.enc")))
}

/// Reclaim approvals require a separate durable journal. Do not use the phase A
/// journal or a backup directory as the mutable working location. Every exact
/// serialized plan gets its own identity, bound to the server by the protocol.
pub fn unit_reclaim_journal(
    library: &Library,
    approved: &litshop_sync::UnitReclaimPlan,
    server: &str,
) -> Result<PathBuf> {
    canonical_id(&approved.unit_id)?;
    let (_, state) = device_identity(library.root())?;
    let reclamation = state.join("reclamation");
    private_dir(&reclamation)?;
    sync_parent(&state)?;
    let encoded = serde_json::to_vec(approved)?;
    ensure!(
        encoded.len() <= MAX_MANIFEST as usize,
        "reviewed reclaim plan too large"
    );
    let mut hash = Sha256::new();
    hash.update(b"lit-native-reclaim-plan-v1");
    hash.update((server.len() as u64).to_be_bytes());
    hash.update(server.as_bytes());
    hash.update(&encoded);
    Ok(reclamation.join(format!(
        "{}-{}.enc",
        approved.unit_id,
        hex::encode(hash.finalize())
    )))
}

/// Dedicated per-approval encrypted protocol journal for direct-container
/// copy/reclaim. Deliberately separate from the legacy compaction/reclaim
/// namespaces and the independent backup; server + exact plan determine identity.
pub fn direct_container_journal<T: Serialize>(
    library: &Library,
    unit_id: &str,
    approved: &T,
    server: &str,
    reclaim: bool,
) -> Result<PathBuf> {
    canonical_id(unit_id)?;
    let (_, state) = device_identity(library.root())?;
    let operation = if reclaim {
        "direct-reclaim"
    } else {
        "direct-consolidate"
    };
    let directory = state.join(operation);
    private_dir(&directory)?;
    sync_parent(&state)?;
    let encoded = serde_json::to_vec(approved)?;
    ensure!(
        encoded.len() <= MAX_MANIFEST as usize,
        "reviewed direct plan too large"
    );
    let mut hash = Sha256::new();
    hash.update(b"lit-native-direct-container-plan-v1");
    hash.update((operation.len() as u64).to_be_bytes());
    hash.update(operation.as_bytes());
    hash.update((server.len() as u64).to_be_bytes());
    hash.update(server.as_bytes());
    hash.update((encoded.len() as u64).to_be_bytes());
    hash.update(encoded);
    Ok(directory.join(format!("{}-{}.enc", unit_id, hex::encode(hash.finalize()))))
}

/// Dedicated journal for an exactly reviewed combined copy-only transaction.
/// Source reclaim remains a separately approved, backed-up operation.
pub fn combined_maintenance_journal(
    library: &Library,
    approved: &litshop_sync::CombinedMaintenancePlan,
    server: &str,
) -> Result<PathBuf> {
    ensure!(
        approved.direct.unit_id == approved.unit_id && approved.legacy.unit_id == approved.unit_id,
        "combined plan unit IDs differ"
    );
    combined_journal_for(library, &approved.unit_id, approved, server)
}
fn combined_journal_for<T: Serialize>(
    library: &Library,
    unit_id: &str,
    approved: &T,
    server: &str,
) -> Result<PathBuf> {
    canonical_id(unit_id)?;
    let (_, state) = device_identity(library.root())?;
    let directory = state.join("combined-maintenance");
    private_dir(&directory)?;
    sync_parent(&state)?;
    let encoded = serde_json::to_vec(approved)?;
    ensure!(
        encoded.len() <= MAX_MANIFEST as usize,
        "reviewed combined plan too large"
    );
    let mut hash = Sha256::new();
    hash.update(b"lit-native-combined-maintenance-plan-v1");
    hash.update((server.len() as u64).to_be_bytes());
    hash.update(server.as_bytes());
    hash.update((encoded.len() as u64).to_be_bytes());
    hash.update(encoded);
    Ok(directory.join(format!("{}-{}.enc", unit_id, hex::encode(hash.finalize()))))
}

/// Require a separately stored backup, rather than a new file inside the live
/// native library (which would not survive loss of that library). Independently
/// managed storage is still the operator's responsibility; this check is a
/// local path separation, not a different-device guarantee.
pub fn independent_reclaim_location(library_root: &Path, target: &Path) -> Result<PathBuf> {
    let root = library_root.canonicalize()?;
    let canonical = match fs::symlink_metadata(target) {
        Ok(_) => {
            checked_dir(target)?;
            target.canonicalize()?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let name = target
                .file_name()
                .context("backup destination must name a directory")?;
            let parent = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            parent.canonicalize()?.join(name)
        }
        Err(e) => return Err(e.into()),
    };
    ensure!(!canonical.starts_with(&root) && !root.starts_with(&canonical),
        "reclaim backup or restored revision must be outside and separate from the live native library");
    Ok(canonical)
}
fn device_identity(library_root: &Path) -> Result<(String, PathBuf)> {
    let state = library_root.join("device-sync");
    private_dir(&state)?;
    let file = state.join("identity.json");
    match fs::symlink_metadata(&file) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // Missing identity with retained state means recovery is needed, not
            // a fresh device or permission to forget an interrupted transaction.
            ensure!(fs::read_dir(&state)?.next().transpose()?.is_none(),"sync identity lost while device state exists; preserve state and recover explicitly");
            let identity = DeviceIdentity {
                format: DEVICE_FORMAT.into(),
                id: Uuid::new_v4().to_string(),
            };
            let mut temporary = tempfile::NamedTempFile::new_in(&state)?;
            temporary.write_all(&serde_json::to_vec_pretty(&identity)?)?;
            temporary.as_file().sync_all()?;
            temporary
                .persist_noclobber(&file)
                .context("publish new sync-device identity")?;
            sync_parent(&state)?;
            sync_parent(library_root)?;
        }
        Err(e) => return Err(e.into()),
    }
    let identity: DeviceIdentity = serde_json::from_slice(&checked_file(&file, 4096)?)?;
    ensure!(
        identity.format == DEVICE_FORMAT,
        "unsupported sync device identity format"
    );
    canonical_id(&identity.id)?;
    Ok((identity.id, state))
}
fn manifest_revision(path: &str) -> Option<u64> {
    let number = path
        .strip_prefix("revisions/")?
        .strip_suffix("/manifest.json")?;
    if number.len() != 20 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let revision = number.parse::<u64>().ok()?;
    (revision > 0).then_some(revision)
}
fn latest_inventory(inventory: &[InventoryFile]) -> Result<(&InventoryFile, u64)> {
    let mut revisions = BTreeMap::new();
    for f in inventory {
        if let Some(revision) = manifest_revision(&f.relative_path) {
            ensure!(
                revisions.insert(revision, f).is_none(),
                "duplicate remote revision path"
            );
        }
    }
    let (revision, record) = revisions.last_key_value().ok_or_else(|| {
        anyhow!("authenticated remote inventory contains no valid native revision")
    })?;
    ensure!(
        revisions.len() as u64 == *revision,
        "remote revision sequence has gaps"
    );
    Ok((*record, *revision))
}
fn stored_inventory(input: &[InventoryFile]) -> Vec<StoredFile> {
    input
        .iter()
        .map(|f| StoredFile {
            relative_path: f.relative_path.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect()
}
fn manifests_equal(actual: &[StoredFile], remote: &[InventoryFile]) -> bool {
    let actual_map = actual
        .iter()
        .map(|f| (&f.relative_path, (&f.sha256, f.size)))
        .collect::<BTreeMap<_, _>>();
    let remote_map = remote
        .iter()
        .map(|f| (&f.relative_path, (&f.sha256, f.size)))
        .collect::<BTreeMap<_, _>>();
    actual_map.len() == actual.len() && remote_map.len() == remote.len() && actual_map == remote_map
}

fn transport_inventory(info: litshop_core::UnitDirectoryInfo) -> Vec<InventoryFile> {
    info.files
        .into_iter()
        .map(|f| InventoryFile {
            relative_path: f.relative_path,
            size: f.size,
            sha256: f.sha256,
        })
        .collect()
}
fn ordinary_id(id: &str) -> Result<()> {
    canonical_id(id)?;
    ensure!(
        id != litshop_sync::ORGANIZATION_CONTROL_UNIT_ID,
        "reserved organization control is not a literature item"
    );
    Ok(())
}
fn packed_inventory_shape(inventory: &[InventoryFile]) -> Result<bool> {
    let meta = inventory
        .iter()
        .filter(|f| f.relative_path == "unit.meta")
        .count();
    let head = inventory
        .iter()
        .filter(|f| f.relative_path == "unit.head")
        .count();
    let legacy = inventory
        .iter()
        .any(|f| f.relative_path == "unit.json" || manifest_revision(&f.relative_path).is_some());
    ensure!(
        (meta == 0 && head == 0) || (meta == 1 && head == 1 && !legacy),
        "mixed/invalid native packed inventory"
    );
    Ok(meta == 1)
}
/// The protocol has already validated the authenticated relative paths;
/// native preflight repeats the filesystem boundary and refuses links.
fn safe_stage_file(root: &Path, rel: &str) -> Result<PathBuf> {
    ensure!(
        !rel.is_empty() && !rel.contains('\\') && !rel.contains(':') && !rel.starts_with('/'),
        "invalid candidate path"
    );
    let mut path = root.to_path_buf();
    checked_dir(root)?;
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        ensure!(
            !part.is_empty() && part != "." && part != ".." && !part.chars().any(char::is_control),
            "invalid candidate component"
        );
        path.push(part);
        if parts.peek().is_some() {
            checked_dir(&path)?;
        }
    }
    let m = fs::symlink_metadata(&path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink(),
        "candidate is not ordinary file"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(m.file_attributes() & 0x400 == 0, "candidate reparse point");
    }
    Ok(path)
}
fn verify_exact_file(path: &Path, expected: &InventoryFile) -> Result<()> {
    let m = fs::symlink_metadata(path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() == expected.size,
        "candidate file length differs"
    );
    let mut f = fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut read = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        read = read
            .checked_add(n as u64)
            .context("candidate length overflow")?;
        ensure!(read <= expected.size, "candidate grew while reading");
        sha.update(&buf[..n]);
    }
    ensure!(
        read == expected.size && hex::encode(sha.finalize()) == expected.sha256,
        "candidate file digest differs"
    );
    Ok(())
}
fn organization_control_file(stage: &Path) -> Result<PathBuf> {
    checked_dir(stage)?;
    ensure!(
        fs::read_dir(stage)?.count() == 1,
        "organization control contains unexpected files"
    );
    safe_stage_file(stage, "organization.control")
}
/// Derive the legacy tombstone flag only from the authenticated newest raw
/// native manifest in a freshly staged candidate.
pub fn legacy_stage_tombstone(stage: &Path, inventory: &[InventoryFile]) -> Result<bool> {
    let (f, revision) = latest_inventory(inventory)?;
    let bytes = checked_file(&safe_stage_file(stage, &f.relative_path)?, MAX_MANIFEST)?;
    ensure!(
        bytes.len() as u64 == f.size && hex::encode(Sha256::digest(&bytes)) == f.sha256,
        "legacy candidate latest manifest digest differs"
    );
    let m: UnitManifest = serde_json::from_slice(&bytes)?;
    ensure!(m.revision == revision, "legacy candidate revision differs");
    Ok(m.deleted)
}
fn check_head(
    root: &Path,
    file: &InventoryFile,
    revision: u64,
    id: &str,
    deleted: bool,
) -> Result<UnitManifest> {
    canonical_id(id)?;
    checked_dir(root)?;
    checked_dir(&root.join("revisions"))?;
    checked_dir(&root.join("revisions").join(format!("{revision:020}")))?;
    let bytes = checked_file(&root.join(&file.relative_path), MAX_MANIFEST)?;
    ensure!(
        bytes.len() as u64 == file.size && hex::encode(Sha256::digest(&bytes)) == file.sha256,
        "latest remote manifest hash/size mismatch"
    );
    let manifest: UnitManifest = serde_json::from_slice(&bytes)?;
    ensure!(manifest.id==id && manifest.revision==revision && manifest.deleted==deleted,"catalog and native latest manifest disagree on ID/revision/tombstone; no local change applied");
    Ok(manifest)
}

/// Archive a device-local sync journal and identity without changing any native
/// unit, remote catalog, or immutable remote revision. Never delete retained
/// transactions. Caller must explicitly review/abandon any active transaction.
/// Fresh identity is generated only on next normal open.
pub fn archive_device_state(library: &mut Library, expected_identity: &str) -> Result<PathBuf> {
    let (identity, state) = device_identity(library.root())?;
    ensure!(
        identity == expected_identity,
        "device sync identity changed; view status before reset"
    );
    let archive_root = library.root().join("device-sync-archives");
    private_dir(&archive_root)?;
    let destination = archive_root.join(format!("{}-{}", identity, Uuid::new_v4()));
    ensure!(!destination.exists(), "archive destination already exists");
    fs::rename(&state, &destination).context("archive retained device sync journal")?;
    sync_parent(&archive_root)?;
    sync_parent(library.root())?;
    Ok(destination)
}

pub struct NativeSyncLibrary<'a> {
    library: &'a mut Library,
    identity: String,
    state: PathBuf,
}
impl<'a> NativeSyncLibrary<'a> {
    pub fn new(library: &'a mut Library) -> Result<Self> {
        let (identity, state) = device_identity(library.root())?;
        ensure!(
            library.warnings().is_empty()
                || library.projection_has_only_verified_derived_source_warnings()?,
            "local library has integrity/index warnings; recover before synchronizing"
        );
        Ok(Self {
            library,
            identity,
            state,
        })
    }
    pub fn state_dir(&self) -> PathBuf {
        self.state.clone()
    }
    pub fn identity(&self) -> &str {
        &self.identity
    }
    /// Check local provenance for offline review; actual execution also
    /// refreshes and authenticates the remote/device transaction state.
    pub fn validate_local_organization_preview(
        &self,
        preview: &litshop_sync::LibrarySyncPreview,
    ) -> Result<()> {
        use litshop_sync::SyncLibrary;
        ensure!(
            preview.library_identity_sha256
                == hex::encode(Sha256::digest(self.identity.as_bytes())),
            "preview belongs to another native library"
        );
        ensure!(
            preview.metadata.as_ref().and_then(|m| m.local.as_ref())
                == self.read_library_metadata()?.as_ref(),
            "local organization changed; refresh sync preview"
        );
        ensure!(
            preview.pending_transaction_id.is_none(),
            "resume pending sync before merge"
        );
        Ok(())
    }
    fn prevalidate_remote_head(
        &self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
        sparse: bool,
    ) -> Result<()> {
        let (file, revision) = latest_inventory(inventory)?;
        // Sparse transfer intentionally omits unchanged bytes. Only use the
        // current native manifest if the staged latest file is genuinely absent.
        let stage_path = stage.join(&file.relative_path);
        match fs::symlink_metadata(&stage_path) {
            Ok(_) => check_head(stage, file, revision, id, expected_tombstone).map(|_| ()),
            Err(e) if e.kind() == ErrorKind::NotFound && sparse => {
                let local = self.library.unit_path(id)?;
                check_head(&local, file, revision, id, expected_tombstone).map(|_| ())
            }
            Err(e) => Err(e).context("missing staged native latest manifest"),
        }
    }
}

/// Canonical transport wrapper: local revision counters are intentionally absent.
pub fn encode_organization(
    snapshot: &litshop_core::OrganizationSnapshot,
) -> Result<litshop_sync::LibraryMetadataSnapshot> {
    let canonical = litshop_core::canonical_organization_snapshot(snapshot)?;
    let value = litshop_sync::LibraryMetadataSnapshot {
        format_version: 1,
        content: serde_json::to_value(&canonical)?,
    };
    value.validate()?;
    Ok(value)
}
pub fn decode_organization(
    value: &litshop_sync::LibraryMetadataSnapshot,
) -> Result<litshop_core::OrganizationSnapshot> {
    value.validate()?;
    let snapshot: litshop_core::OrganizationSnapshot = serde_json::from_value(value.content.clone())
        .context("invalid native organization metadata")?;
    let canonical = litshop_core::canonical_organization_snapshot(&snapshot)?;
    ensure!(
        serde_json::to_value(&canonical)? == value.content,
        "remote organization metadata is not canonical"
    );
    Ok(canonical)
}

/// Pure native semantic review of the exact authenticated sync-preview content.
/// The protocol coordinator independently reloads the current authenticated
/// preview before it accepts an approval. No remote data is changed here.
fn organization_merge_inputs(
    preview: &litshop_sync::LibrarySyncPreview,
) -> Result<(
    &litshop_sync::LibraryMetadataPreview,
    Option<litshop_core::OrganizationSnapshot>,
    litshop_core::OrganizationSnapshot,
    litshop_core::OrganizationSnapshot,
)> {
    ensure!(
        preview.pending_transaction_id.is_none(),
        "resume pending sync before merge"
    );
    let m = preview
        .metadata
        .as_ref()
        .context("missing organization metadata preview")?;
    ensure!(
        m.action == litshop_sync::SyncAction::Conflict,
        "organization is not conflicted"
    );
    let base = m.base.as_ref().map(decode_organization).transpose()?;
    let local = decode_organization(m.local.as_ref().context("unknown local organization")?)?;
    let remote = decode_organization(m.remote.as_ref().context("unknown remote organization")?)?;
    Ok((m, base, local, remote))
}

pub fn preview_organization_merge(
    preview: &litshop_sync::LibrarySyncPreview,
    choices: &BTreeMap<String, litshop_core::OrganizationMergeChoice>,
) -> Result<litshop_core::OrganizationMergePreview> {
    let (_, base, local, remote) = organization_merge_inputs(preview)?;
    litshop_core::preview_organization_merge_with_choices(base.as_ref(), &local, &remote, choices)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OrganizationMergeProof {
    format: String,
    preview: litshop_core::OrganizationMergePreview,
    choices: BTreeMap<String, litshop_core::OrganizationMergeChoice>,
}

/// Produce an approval only from an exactly reviewed native preview and
/// complete explicit choices. The protocol stores and replays this proof;
/// changing the proposed target JSON is not a way to approve arbitrary edits.
pub fn approve_organization_merge(
    preview: &litshop_sync::LibrarySyncPreview,
    reviewed: &litshop_core::OrganizationMergePreview,
    choices: &BTreeMap<String, litshop_core::OrganizationMergeChoice>,
) -> Result<litshop_sync::MetadataMergeApproval> {
    let (m, base, local, remote) = organization_merge_inputs(preview)?;
    ensure!(
        &reviewed.choices == choices && reviewed.candidate.is_some(),
        "review final organization preview with every choice before approving"
    );
    let merged =
        litshop_core::resolve_organization_merge(reviewed, base.as_ref(), &local, &remote, choices)?;
    Ok(litshop_sync::MetadataMergeApproval {
        base_sha256: m
            .base
            .as_ref()
            .map(litshop_sync::library_metadata_sha256)
            .transpose()?,
        local_sha256: litshop_sync::library_metadata_sha256(
            m.local.as_ref().context("local metadata missing")?,
        )?,
        remote_sha256: litshop_sync::library_metadata_sha256(
            m.remote.as_ref().context("remote metadata missing")?,
        )?,
        target: encode_organization(&merged)?,
        proof: serde_json::to_value(OrganizationMergeProof {
            format: "lit-organization-merge-v1".into(),
            preview: reviewed.clone(),
            choices: choices.clone(),
        })?,
    })
}

// The native authority may be inspected and restored without a valid device
// identity, coordinator baseline, or upload journal. Share these checks between
// normal sync and independent receive-only recovery; the latter deliberately
// never opens or creates the device-sync directory.
fn authoritative_transport_descriptor(library: &Library, id: &str) -> Result<Option<litshop_sync::UnitTransportDescriptor>> {
    ordinary_id(id)?;
    if !library.is_unit_packed(id)? {
        return Ok(None);
    }
    let manifest = library.load(id)?;
    Ok(Some(litshop_sync::UnitTransportDescriptor {
        kind: litshop_sync::UnitTransportKind::PackedV2,
        tombstone: manifest.deleted,
    }))
}

fn local_authoritative_unit(library: &Library, id: &str) -> Result<Option<litshop_sync::LocalUnitState>> {
    ordinary_id(id)?;
    let root = library.root().join("units").join(id);
    match fs::symlink_metadata(&root) {
        Ok(_) => checked_dir(&root)?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let info = if library.is_unit_packed(id)? {
        library.unit_pack_inventory(id, false)?
    } else {
        library.unit_inventory(id, false)?
    };
    let m = library.load(id)?;
    ensure!(
        info.revision == m.revision && info.id == m.id,
        "native projection and immutable unit history differ"
    );
    Ok(Some(litshop_sync::LocalUnitState {
        unit_id: id.into(),
        tombstone: m.deleted,
        inventory: transport_inventory(info),
    }))
}

/// Independent receive accepts existing authority by exact physical
/// verification, never by a disposable projection row. The caller has already
/// authenticated the remote manifest and must fence HEAD again before repair.
fn verified_independent_local(
    library: &Library,
    id: &str,
) -> Result<Option<(litshop_core::UnitManifest, Vec<InventoryFile>, Option<litshop_sync::UnitTransportDescriptor>)>> {
    ordinary_id(id)?;
    let root = library.root().join("units").join(id);
    match fs::symlink_metadata(&root) {
        Ok(_) => checked_dir(&root)?,
        Err(e) if e.kind()==ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let (head, info, transport) = if library.is_unit_packed(id)? {
        let info = library.unit_pack_inventory(id,true)?;
        let head = litshop_core::inspect_unit_pack_head(&root)?;
        let descriptor = litshop_sync::UnitTransportDescriptor {
            kind: litshop_sync::UnitTransportKind::PackedV2,
            tombstone: head.deleted,
        };
        (head,info,Some(descriptor))
    } else {
        // A legacy unit has no typed tombstone flag. Verify all actual
        // history/resources, and inspect the immutable latest native head.
        let info = library.unit_inventory(id,true)?;
        let head = litshop_core::inspect_unit_head(&root)?;
        (head,info,None)
    };
    ensure!(head.id==id && info.id==id && head.revision==info.revision,
        "verified local authority identity changed");
    Ok(Some((head,transport_inventory(info),transport)))
}
fn recover_full_authoritative_unit(
    library: &mut Library,
    id: &str,
    stage: &Path,
    inventory: &[InventoryFile],
    expected_tombstone: bool,
) -> Result<()> {
    ordinary_id(id)?;
    if packed_inventory_shape(inventory)? {
        let info = litshop_core::inspect_unit_pack_directory(stage)?;
        let head = litshop_core::inspect_unit_pack_head(stage)?;
        ensure!(info.id==id && manifests_equal(&info.files,inventory)
            && head.id==id && head.deleted==expected_tombstone,
            "packed full recovery candidate differs from authenticated identity/inventory/tombstone");
        ensure!(
            local_authoritative_unit(library, id)?.is_none(),
            "packed full recovery will not overwrite native unit"
        );
        library.recover_unit_pack_expected(stage, id)?;
        ensure!(
            library.load(id)?.deleted == expected_tombstone
                && manifests_equal(
                    &library.unit_pack_inventory(id, true)?.files,
                    inventory
                ),
            "recovered packed native tree differs"
        );
        return Ok(());
    }
    let (file, revision) = latest_inventory(inventory)?;
    check_head(stage, file, revision, id, expected_tombstone)?;
    let info = litshop_core::inspect_unit_directory(stage)?;
    ensure!(
        info.id == id && manifests_equal(&info.files, inventory),
        "full recovery stage differs from authenticated complete inventory"
    );
    ensure!(
        local_authoritative_unit(library, id)?.is_none(),
        "full recovery will not replace an existing local unit"
    );
    library.recover_unit_expected(stage, id)?;
    ensure!(
        library.load(id)?.deleted == expected_tombstone,
        "recovered tombstone mismatch"
    );
    Ok(())
}

impl litshop_sync::SyncLibrary for NativeSyncLibrary<'_> {
    fn library_identity(&self) -> Result<String> {
        Ok(self.identity.clone())
    }
    fn read_library_metadata(&self) -> Result<Option<litshop_sync::LibraryMetadataSnapshot>> {
        Ok(Some(encode_organization(
            &self.library.organization_snapshot()?,
        )?))
    }
    fn validate_library_metadata(&self, target: &litshop_sync::LibraryMetadataSnapshot) -> Result<()> {
        decode_organization(target).map(|_| ())
    }
    fn verify_metadata_merge(
        &self,
        base: Option<&litshop_sync::LibraryMetadataSnapshot>,
        local: &litshop_sync::LibraryMetadataSnapshot,
        remote: &litshop_sync::LibraryMetadataSnapshot,
        target: &litshop_sync::LibraryMetadataSnapshot,
        proof: &serde_json::Value,
    ) -> Result<()> {
        let proof: OrganizationMergeProof =
            serde_json::from_value(proof.clone()).context("invalid organization merge proof")?;
        ensure!(
            proof.format == "lit-organization-merge-v1",
            "unsupported organization merge proof"
        );
        ensure!(
            proof.preview.choices == proof.choices && proof.preview.candidate.is_some(),
            "merge proof does not contain a fully reviewed candidate"
        );
        let base = base.map(decode_organization).transpose()?;
        let local = decode_organization(local)?;
        let remote = decode_organization(remote)?;
        let merged = litshop_core::resolve_organization_merge(
            &proof.preview,
            base.as_ref(),
            &local,
            &remote,
            &proof.choices,
        )?;
        ensure!(
            &encode_organization(&merged)? == target,
            "organization merge target differs from replayed proof"
        );
        Ok(())
    }
    fn apply_library_metadata_merge(
        &mut self,
        base: Option<&litshop_sync::LibraryMetadataSnapshot>,
        expected_local: &litshop_sync::LibraryMetadataSnapshot,
        remote: &litshop_sync::LibraryMetadataSnapshot,
        target: &litshop_sync::LibraryMetadataSnapshot,
        proof: &serde_json::Value,
    ) -> Result<()> {
        // Replay the authenticated merge before placing any local journal
        // record, even after a lost local confirmation.
        self.verify_metadata_merge(base, expected_local, remote, target, proof)?;
        let proof: OrganizationMergeProof = serde_json::from_value(proof.clone())?;
        let base = base.map(decode_organization).transpose()?;
        let local = decode_organization(expected_local)?;
        let remote = decode_organization(remote)?;
        let revision = self.library.organization()?.revision;
        self.library.apply_organization_merge(
            revision,
            &proof.preview,
            base.as_ref(),
            &local,
            &remote,
            &proof.choices,
        )
    }
    fn apply_library_metadata(
        &mut self,
        expected_local: Option<&litshop_sync::LibraryMetadataSnapshot>,
        target: &litshop_sync::LibraryMetadataSnapshot,
    ) -> Result<()> {
        let old = decode_organization(
            expected_local.context("native app always has a known organization snapshot")?,
        )?;
        let new = decode_organization(target)?;
        self.library.apply_organization_snapshot(&old, &new)
    }
    fn prepare_organization_control(
        &self,
        reviewed: &litshop_sync::LibraryMetadataPreview,
        target: &litshop_sync::LibraryMetadataSnapshot,
        merge: Option<&litshop_sync::MetadataMergeApproval>,
        prior_control: Option<&Path>,
        stage: &Path,
    ) -> Result<Option<Vec<InventoryFile>>> {
        let target_wire = target;
        let target = decode_organization(target_wire)?;
        let prior = prior_control.map(organization_control_file).transpose()?;
        if !stage.exists() {
            fs::create_dir(stage)?;
        }
        checked_dir(stage)?;
        let output = stage.join("organization.control");
        let info = if let Some(approval) = merge {
            let proof: OrganizationMergeProof = serde_json::from_value(approval.proof.clone())?;
            ensure!(
                proof.format == "lit-organization-merge-v1"
                    && proof.preview.choices == proof.choices
                    && proof.preview.candidate.as_ref() == Some(&target),
                "organization control merge review differs"
            );
            let local_wire = reviewed
                .local
                .as_ref()
                .context("merge has no exact local organization")?;
            let remote_wire = reviewed
                .remote
                .as_ref()
                .context("merge has no exact remote organization")?;
            self.verify_metadata_merge(
                reviewed.base.as_ref(),
                local_wire,
                remote_wire,
                target_wire,
                &approval.proof,
            )?;
            let base = reviewed
                .base
                .as_ref()
                .map(decode_organization)
                .transpose()?;
            let local = decode_organization(local_wire)?;
            let remote = decode_organization(remote_wire)?;
            self.library.export_organization_control(
                &target,
                Some(litshop_core::OrganizationControlMergeRequest {
                    preview: &proof.preview,
                    base: base.as_ref(),
                    local: &local,
                    remote: &remote,
                    choices: &proof.choices,
                }),
                prior.as_deref(),
                &output,
            )?
        } else {
            self.library
                .export_organization_control(&target, None, prior.as_deref(), &output)?
        };
        organization_control_file(stage)?;
        ensure!(
            info.current == target,
            "organization control stage differs from authenticated target"
        );
        Ok(Some(vec![InventoryFile {
            relative_path: "organization.control".into(),
            size: info.size,
            sha256: info.sha256,
        }]))
    }
    fn retain_organization_control(
        &self,
        source: &Path,
        target: &litshop_sync::LibraryMetadataSnapshot,
    ) -> Result<()> {
        let expected = decode_organization(target)?;
        ensure!(
            self.library.organization_snapshot()? == expected,
            "local organization differs before control retention"
        );
        self.library
            .retain_organization_control(&organization_control_file(source)?, &expected)?;
        Ok(())
    }
    fn unit_transport_descriptor(&self, id: &str) -> Result<Option<litshop_sync::UnitTransportDescriptor>> {
        authoritative_transport_descriptor(self.library, id)
    }
    fn list_units(&self) -> Result<Vec<litshop_sync::LocalUnitState>> {
        let mut result = Vec::new();
        for id in self.library.list_unit_ids()? {
            result.push(self.local_unit(&id)?.ok_or_else(|| {
                anyhow!("projected native unit {id} is missing; recover before synchronizing")
            })?);
        }
        // Fail closed even if projection warnings did not include an unindexed
        // authoritative directory. Do not let enumeration become a deletion signal.
        let units = self.library.root().join("units");
        checked_dir(&units)?;
        let mut seen = std::collections::BTreeSet::new();
        for entry in fs::read_dir(&units)? {
            let entry = entry?;
            let id = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow!("non-UTF8 native unit path"))?;
            ordinary_id(&id)?;
            checked_dir(&entry.path())?;
            seen.insert(id);
        }
        let expected = result
            .iter()
            .map(|x| x.unit_id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(seen==expected,"authoritative unit directories differ from projected unit IDs; recover index before synchronization");
        Ok(result)
    }
    fn local_unit(&self, id: &str) -> Result<Option<litshop_sync::LocalUnitState>> {
        local_authoritative_unit(self.library, id)
    }
    fn unit_path(&self, id: &str) -> Result<PathBuf> {
        self.library.unit_path(id)
    }
    fn apply_sparse(
        &mut self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> Result<()> {
        ensure!(
            !packed_inventory_shape(inventory)?,
            "packed candidate requires verified packed append apply"
        );
        self.prevalidate_remote_head(id, stage, inventory, expected_tombstone, true)?;
        self.library
            .apply_unit_changes(id, stage, &stored_inventory(inventory))?;
        let info = self.library.unit_inventory(id, false)?;
        ensure!(
            manifests_equal(&info.files, inventory)
                && self.library.load(id)?.deleted == expected_tombstone,
            "applied native unit does not match authenticated inventory/tombstone"
        );
        Ok(())
    }
    fn apply_packed_sparse(
        &mut self,
        id: &str,
        stage: &Path,
        prior: &[InventoryFile],
        remote: &[InventoryFile],
        append_offsets: &BTreeMap<String, u64>,
        expected_tombstone: bool,
    ) -> Result<()> {
        ordinary_id(id)?;
        ensure!(
            packed_inventory_shape(prior)? && packed_inventory_shape(remote)?,
            "packed sparse application requires exact packed prior and remote"
        );
        let current = self.local_unit(id)?.context("packed prior missing")?;
        ensure!(
            manifests_equal(&stored_inventory(&current.inventory), prior),
            "native packed prior tree changed"
        );
        let local = self.library.unit_path(id)?;
        checked_dir(stage)?;
        let parent = stage.parent().context("packed candidate missing parent")?;
        checked_dir(parent)?;
        let rebuilt = tempfile::Builder::new()
            .prefix("packed-verified-")
            .tempdir_in(parent)?;
        let old = prior
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect::<BTreeMap<_, _>>();
        let next = remote
            .iter()
            .map(|f| (f.relative_path.as_str(), f))
            .collect::<BTreeMap<_, _>>();
        ensure!(
            old.len() == prior.len() && next.len() == remote.len(),
            "duplicate packed inventory path"
        );
        for (rel, offset) in append_offsets {
            ensure!(
                matches!(rel.as_str(), "unit.meta" | "unit.head"),
                "append offset on immutable resource"
            );
            ensure!(
                old.get(rel.as_str()).is_some_and(|f| f.size == *offset)
                    && next.get(rel.as_str()).is_some_and(|f| f.size > *offset),
                "invalid packed append offset"
            );
        }
        for (rel, expected) in &next {
            let changed = old.get(rel).is_none_or(|f| *f != *expected);
            let meta = matches!(*rel, "unit.meta" | "unit.head");
            if !changed && !meta {
                continue;
            } // don't read or copy unchanged media
              // Paths have already passed protocol validation. Check the source
              // before using the same relative name in our fresh private stage.
            let source = if changed {
                safe_stage_file(stage, rel)?
            } else {
                safe_stage_file(&local, rel)?
            };
            let dest = rebuilt.path().join(rel);
            if let Some(p) = dest.parent() {
                fs::create_dir_all(p)?;
            }
            if let Some(offset) = append_offsets.get(*rel) {
                let prior_file = old.get(rel).context("append prefix missing")?;
                let prior_path = safe_stage_file(&local, rel)?;
                verify_exact_file(&prior_path, prior_file)?;
                ensure!(
                    fs::metadata(&source)?.len() == expected.size - *offset,
                    "received append bytes differ in size"
                );
                let mut out = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dest)?;
                let mut prefix = fs::File::open(prior_path)?;
                let copied = std::io::copy(&mut (&mut prefix).take(*offset), &mut out)?;
                ensure!(copied == *offset, "packed prefix truncated during copy");
                std::io::copy(&mut fs::File::open(source)?, &mut out)?;
                out.sync_all()?;
            } else {
                verify_exact_file(&source, expected)?;
                // All these files are new resources or the bounded metadata
                // pair. Hardlink into our private stage if possible; never
                // modify either source. Core performs actual atomic install.
                if fs::hard_link(&source, &dest).is_err() {
                    let mut output = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&dest)?;
                    std::io::copy(&mut fs::File::open(source)?, &mut output)?;
                    output.sync_all()?;
                }
            }
            verify_exact_file(&dest, expected)?;
        }
        let head = litshop_core::inspect_unit_pack_head(rebuilt.path())?;
        ensure!(
            head.id == id && head.deleted == expected_tombstone,
            "packed sparse head differs from authenticated identity/tombstone"
        );
        self.library
            .apply_unit_pack_changes(id, rebuilt.path(), &stored_inventory(remote))?;
        let actual = self.library.unit_pack_inventory(id, false)?;
        ensure!(
            manifests_equal(&actual.files, remote)
                && self.library.load(id)?.deleted == expected_tombstone,
            "installed packed sparse tree differs from authenticated result"
        );
        Ok(())
    }
    fn recover_full(
        &mut self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> Result<()> {
        recover_full_authoritative_unit(self.library, id, stage, inventory, expected_tombstone)
    }
    fn adopt_merged(
        &mut self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> Result<()> {
        if packed_inventory_shape(inventory)? {
            let info = litshop_core::inspect_unit_pack_directory(stage)?;
            let head = litshop_core::inspect_unit_pack_head(stage)?;
            ensure!(
                info.id == id
                    && head.id == id
                    && head.deleted == expected_tombstone
                    && manifests_equal(&info.files, inventory),
                "packed merged candidate differs from authenticated tree/tombstone"
            );
            ensure!(
                self.local_unit(id)?.is_some(),
                "native divergent branch is required for adoption proof"
            );
            self.library
                .adopt_merged_unit_pack(id, stage, &stored_inventory(inventory))?;
            let actual = self.library.unit_pack_inventory(id, true)?;
            ensure!(
                manifests_equal(&actual.files, inventory)
                    && self.library.load(id)?.deleted == expected_tombstone,
                "packed canonical adoption differs from exact remote tree"
            );
            return Ok(());
        }
        self.prevalidate_remote_head(id, stage, inventory, expected_tombstone, false)?;
        let info = litshop_core::inspect_unit_directory(stage)?;
        ensure!(
            info.id == id && manifests_equal(&info.files, inventory),
            "merged canonical candidate differs from complete authenticated inventory"
        );
        ensure!(
            self.local_unit(id)?.is_some(),
            "local divergent branch is required for adoption proof"
        );
        self.library
            .adopt_merged_unit(id, stage, &stored_inventory(inventory))?;
        let actual = self.library.unit_inventory(id, true)?;
        ensure!(
            manifests_equal(&actual.files, inventory)
                && self.library.load(id)?.deleted == expected_tombstone,
            "canonical adoption does not equal exact remote tree"
        );
        Ok(())
    }
    fn verify_merged_push(
        &self,
        id: &str,
        remote: &DirectoryManifest,
        _approval: &litshop_sync::MergedPushApproval,
    ) -> Result<()> {
        ensure!(
            remote.unit_id == id,
            "remote merge provenance unit identity mismatch"
        );
        let inventory = remote
            .files
            .iter()
            .map(|f| InventoryFile {
                relative_path: f.relative_path.clone(),
                size: f.size,
                sha256: f.sha256.clone(),
            })
            .collect::<Vec<_>>();
        let (head, _) = latest_inventory(&inventory)?;
        let digest = litshop_core::unit_inventory_digest(&stored_inventory(&inventory))?;
        self.library
            .verify_merge_provenance_inventory(id, &head.sha256, Some(&digest))
    }
    fn verify_merged_packed_push(
        &self,
        id: &str,
        remote: &DirectoryManifest,
        remote_pack_stage: &Path,
        _approval: &litshop_sync::MergedPushApproval,
    ) -> Result<()> {
        ordinary_id(id)?;
        ensure!(
            remote.unit_id == id
                && remote
                    .transport
                    .as_ref()
                    .is_some_and(|d| d.kind == litshop_sync::UnitTransportKind::PackedV2),
            "packed merge proof candidate identity differs"
        );
        let physical = remote
            .files
            .iter()
            .map(|f| InventoryFile {
                relative_path: f.relative_path.clone(),
                size: f.size,
                sha256: f.sha256.clone(),
            })
            .collect::<Vec<_>>();
        ensure!(
            packed_inventory_shape(&physical)?,
            "remote packed merge inventory malformed"
        );
        for rel in ["unit.meta", "unit.head"] {
            let expected = physical
                .iter()
                .find(|f| f.relative_path == rel)
                .context("packed merge metadata missing")?;
            verify_exact_file(&safe_stage_file(remote_pack_stage, rel)?, expected)?;
        }
        let transport = litshop_core::inspect_unit_pack_transport_inventory(remote_pack_stage)?;
        let logical = litshop_core::inspect_unit_pack_logical_inventory(remote_pack_stage)?;
        let head = litshop_core::inspect_unit_pack_head(remote_pack_stage)?;
        ensure!(
            transport.id == id
                && logical.id == id
                && head.id == id
                && head.deleted == remote.transport.as_ref().unwrap().tombstone
                && manifests_equal(&transport.files, &physical),
            "packed physical and logical merge proofs differ"
        );
        let logical_wire = transport_inventory(logical);
        let (head_record, _) = latest_inventory(&logical_wire)?;
        let tree = litshop_core::unit_inventory_digest(&stored_inventory(&logical_wire))?;
        self.library
            .verify_merge_provenance_inventory(id, &head_record.sha256, Some(&tree))
    }
}

/// Read-only evidence available from verified ordinary unit manifests when
/// the independent organization-control authority is lost or incompatible.
/// A historical path is not the current collection definition. In particular,
/// a collection with no members, a subsequent rename, hierarchy changes and a
/// saved search cannot be inferred from ordinary unit records.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoricalMembershipGroup {
    /// Exact stable collection facet, usable with SearchQuery.collections
    /// even when the collection definition itself is not present.
    pub membership_key: String,
    pub member_count: u64,
    /// Exact historical path hints and number of verified live members
    /// carrying each hint. Several paths are evidence of ambiguity, not a
    /// basis for selecting one as the current name.
    pub historical_path_counts: BTreeMap<String, u64>,
    pub members_without_hint: u64,
    pub omitted_hint_members: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoricalMembershipEvidence {
    pub verified_live_units: u64,
    pub verified_tombstones: u64,
    pub groups: BTreeMap<String, HistoricalMembershipGroup>,
    /// Omitted membership observations due to the bounded report limit.
    /// Included group totals remain exact for successfully read units.
    pub omitted_memberships: u64,
    pub unreadable_verified_units: Vec<String>,
    /// True only when every successful ordinary unit and all its membership
    /// hints could be represented. This never denotes restored organization.
    pub evidence_complete: bool,
}

fn historical_memberships<'a>(
    library: &Library,
    verified_ids: impl Iterator<Item = &'a String>,
) -> HistoricalMembershipEvidence {
    // A single bounded diagnostic report, never another authoritative
    // sidecar. Preserve exact strings; never silently truncate path labels.
    const MAX_GROUPS: usize = 50_000;
    const MAX_HINT_VALUES: usize = 16_384;
    const MAX_HINT_BYTES: usize = 2 * 1024 * 1024;
    const MAX_PATH_BYTES: usize = 4096;
    let mut out = HistoricalMembershipEvidence::default();
    let mut hint_values = 0usize;
    let mut hint_bytes = 0usize;
    let mut omitted_hints = false;
    for id in verified_ids {
        let manifest = match library.load(id) {
            Ok(manifest) => manifest,
            Err(_) => {
                out.unreadable_verified_units.push(id.clone());
                continue;
            }
        };
        if manifest.deleted {
            out.verified_tombstones += 1;
            continue;
        }
        out.verified_live_units += 1;
        let mut distinct = std::collections::BTreeSet::new();
        for key in &manifest.metadata.collections {
            let Some(id) = litshop_core::collection_id_from_membership(key) else {
                continue; // legacy labels are already ordinary index facets
            };
            if !distinct.insert(id) {
                continue;
            }
            if !out.groups.contains_key(id) && out.groups.len() >= MAX_GROUPS {
                out.omitted_memberships += 1;
                continue;
            }
            let group = out.groups.entry(id.into()).or_insert_with(||
                HistoricalMembershipGroup {
                    membership_key: key.clone(),
                    ..Default::default()
                });
            group.member_count += 1;
            match litshop_core::collection_path_hint(&manifest.metadata, id) {
                None => group.members_without_hint += 1,
                Some(path) if group.historical_path_counts.contains_key(path) => {
                    *group.historical_path_counts.get_mut(path).expect("checked path") += 1;
                }
                Some(path) if path.len() <= MAX_PATH_BYTES
                    && hint_values < MAX_HINT_VALUES
                    && hint_bytes.saturating_add(path.len()) <= MAX_HINT_BYTES => {
                    hint_values += 1;
                    hint_bytes += path.len();
                    group.historical_path_counts.insert(path.into(), 1);
                }
                Some(_) => {
                    omitted_hints = true;
                    group.omitted_hint_members += 1;
                }
            }
        }
    }
    out.evidence_complete = out.omitted_memberships == 0 && !omitted_hints
        && out.unreadable_verified_units.is_empty();
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndependentRecoveryReport {
    pub restored: Vec<String>,
    pub unchanged: Vec<String>,
    pub failures: BTreeMap<String, String>,
    /// An explicit owner stop observed at a safe recovery boundary. Even
    /// if all units had already finished, this is not a completed review.
    #[serde(default)]
    pub cancelled: bool,
    /// Exact reviewed ordinary units never started in this invocation.
    /// They are not failures, tombstones or absent remote authority.
    #[serde(default)]
    pub unprocessed: Vec<String>,
    pub unpublished: Vec<String>,
    pub discovery_errors: Vec<litshop_sync::RemoteUnitError>,
    pub organization_restored: bool,
    pub organization_issue: Option<String>,
    /// Present only when organization authority could not be restored. These
    /// are exact historical member hints, not recovered collection definitions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub historical_membership_evidence: Option<HistoricalMembershipEvidence>,
    /// Verification of the native item/source projection; separate from
    /// organization_restored and completeness of the remote discovery.
    pub index_verified: bool,
    /// Structural integrity is not enough: derived source extraction warnings
    /// must remain visible and prevent a complete-index acceptance claim.
    #[serde(default)]
    pub index_warnings: Vec<String>,
    /// Independent unit heads do not prove an old global atomic snapshot.
    pub atomic_library_snapshot: bool,
    pub recovery_directory: PathBuf,
}
// The discovery view is a reviewed per-unit head, not permission to install
// an arbitrary historical revision. Re-authenticate the current head just
// before reading payloads and again before publication/unchanged acceptance.
// A later remote commit remains possible; we do not claim an atomic snapshot.
fn require_discovered_head(
    client: &litshop_sync::DavClient,
    manifest: &litshop_sync::DirectoryManifest,
    key: &dyn litshop_sync::WireKey,
) -> Result<()> {
    ensure!(
        client.read_remote_unit_manifest(&manifest.unit_id, key)?.as_ref() == Some(manifest),
        "reviewed remote head changed; rediscover and review before restoring"
    );
    Ok(())
}

/// Full physical verification of a closed candidate, independent of its
/// filename or locator. All locators are only local hints, never authority.
fn verify_recovery_candidate(
    candidate: &Path,
    manifest: &DirectoryManifest,
    inventory: &[InventoryFile],
) -> Result<()> {
    checked_dir(candidate)?;
    if manifest.unit_id == litshop_sync::ORGANIZATION_CONTROL_UNIT_ID {
        ensure!(
            inventory.len() == 1
                && inventory[0].relative_path == "organization.control"
                && manifest.transport.as_ref().is_some_and(|d|
                    d.kind == litshop_sync::UnitTransportKind::OrganizationControl
                        && !d.tombstone),
            "invalid retained organization control identity"
        );
        let path = organization_control_file(candidate)?;
        verify_exact_file(&path, &inventory[0])?;
        let info = litshop_core::inspect_organization_control(&path)?;
        ensure!(
            info.size == inventory[0].size && info.sha256 == inventory[0].sha256,
            "retained organization control candidate differs"
        );
    } else if packed_inventory_shape(inventory)? {
        let info = litshop_core::inspect_unit_pack_directory(candidate)?;
        ensure!(info.id == manifest.unit_id && manifests_equal(&info.files, inventory),
            "retained packed candidate differs");
    } else {
        let info = litshop_core::inspect_unit_directory(candidate)?;
        ensure!(info.id == manifest.unit_id && manifests_equal(&info.files, inventory),
            "retained candidate differs");
    }
    Ok(())
}

/// Record the invocation UUID before a closed candidate may be moved out of
/// deterministic staging. The empty directory is a durable locator, not
/// authorization or an index of remote content. A crash before publication
/// leaves a harmless locator; one after publication finds the exact tree.
fn record_review_locator(inbox: &Path, manifest: &DirectoryManifest, ready: &Path) -> Result<()> {
    let run = ready.parent().context("recovery review has no parent")?;
    let name = run.file_name().and_then(|x| x.to_str()).context("invalid review UUID")?;
    ensure!(run.parent() == Some(inbox) && Uuid::parse_str(name)?.to_string() == name,
        "invalid review location");
    let root = inbox.join("review-locators");
    private_dir(&root)?;
    let identity = root.join(hex::encode(Sha256::digest(serde_json::to_vec(manifest)?)));
    private_dir(&identity)?;
    private_dir(&identity.join(name))?;
    sync_parent(inbox)?;
    sync_parent(&root)?;
    sync_parent(&identity)?;
    Ok(())
}

fn find_closed_review_candidate(inbox: &Path, manifest: &DirectoryManifest,
    inventory: &[InventoryFile], ready: &Path) -> Result<Option<PathBuf>> {
    let root = inbox.join("review-locators");
    let identity = root.join(hex::encode(Sha256::digest(serde_json::to_vec(manifest)?)));
    if !root.exists() || !identity.exists() { return Ok(None); }
    checked_dir(&root)?;
    checked_dir(&identity)?;
    let basename = ready.file_name().context("recovery destination missing basename")?;
    // Limit work on a corrupt or huge local locator directory. Bad paths or
    // damaged candidates remain in place. A fresh transfer is always safe.
    for entry in fs::read_dir(&identity)?.take(128) {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue; };
        if !Uuid::parse_str(name).is_ok_and(|uuid| uuid.to_string() == name)
            || checked_dir(&entry.path()).is_err() { continue; }
        let run = inbox.join(name);
        if checked_dir(&run).is_err() { continue; }
        let candidate = run.join(basename);
        if verify_recovery_candidate(&candidate, manifest, inventory).is_ok() {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn stage_independent_unit(
    client: &litshop_sync::DavClient,
    key: &dyn litshop_sync::WireKey,
    manifest: &DirectoryManifest,
    inventory: &[InventoryFile],
    inbox: &Path,
    ready: &Path,
) -> Result<PathBuf> {
    // The invocation's review destination is intentionally different from
    // the stable partial destination. Both ordinary and organization units
    // use the same exact immutable manifest identity for resumable payloads.
    let resume = inbox.join("partial-unit-revisions");
    private_dir(&resume)?;
    let identity = hex::encode(Sha256::digest(serde_json::to_vec(manifest)?));
    let pending = resume.join(identity);
    // The transport's deterministic adjacent staging name includes the DAV
    // endpoint, unit, plan and destination. Reusing this exact destination
    // across recovery calls enables its per-chunk physical prefix verification.
    match fs::symlink_metadata(&pending) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Some(previous) = find_closed_review_candidate(inbox, manifest, inventory, ready)? {
                return Ok(previous);
            }
            let actual = client.download_unit_revision(
                &manifest.unit_id, &manifest.plan_id, &pending, key,
            ).with_context(|| format!("partial revision retained in {}", resume.display()))?;
            ensure!(&actual == manifest, "authenticated discovery changed; staged data retained");
        }
        Err(e) => return Err(e.into()),
        Ok(_) => {
            // A crash could have exposed a complete candidate just before
            // moving it to the unique review run. Never trust its filename;
            // verify the closed physical tree and all native history again.
            let checked = verify_recovery_candidate(&pending, manifest, inventory);
            if checked.is_err() {
                if let Some(previous) = find_closed_review_candidate(inbox, manifest, inventory, ready)? {
                    return Ok(previous);
                }
                // Preserve damaged or unexpected completed data for explicit
                // review, and retrieve a fresh independent candidate instead.
                record_review_locator(inbox, manifest, ready)?;
                let actual = client.download_unit_revision(
                    &manifest.unit_id, &manifest.plan_id, ready, key,
                )?;
                ensure!(&actual == manifest, "authenticated discovery changed; staged data retained");
                return Ok(ready.to_owned());
            }
        }
    }
    // Keep complete data at its deterministic address until the caller has
    // authenticated the current HEAD immediately before Core installation.
    // A failed HEAD read, changed head, or crash before review publication
    // thus leaves a closed exact candidate that a fresh receive can revalidate.
    Ok(pending)
}

fn publish_independent_candidate(staged: &Path, ready: &Path, inbox: &Path,
    manifest: &DirectoryManifest) -> Result<PathBuf> {
    // Previously published candidate retains its original review path and
    // remains independently revalidated by Core. Never move old evidence.
    if staged == ready || staged.parent() != Some(inbox.join("partial-unit-revisions").as_path()) {
        return Ok(staged.to_owned());
    }
    record_review_locator(inbox, manifest, ready)?;
    ensure!(
        matches!(fs::symlink_metadata(ready), Err(e) if e.kind() == ErrorKind::NotFound),
        "recovery review destination exists; retained candidate preserved"
    );
    fs::rename(staged, ready).context("publish recovery candidate into review run")?;
    sync_parent(staged.parent().context("recovery candidate has no parent")?)?;
    sync_parent(ready.parent().context("recovery review has no parent")?)?;
    Ok(ready.to_owned())
}

/// Actual owner-facing stages. `completed` counts units processed against
/// the reviewed discovery, including explicitly reported failures. Each
/// ordinary unit is atomic: cancellation does not strand a verified current
/// unit half-published. Index reconciliation remains mandatory after writes.
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum IndependentRecoveryProgress {
    Organization { total: usize },
    Unit { id: String, completed: usize, total: usize },
    Reconcile { completed: usize, total: usize },
    Finished { completed: usize, total: usize },
}

/// Independent recovery uses the authenticated directory discovery only. It
/// never reads a catalog or assumes absence is deletion. A full complete V2
/// unit and organization control pack reconstruct native logical metadata.
/// Derived PDF/OCR extraction belongs to the caller's native reader engine.
/// Existing CLI callers retain the uncancelled compatibility wrapper.
pub fn recover_independent_units(
    client: &litshop_sync::DavClient,
    library: &mut Library,
    key: &dyn litshop_sync::WireKey,
    discovery: &litshop_sync::RemoteUnitDiscovery,
    allow_partial: bool,
) -> Result<IndependentRecoveryReport> {
    recover_independent_units_with_progress(client,library,key,discovery,allow_partial,|_|true)
}

/// Return false to stop before the next authenticated unit, never during
/// an indivisible unit's staging/publication. Reconcile the actual local
/// authority even after cancellation; unresolved units remain untouched.
pub fn recover_independent_units_with_progress(
    client: &litshop_sync::DavClient,
    library: &mut Library,
    key: &dyn litshop_sync::WireKey,
    discovery: &litshop_sync::RemoteUnitDiscovery,
    allow_partial: bool,
    mut progress: impl FnMut(IndependentRecoveryProgress)->bool,
) -> Result<IndependentRecoveryReport> {
    ensure!(
        allow_partial || (discovery.errors.is_empty() && discovery.unpublished.is_empty()),
        "remote discovery incomplete; do not assume missing units deleted"
    );
    // A discovery value can be serialized/deserialized and therefore must
    // not be trusted as an already validated, internally consistent plan.
    // Reject overlapping success/failure/unpublished IDs and duplicate
    // successful units before creating any local journal or contacting DAV.
    let mut published = std::collections::BTreeSet::new();
    if let Some(control) = &discovery.organization_control {
        ensure!(control.unit_id == litshop_sync::ORGANIZATION_CONTROL_UNIT_ID,
            "invalid independent organization control identity");
        published.insert(control.unit_id.as_str());
    }
    for manifest in &discovery.units {
        ensure!(published.insert(manifest.unit_id.as_str()),
            "duplicate published unit in reviewed discovery");
    }
    ensure!(!discovery.errors.iter().filter_map(|e| e.unit_id.as_deref())
        .chain(discovery.unpublished.iter().map(String::as_str))
        .any(|id| published.contains(id)),
        "contradictory reviewed discovery; rediscover before restoring");
    let inbox = library.root().join("sync-recovery-inbox");
    private_dir(&inbox)?;
    let run = inbox.join(Uuid::new_v4().to_string());
    private_dir(&run)?;
    let mut report = IndependentRecoveryReport {
        restored: vec![],
        unchanged: vec![],
        failures: BTreeMap::new(),
        cancelled: false,
        unprocessed: vec![],
        unpublished: discovery.unpublished.clone(),
        discovery_errors: discovery.errors.clone(),
        organization_restored: false,
        organization_issue: None,
        historical_membership_evidence: None,
        index_verified: false,
        index_warnings: vec![],
        atomic_library_snapshot: false,
        recovery_directory: run.clone(),
    };
    let total=discovery.units.len();
    let mut organization_attempted=false;
    if discovery.organization_control.is_some() && !progress(IndependentRecoveryProgress::Organization{total}) {
        report.cancelled=true;
        report.organization_issue=Some("Owner paused before organization control recovery; original remote control was not modified.".into());
    } else if let Some(control) = discovery.organization_control.as_ref() {
        organization_attempted=true;
        let result = (|| -> Result<()> {
            ensure!(
                control.unit_id == litshop_sync::ORGANIZATION_CONTROL_UNIT_ID
                    && control.transport.as_ref().is_some_and(|d| d.kind
                        == litshop_sync::UnitTransportKind::OrganizationControl
                        && !d.tombstone),
                "invalid independent organization control identity"
            );
            require_discovered_head(client, control, key)?;
            ensure!(
                control.files.len() == 1
                    && control.files[0].relative_path == "organization.control",
                "organization control transport shape differs"
            );
            let expected = InventoryFile {
                relative_path: "organization.control".into(),
                size: control.files[0].size,
                sha256: control.files[0].sha256.clone(),
            };
            // Reuse only an exact authenticated control pack already retained
            // by native recovery. Rehash physical bytes and parse its complete
            // frame history; neither SQLite nor its digest-shaped filename is
            // evidence. Repeated receive needs no duplicate staged payload.
            // If absent or damaged, download into a fresh review directory as
            // before; never overwrite or remove the damaged retained source.
            let retained = (|| -> Result<PathBuf> {
                let path = safe_stage_file(
                    library.root(),
                    &format!("organization-control/{}.pack", expected.sha256),
                )?;
                verify_exact_file(&path, &expected)?;
                let info = litshop_core::inspect_organization_control(&path)?;
                ensure!(
                    info.size == expected.size && info.sha256 == expected.sha256,
                    "retained organization control identity differs"
                );
                Ok(path)
            })();
            let ready = run.join("organization-control");
            let (path, staged) = match retained {
                Ok(path) => (path, None),
                Err(_) => {
                    let staged = stage_independent_unit(
                        client, key, control, std::slice::from_ref(&expected), &inbox, &ready,
                    )?;
                    (organization_control_file(&staged)?, Some(staged))
                }
            };
            verify_exact_file(&path, &expected)?;
            require_discovered_head(client, control, key)
                .context("completed recovery candidate retained pending current-head verification")?;
            let path = if let Some(staged) = staged {
                let published = publish_independent_candidate(&staged, &ready, &inbox, control)?;
                organization_control_file(&published)?
            } else {
                path
            };
            let info = library.restore_organization_control(&path)?;
            ensure!(library.organization_snapshot()?==info.current,
                "local organization has a newer incompatible history; authenticated candidate retained");
            Ok(())
        })();
        match result {
            Ok(()) => report.organization_restored = true,
            Err(e) => report.organization_issue = Some(format!("{e:#}")),
        }
    } else {
        report.organization_issue=Some("No authenticated organization control unit. Ordinary items and membership hints remain recoverable; empty folders, current renamed definitions and saved searches cannot be inferred.".into());
    }
    for (completed,manifest) in discovery.units.iter().enumerate() {
        if report.cancelled || !progress(IndependentRecoveryProgress::Unit{id:manifest.unit_id.clone(),completed,total}) {
            report.cancelled=true;
            report.unprocessed.extend(discovery.units[completed..].iter().map(|m|m.unit_id.clone()));
            break;
        }
        let id = &manifest.unit_id;
        let result = (|| -> Result<bool> {
            ordinary_id(id)?;
            require_discovered_head(client, manifest, key)?;
            let inv = manifest
                .files
                .iter()
                .map(|f| InventoryFile {
                    relative_path: f.relative_path.clone(),
                    size: f.size,
                    sha256: f.sha256.clone(),
                })
                .collect::<Vec<_>>();
            // Receive-only recovery authenticates each unit against its physical
            // authority, never uses the projection to infer absent/deleted items,
            // and never calls coordinator upload methods. Do not let a damaged
            // derived cache for one unit block the verified recovery of another.
            // Device journals are separate failure domains: the caller may
            // be recovering precisely because identity/baseline was lost.
            // Do not create, validate, reset, or consult that state here.
            if let Some((head, local_inventory, transport)) = verified_independent_local(library, id)? {
                ensure!(
                    manifests_equal(&stored_inventory(&local_inventory), &inv)
                        && transport == manifest.transport,
                    "existing local unit differs after full verification; explicit conflict review required"
                );
                require_discovered_head(client, manifest, key)?;
                if !library.load(id).is_ok_and(|projected|projected == head) {
                    // A valid remote unit plus exact, fully verified local
                    // physical bytes is stronger evidence than an erroneous
                    // derived projection row. Repair only this projection.
                    // Any divergent/corrupt local authority was rejected above.
                    library.reconcile_verified_unit_projection(
                        id,&stored_inventory(&inv),head.deleted,
                    ).context("authenticated unchanged unit retained; derived projection repair failed")?;
                    require_discovered_head(client, manifest, key)?;
                }
                return Ok(false);
            }
            let ready = run.join(format!("{}-{}", manifest.unit_id, manifest.plan_id));
            let dest = stage_independent_unit(client, key, manifest, &inv, &inbox, &ready)?;
            let deleted = match manifest.transport.as_ref() {
                Some(d) => {
                    ensure!(
                        d.kind == litshop_sync::UnitTransportKind::PackedV2,
                        "unexpected transport kind"
                    );
                    d.tombstone
                }
                None => {
                    // Legacy transport has no typed tombstone flag. The
                    // downloaded, already authenticated latest manifest is authoritative.
                    let (f, _rev) = latest_inventory(&inv)?;
                    let raw =
                        checked_file(&safe_stage_file(&dest, &f.relative_path)?, MAX_MANIFEST)?;
                    let m: UnitManifest = serde_json::from_slice(&raw)?;
                    ensure!(m.id == *id, "legacy unit identity differs");
                    m.deleted
                }
            };
            require_discovered_head(client, manifest, key)
                .context("completed recovery candidate retained pending current-head verification")?;
            let published = publish_independent_candidate(&dest, &ready, &inbox, manifest)?;
            recover_full_authoritative_unit(library, id, &published, &inv, deleted)?;
            Ok(true)
        })();
        match result {
            Ok(true) => report.restored.push(id.clone()),
            Ok(false) => report.unchanged.push(id.clone()),
            Err(e) => {
                report.failures.insert(id.clone(), format!("{e:#}"));
            }
        }
    }
    let completed=total-report.unprocessed.len();
    // A stop observed even after the final unit is reflected in the report,
    // but necessary consistency work cannot be interrupted. If the owner
    // stopped before any organization/unit processing, there is nothing to
    // reconcile: return promptly without claiming verified index coverage.
    if !progress(IndependentRecoveryProgress::Reconcile{completed,total}){report.cancelled=true;}
    if report.cancelled && completed==0 && !organization_attempted {
        let _=progress(IndependentRecoveryProgress::Finished{completed,total});
        return Ok(report);
    }
    // Preserve the authenticated restored unit inventory and exact errors even
    // if some derived source extraction is unavailable or structurally damaged.
    // A report is not a claim that an unreadable source was ever indexed.
    // A re-run after an interrupted local derivation must not discard the
    // committed continuation of unchanged, authenticated units. A fresh index
    // or changed authority is rebuilt by the normal exact signature refresh.
    let reconciled = library.refresh_projection(false).and_then(|refresh| {
        library.verify_index()?;
        Ok(refresh)
    });
    match reconciled {
        Ok(refresh) => report.index_warnings.extend(refresh.warnings),
        Err(first_error) => {
            // Structural derived damage justifies a verified authority-only
            // rebuild. Merely partial expected coverage is not corruption and
            // does not enter this branch. No native unit is modified here.
            match library.refresh_projection(true).and_then(|refresh| {
                library.verify_index()?;
                Ok(refresh)
            }) {
                Ok(refresh) => report.index_warnings.extend(refresh.warnings),
                Err(error) => report.index_warnings.push(format!(
                    "projection reconciliation failed: {first_error:#}; full derived rebuild failed: {error:#}"
                )),
            }
        }
    }
    match library.index_status() {
        Ok(status) if status.complete => {}
        Ok(status) => report
            .index_warnings
            .push(format!("projection incomplete: {} pending", status.pending)),
        Err(error) => report
            .index_warnings
            .push(format!("projection status: {error:#}")),
    }
    report.index_verified = report.index_warnings.is_empty();
    if !report.organization_restored {
        report.historical_membership_evidence = Some(historical_memberships(
            library, report.restored.iter().chain(&report.unchanged),
        ));
    }
    if !progress(IndependentRecoveryProgress::Finished{completed,total}){report.cancelled=true;}
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direct_approval_journal_is_exact_and_separates_copy_from_reclaim() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let lib = Library::open(&temp.path().join("native"))?;
        let id = Uuid::new_v4().to_string();
        let plan = serde_json::json!({"unit_id": id, "sources": ["source-one"]});
        let url = "https://synthetic.invalid/dav";
        let copy = direct_container_journal(&lib, &id, &plan, url, false)?;
        assert_eq!(
            copy,
            direct_container_journal(&lib, &id, &plan, url, false)?
        );
        assert_ne!(copy, direct_container_journal(&lib, &id, &plan, url, true)?);
        assert_ne!(
            copy,
            direct_container_journal(&lib, &id, &plan, "https://synthetic.invalid/other", false)?
        );
        let changed = serde_json::json!({"unit_id": id, "sources": ["source-two"]});
        assert_ne!(
            copy,
            direct_container_journal(&lib, &id, &changed, url, false)?
        );
        assert!(direct_container_journal(&lib, "../bad", &plan, url, false).is_err());
        assert!(lib.root().join("device-sync/identity.json").is_file());
        assert!(copy.parent().unwrap().is_dir());
        assert!(!copy.exists());
        Ok(())
    }
    #[test]
    fn combined_approval_journal_separates_copy_namespaces_and_exact_plan() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let lib = Library::open(temp.path().join("native"))?;
        let id = Uuid::new_v4().to_string();
        let plan = serde_json::json!({"unit_id": id, "legacy": ["manifest"], "direct": ["part"]});
        let url = "https://synthetic.invalid/dav";
        let combined = combined_journal_for(&lib, &id, &plan, url)?;
        assert_eq!(combined, combined_journal_for(&lib, &id, &plan, url)?);
        assert_ne!(
            combined,
            direct_container_journal(&lib, &id, &plan, url, false)?
        );
        assert_ne!(
            combined,
            direct_container_journal(&lib, &id, &plan, url, true)?
        );
        assert_ne!(
            combined,
            combined_journal_for(&lib, &id, &plan, "https://synthetic.invalid/other")?
        );
        let changed = serde_json::json!({"unit_id":id,"legacy":["manifest"],"direct":["other"]});
        assert_ne!(combined, combined_journal_for(&lib, &id, &changed, url)?);
        assert!(combined_journal_for(&lib, "../bad", &plan, url).is_err());
        assert!(combined.parent().unwrap().is_dir());
        assert!(lib.root().join("device-sync/identity.json").is_file());
        assert!(!combined.exists());
        Ok(())
    }

    #[test]
    fn verified_text_derivation_warning_allows_exact_inventory_not_corruption() -> Result<()> {
        use litshop_sync::SyncLibrary;
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("native");
        let source = parent.path().join("synthetic-invalid-utf8.txt");
        fs::write(&source, b"known synthetic source \xff byte")?;
        let (id, file) = {
            let mut lib = Library::open(&root)?;
            let id = lib.create("exact malformed verified source")?;
            lib.add_attachment(&id, &source)?;
            let manifest = lib.load(&id)?;
            let file = root
                .join("units")
                .join(&id)
                .join(&manifest.attachments[0].relative_path);
            (id, file)
        };
        {
            let mut lib = Library::open(&root)?;
            assert!(!lib.warnings().is_empty());
            assert!(lib.projection_has_only_verified_derived_source_warnings()?);
            assert!(
                !lib.index_source_coverage_summary()?
                    .source_coverage_complete
            );
            let native = NativeSyncLibrary::new(&mut lib)?;
            let inventory = native.list_units()?;
            assert_eq!(inventory.len(), 1);
            assert_eq!(inventory[0].unit_id, id);
        }
        let mut bytes = fs::read(&file)?;
        bytes[0] ^= 1; // only the internally created test unit, same-size corruption
        fs::write(&file, bytes)?;
        let mut lib = Library::open(&root)?;
        let _ = lib.refresh_projection(true)?;
        assert!(!lib.projection_has_only_verified_derived_source_warnings()?);
        assert!(NativeSyncLibrary::new(&mut lib).is_err());
        Ok(())
    }
    #[test]
    fn maintenance_first_initializes_device_and_keeps_backup_outside_library() -> Result<()> {
        let parent = tempfile::tempdir()?;
        let root = parent.path().join("native");
        let lib = Library::open(&root)?;
        let id = Uuid::new_v4().to_string();
        let generation = Uuid::new_v4().to_string();
        let plan = litshop_sync::UnitReclaimPlan {
            unit_id: id.clone(),
            server_sha256: "0".repeat(64),
            directory_plan_id: id.clone(),
            directory_manifest_sha256: "1".repeat(64),
            directory_etag: "\"directory\"".into(),
            storage_generation: generation,
            storage_map_sha256: "2".repeat(64),
            storage_etag: "\"storage\"".into(),
            candidates: vec![],
            candidate_wire_bytes: 0,
        };
        let first = unit_reclaim_journal(&lib, &plan, "https://test.invalid/a")?;
        assert!(root.join("device-sync/identity.json").is_file());
        let (identity, _) = device_identity(&root)?;
        canonical_id(&identity)?;
        assert_eq!(
            first,
            unit_reclaim_journal(&lib, &plan, "https://test.invalid/a")?
        );
        assert_ne!(
            first,
            unit_reclaim_journal(&lib, &plan, "https://test.invalid/b")?
        );
        assert!(independent_reclaim_location(&root, &root.join("backup")).is_err());
        assert!(independent_reclaim_location(&root, parent.path()).is_err());
        let separate = parent.path().join("new-backup");
        assert_eq!(independent_reclaim_location(&root, &separate)?, separate);
        #[cfg(unix)]
        {
            let alias = parent.path().join("alias");
            std::os::unix::fs::symlink(&root, &alias)?;
            assert!(independent_reclaim_location(&root, &alias).is_err());
            assert!(independent_reclaim_location(&root, &alias.join("backup")).is_err());
        }
        Ok(())
    }
    #[test]
    fn identity_never_silently_resets_with_journal() -> Result<()> {
        let root = tempfile::tempdir()?;
        let (first, path) = device_identity(root.path())?;
        let (second, _) = device_identity(root.path())?;
        assert_eq!(first, second);
        fs::write(path.join("pending.enc"), b"retain me")?;
        fs::remove_file(path.join("identity.json"))?;
        assert!(device_identity(root.path()).is_err());
        assert_eq!(fs::read(path.join("pending.enc"))?, b"retain me");
        Ok(())
    }
    #[test]
    fn reset_archives_prior_device_evidence_and_preserves_units() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut lib = Library::open(root.path())?;
        let id = lib.create("retain original unit")?;
        let (identity, state) = device_identity(root.path())?;
        fs::write(
            state.join("encrypted-evidence.enc"),
            b"durable prior evidence",
        )?;
        assert!(archive_device_state(&mut lib, "wrong-identity").is_err());
        let archived = archive_device_state(&mut lib, &identity)?;
        assert_eq!(
            fs::read(archived.join("encrypted-evidence.enc"))?,
            b"durable prior evidence"
        );
        assert_eq!(lib.load(&id)?.title, "retain original unit");
        let (fresh, _) = device_identity(root.path())?;
        assert_ne!(fresh, identity);
        Ok(())
    }
    #[test]
    fn invalid_remote_tombstone_is_rejected_before_local_recovery() -> Result<()> {
        use litshop_sync::SyncLibrary;
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        let mut origin = Library::open(a.path())?;
        let id = origin.create("real synthetic paper")?;
        let candidate = stage.path().join("unit");
        origin.export_unit_directory(&id, &candidate)?;
        let remote = origin
            .unit_inventory(&id, true)?
            .files
            .into_iter()
            .map(|f| InventoryFile {
                relative_path: f.relative_path,
                size: f.size,
                sha256: f.sha256,
            })
            .collect::<Vec<_>>();
        let mut lib = Library::open(b.path())?;
        let mut adapter = NativeSyncLibrary::new(&mut lib)?;
        assert!(adapter
            .recover_full(&id, &candidate, &remote, true)
            .is_err());
        assert!(adapter.local_unit(&id)?.is_none());
        adapter.recover_full(&id, &candidate, &remote, false)?;
        assert!(!adapter.local_unit(&id)?.unwrap().tombstone);
        assert_eq!(adapter.list_units()?.len(), 1);
        Ok(())
    }
}
