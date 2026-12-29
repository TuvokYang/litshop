//! Device-local, durable three-way catalog coordinator. The authenticated
//! catalog is the synchronized remote authority; individually advanced unit
//! heads are never silently treated as published library state. The native
//! adapter owns the Core writer lock and semantic merge/application logic.
use super::catalog::{CATALOG_CONTEXT, CATALOG_POINTER};
use super::directory::{
    packed_delta_offsets, verified_stage_inventory, verify_packed_delta_stage, DIR_CONTEXT,
    DIR_HEAD,
};
use super::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const DEVICE_STATE_MAX: usize = 128 * 1024 * 1024;
const MAX_UNITS: usize = 100_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalUnitState {
    pub unit_id: String,
    pub tombstone: bool,
    pub inventory: Vec<InventoryFile>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LocalFingerprint {
    pub tree_sha256: String,
    pub tombstone: bool,
}
impl LocalFingerprint {
    fn matches(&self, remote: &CatalogEntry) -> bool {
        self.tree_sha256 == remote.tree_sha256 && self.tombstone == remote.tombstone
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncAction {
    Unchanged,
    Converged,
    Push,
    Pull,
    RecoverMissingLocal,
    Conflict,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncUnitPreview {
    pub unit_id: String,
    pub base: Option<CatalogEntry>,
    pub local: Option<LocalFingerprint>,
    pub remote: Option<CatalogEntry>,
    pub action: SyncAction,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySyncPreview {
    pub preview_id: String,
    pub device_id: String,
    pub library_identity_sha256: String,
    pub server: String,
    pub baseline_catalog_id: Option<String>,
    pub remote_catalog_id: Option<String>,
    pub units: Vec<SyncUnitPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<LibraryMetadataPreview>,
    /// A frozen unfinished transaction must be resumed or explicitly
    /// abandoned without deleting its evidence; do not approve a new plan.
    pub pending_transaction_id: Option<String>,
    pub warnings: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergedPushApproval {
    pub unit_id: String,
    pub remote_plan_id: String,
    pub local_tree_sha256: String,
}
/// Unknown legacy snapshot (None) never means an empty organization.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryMetadataPreview {
    pub base: Option<LibraryMetadataSnapshot>,
    pub local: Option<LibraryMetadataSnapshot>,
    pub remote: Option<LibraryMetadataSnapshot>,
    pub action: SyncAction,
    pub reason: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetadataConflictChoice {
    Local,
    Remote,
}
/// Explicit, preview-bound semantic organization merge. The proof is
/// interpreted and replayed by the native adapter; transport never accepts
/// arbitrary replacement JSON merely because a caller labels it merged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MetadataMergeApproval {
    pub base_sha256: Option<String>,
    pub local_sha256: String,
    pub remote_sha256: String,
    pub target: LibraryMetadataSnapshot,
    pub proof: serde_json::Value,
}
pub fn library_metadata_sha256(snapshot: &LibraryMetadataSnapshot) -> Result<String> {
    snapshot.validate()?;
    Ok(sha(&serde_json::to_vec(snapshot)?))
}

/// Native adapter runs while holding the Core writer lock. It must only
/// enumerate committed units (including native deletion history), and never
/// silently overwrite a divergent branch. Before mutation, validate staged
/// native unit identity, expected tombstone flag, revision-prefix integrity
/// and all expected incoming data; Core owns atomic installation/recovery.
pub trait SyncLibrary {
    fn library_identity(&self) -> Result<String>;
    fn read_library_metadata(&self) -> Result<Option<LibraryMetadataSnapshot>> {
        Ok(None)
    }
    /// Must reject malformed/unsupported remote content before publication.
    fn validate_library_metadata(&self, _target: &LibraryMetadataSnapshot) -> Result<()> {
        bail!("organization metadata is not supported by this adapter")
    }
    /// Pure semantic proof replay. Must recompute target from the exact
    /// authenticated base/local/remote snapshots and explicit choices.
    fn verify_metadata_merge(
        &self,
        _base: Option<&LibraryMetadataSnapshot>,
        _local: &LibraryMetadataSnapshot,
        _remote: &LibraryMetadataSnapshot,
        _target: &LibraryMetadataSnapshot,
        _proof: &serde_json::Value,
    ) -> Result<()> {
        bail!("semantic organization merge verification is unsupported by this adapter")
    }
    /// Conditional native history-preserving apply. Do not replace a stale
    /// expected local snapshot; the adapter owns native atomic recovery.
    fn apply_library_metadata(
        &mut self,
        _expected_local: Option<&LibraryMetadataSnapshot>,
        _target: &LibraryMetadataSnapshot,
    ) -> Result<()> {
        bail!("organization metadata is not supported by this adapter")
    }
    /// Idempotent semantic apply: preserve exact prior local and remote
    /// snapshots in native history even if target equals local or was
    /// already installed before a lost confirmation. Refuse any other
    /// current local state.
    fn apply_library_metadata_merge(
        &mut self,
        _base: Option<&LibraryMetadataSnapshot>,
        _expected_local: &LibraryMetadataSnapshot,
        _remote: &LibraryMetadataSnapshot,
        _target: &LibraryMetadataSnapshot,
        _proof: &serde_json::Value,
    ) -> Result<()> {
        bail!("native semantic organization merge apply is unsupported")
    }
    /// Native V2 descriptor. Legacy adapter default never publishes typed
    /// units, and cannot silently overwrite a typed remote predecessor.
    fn unit_transport_descriptor(&self, _id: &str) -> Result<Option<UnitTransportDescriptor>> {
        Ok(None)
    }
    /// Stage a self-contained organization control pack for the exact
    /// approved target, preserving the authenticated prior control if any.
    /// Existing stage on resume must be verified, never blindly rewritten.
    fn prepare_organization_control(
        &self,
        _reviewed: &LibraryMetadataPreview,
        _target: &LibraryMetadataSnapshot,
        _merge: Option<&MetadataMergeApproval>,
        _prior_control: Option<&Path>,
        _stage: &Path,
    ) -> Result<Option<Vec<InventoryFile>>> {
        Ok(None)
    }
    /// Preserve exact control history locally after native metadata apply.
    fn retain_organization_control(
        &self,
        _source: &Path,
        _target: &LibraryMetadataSnapshot,
    ) -> Result<()> {
        bail!("native organization control retention is unsupported")
    }
    /// Sparse V2 transport candidate contains metadata suffix bytes at
    /// append_offsets and new resource files whole (offset zero).
    fn apply_packed_sparse(
        &mut self,
        _id: &str,
        _stage: &Path,
        _prior: &[InventoryFile],
        _remote: &[InventoryFile],
        _append_offsets: &BTreeMap<String, u64>,
        _expected_tombstone: bool,
    ) -> Result<()> {
        bail!("native packed append apply is unsupported")
    }
    fn list_units(&self) -> Result<Vec<LocalUnitState>>;
    fn local_unit(&self, id: &str) -> Result<Option<LocalUnitState>>;
    fn unit_path(&self, id: &str) -> Result<PathBuf>;
    fn apply_sparse(
        &mut self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> Result<()>;
    fn recover_full(
        &mut self,
        id: &str,
        stage: &Path,
        inventory: &[InventoryFile],
        expected_tombstone: bool,
    ) -> Result<()>;
    /// Existing local history is not an append-only exact prefix of the
    /// remote tree (e.g. another device merged this very branch). This is
    /// NOT ordinary replacement: the native adapter must prove the incoming
    /// verified merge archive includes the exact local tree/provenance,
    /// preserve that history, and atomically adopt only then. Default deny.
    fn adopt_merged(
        &mut self,
        _id: &str,
        _stage: &Path,
        _inventory: &[InventoryFile],
        _expected_tombstone: bool,
    ) -> Result<()> {
        bail!("non-prefix remote pull requires verified native merge adoption proof")
    }

    /// The default rejects every both-changed push. Native implementation
    /// must prove the local merged revision retained the exact remote branch
    /// (e.g. latest remote native manifest SHA and verified branch archive).
    fn verify_merged_packed_push(
        &self,
        _id: &str,
        _remote: &DirectoryManifest,
        _remote_pack_stage: &Path,
        _approval: &MergedPushApproval,
    ) -> Result<()> {
        bail!("native packed logical merge proof verification unsupported")
    }
    fn verify_merged_push(
        &self,
        _id: &str,
        _remote: &DirectoryManifest,
        _approval: &MergedPushApproval,
    ) -> Result<()> {
        bail!("semantic merge provenance verification is not implemented by this local adapter")
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncPhase {
    StagingPulls,
    UploadingUnits,
    PublishingCatalog,
    ApplyingPulls,
    Complete,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncProgress {
    pub transaction_id: String,
    pub phase: SyncPhase,
    pub unit_id: Option<String>,
    pub completed_units: usize,
    pub total_units: usize,
    pub message: String,
    #[serde(default)]
    pub chunk_adaptation:super::DirectoryChunkAdaptation,
}
/// Cancellation is cooperative at safe unit/phase boundaries, not arbitrary
/// interruption of a blocking HTTP request. The journal remains resumable.
pub struct SyncControl<'a> {
    pub cancel: Option<&'a AtomicBool>,
    pub progress: Option<&'a dyn Fn(&SyncProgress)>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySyncOutcome {
    pub transaction_id: String,
    pub catalog_id: Option<String>,
    pub pushed: Vec<String>,
    pub pulled: Vec<String>,
    pub baseline_updated: bool,
    #[serde(default)]
    pub chunk_adaptation:super::DirectoryChunkAdaptation,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScrubSchedule {
    pub interval_seconds: u64,
    pub last_attempt_unix: Option<u64>,
    pub last_success_unix: Option<u64>,
    pub last_checked_catalog_id: Option<String>,
    #[serde(default)]
    pub last_attempt_healthy: Option<bool>,
}
impl Default for ScrubSchedule {
    fn default() -> Self {
        Self {
            interval_seconds: 30 * 24 * 60 * 60,
            last_attempt_unix: None,
            last_success_unix: None,
            last_checked_catalog_id: None,
            last_attempt_healthy: None,
        }
    }
}
impl ScrubSchedule {
    pub fn due_at(&self, unix: u64) -> bool {
        if let Some(attempt) = self.last_attempt_unix {
            // Failed/interrupted checks do not masquerade as success and
            // retry after one day instead of flooding remote storage.
            let failed = self.last_attempt_healthy == Some(false)
                || (self.last_attempt_healthy.is_none()
                    && self.last_success_unix.is_none_or(|last| last < attempt));
            if failed {
                return unix < attempt || unix.saturating_sub(attempt) >= 86400;
            }
        }
        self.last_success_unix
            .is_none_or(|last| unix < last || unix.saturating_sub(last) >= self.interval_seconds)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryScrubOutcome {
    pub catalog_id: String,
    pub checked_unix: u64,
    pub healthy: bool,
    pub catalog_still_current: Option<bool>,
    pub catalog_check_error: Option<String>,
    pub reports: Vec<RemoteScrubReport>,
    pub failures: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceSyncStatus {
    pub device_id: String,
    pub baseline_catalog_id: Option<String>,
    pub pending_transaction_id: Option<String>,
    pub phase: Option<SyncPhase>,
    pub scrub_schedule: ScrubSchedule,
}
#[derive(Debug, Serialize, Deserialize)]
struct DeviceState {
    format_version: u32,
    server: String,
    library_identity: String,
    device_id: String,
    baseline: Option<LibraryCatalog>,
    active: Option<String>,
    #[serde(default)]
    scrub_schedule: ScrubSchedule,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransactionPlan {
    format_version: u32,
    transaction_id: String,
    preview: LibrarySyncPreview,
    remote_before: Option<LibraryCatalog>,
    merged_approvals: Vec<MergedPushApproval>,
    chunk_size: usize,
    candidate_catalog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata_choice: Option<MetadataConflictChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata_merge: Option<MetadataMergeApproval>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum PullMode {
    NewFull,
    SparsePrefix,
    PackedAppend(BTreeMap<String, u64>),
    VerifiedMergeAdoption,
}

#[derive(Debug, Serialize, Deserialize)]
struct TransactionStatus {
    phase: SyncPhase,
}

fn regular_dir(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "sync state/staging path must be a real directory"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "sync state/staging directory cannot be a reparse point"
        );
    }
    Ok(())
}
fn make_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    regular_dir(path)
}
fn state_context(server: &str, identity: &str, kind: &str) -> String {
    format!(
        "lit-sync/v2/device/{}/{}/{}",
        sha(server.as_bytes()),
        sha(identity.as_bytes()),
        kind
    )
}
fn save_json<T: Serialize>(path: &Path, key: &dyn WireKey, context: &str, value: &T) -> Result<()> {
    save_json_with(path, key, context, value, |file, bytes| {
        file.write_all(bytes)?;
        file.sync_all()
    })
}
fn save_json_with<T: Serialize, F>(
    path: &Path,
    key: &dyn WireKey,
    context: &str,
    value: &T,
    write_and_sync: F,
) -> Result<()>
where
    F: FnOnce(&mut File, &[u8]) -> std::io::Result<()>,
{
    let encoded = serde_json::to_vec(value)?;
    ensure!(
        encoded.len() <= DEVICE_STATE_MAX,
        "device transaction state exceeds implementation limit"
    );
    let encrypted = seal(key, context, &encoded)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    regular_dir(parent)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    write_and_sync(tmp.as_file_mut(), &encrypted)?;
    tmp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn load_json<T: for<'de> Deserialize<'de>>(
    path: &Path,
    key: &dyn WireKey,
    context: &str,
) -> Result<Option<T>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "invalid device state file"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            meta.file_attributes() & 0x400 == 0,
            "device state file cannot be reparse point"
        );
    }
    ensure!(
        meta.len() <= (DEVICE_STATE_MAX + ENVELOPE_OVERHEAD) as u64,
        "device state exceeds limit"
    );
    let bytes = unseal(key, context, &fs::read(path)?)?;
    Ok(Some(
        serde_json::from_slice(&bytes).context("invalid encrypted device state")?,
    ))
}
fn fingerprint(unit: &LocalUnitState) -> Result<LocalFingerprint> {
    validate_unit(&unit.unit_id)?;
    Ok(LocalFingerprint {
        tree_sha256: inventory_tree_sha256(&unit.inventory)?,
        tombstone: unit.tombstone,
    })
}
fn local_map(units: &[LocalUnitState]) -> Result<BTreeMap<String, LocalFingerprint>> {
    ensure!(
        units.len() <= MAX_UNITS,
        "local unit inventory exceeds limit"
    );
    let mut map = BTreeMap::new();
    let mut folded = BTreeSet::new();
    for unit in units {
        ensure!(
            folded.insert(unit.unit_id.to_ascii_lowercase()),
            "duplicate/conflicting local unit ID"
        );
        ensure!(
            map.insert(unit.unit_id.clone(), fingerprint(unit)?)
                .is_none(),
            "duplicate local unit"
        );
    }
    Ok(map)
}
fn get_entry(cat: Option<&LibraryCatalog>, unit: &str) -> Option<CatalogEntry> {
    cat.and_then(|c| {
        c.entries
            .binary_search_by(|e| e.unit_id.as_str().cmp(unit))
            .ok()
            .map(|i| c.entries[i].clone())
    })
}
fn catalog_id(cat: Option<&LibraryCatalog>) -> Option<String> {
    cat.map(|c| c.catalog_id.clone())
}
fn catalog_hash(cat: &LibraryCatalog) -> Result<String> {
    Ok(sha(&serde_json::to_vec(cat)?))
}
fn entry_matches(a: &CatalogEntry, b: &CatalogEntry) -> bool {
    a.tree_sha256 == b.tree_sha256 && a.tombstone == b.tombstone
}
fn classify(
    base: Option<&CatalogEntry>,
    local: Option<&LocalFingerprint>,
    remote: Option<&CatalogEntry>,
) -> (SyncAction, String) {
    use SyncAction::*;
    let explain = |a, r: &str| (a, r.to_owned());
    if let Some(b) = base {
        if remote.is_none() {
            return explain(
                Conflict,
                "known catalog unit disappeared; absence is not deletion",
            );
        }
        if local.is_none() {
            return explain(
                RecoverMissingLocal,
                "local unit missing; recover exact remote state, never infer deletion",
            );
        }
        let l = local.unwrap();
        let r = remote.unwrap();
        if l.matches(r) {
            return if l.matches(b) && r == b {
                explain(Unchanged, "unchanged since device baseline")
            } else {
                explain(Converged, "local and remote complete fingerprints agree")
            };
        }
        // The native tombstone is encoded into native manifests; identical
        // file trees with contradictory catalog tombstone state must not
        // be silently installed as deletion or resurrection.
        if l.tree_sha256 == r.tree_sha256 && l.tombstone != r.tombstone {
            return explain(
                Conflict,
                "identical native tree has contradictory tombstone state",
            );
        }
        let lc = !l.matches(b);
        let rc = !entry_matches(r, b);
        match (lc, rc) {
            (true, false) => explain(Push, "only local committed content changed"),
            (false, true) => explain(Pull, "only remote committed content changed"),
            _ => explain(
                Conflict,
                "both local and remote changed; semantic merge/review required",
            ),
        }
    } else {
        match (local, remote) {
            (Some(l), Some(r)) if l.matches(r) => explain(
                Converged,
                "local and remote complete fingerprints agree without prior baseline",
            ),
            (Some(_), Some(_)) => explain(
                Conflict,
                "different local and remote content without a common synchronized baseline",
            ),
            (Some(_), None) => explain(Push, "new local committed unit"),
            (None, Some(_)) => explain(Pull, "new remote committed unit"),
            (None, None) => explain(Unchanged, "no unit"),
        }
    }
}
fn metadata_preview(
    base: Option<&LibraryMetadataSnapshot>,
    local: Option<&LibraryMetadataSnapshot>,
    remote: Option<&LibraryMetadataSnapshot>,
) -> Result<Option<LibraryMetadataPreview>> {
    for snapshot in [base, local, remote].into_iter().flatten() {
        snapshot.validate()?;
    }
    if base.is_none() && local.is_none() && remote.is_none() {
        return Ok(None);
    }
    let (action, reason) = match (base, local, remote) {
        (_, None, _) => (
            SyncAction::Conflict,
            "Adapter has no local organization snapshot; unknown is not empty",
        ),
        (Some(b), Some(l), Some(r)) if b == l && l == r => (
            SyncAction::Unchanged,
            "Organization unchanged from authenticated baseline",
        ),
        (_, Some(l), Some(r)) if l == r => (SyncAction::Converged, "Organization contents match"),
        (None, Some(_), None) => (
            SyncAction::Push,
            "Initialize organization metadata on legacy/empty remote",
        ),
        (Some(b), Some(l), Some(_)) if b == l => {
            (SyncAction::Pull, "Only remote organization changed")
        }
        (Some(b), Some(_), Some(r)) if b == r => {
            (SyncAction::Push, "Only local organization changed")
        }
        (Some(_), Some(_), None) => (
            SyncAction::Conflict,
            "Known remote organization disappeared; explicit local recovery required",
        ),
        _ => (
            SyncAction::Conflict,
            "Independent or unbased organization edits; select exact version explicitly",
        ),
    };
    Ok(Some(LibraryMetadataPreview {
        base: base.cloned(),
        local: local.cloned(),
        remote: remote.cloned(),
        action,
        reason: reason.into(),
    }))
}
fn verify_metadata_merge<L: SyncLibrary + ?Sized>(
    library: &L,
    preview: &LibraryMetadataPreview,
    approval: &MetadataMergeApproval,
) -> Result<()> {
    ensure!(
        preview.action == SyncAction::Conflict,
        "semantic merge only allowed for explicit organization conflict"
    );
    let base = preview.base.as_ref();
    let local = preview
        .local
        .as_ref()
        .context("merge needs known local organization")?;
    let remote = preview
        .remote
        .as_ref()
        .context("merge needs authenticated remote organization")?;
    ensure!(
        approval.base_sha256 == base.map(library_metadata_sha256).transpose()?
            && approval.local_sha256 == library_metadata_sha256(local)?
            && approval.remote_sha256 == library_metadata_sha256(remote)?,
        "organization merge approval digest differs from frozen preview"
    );
    approval.target.validate()?;
    ensure!(
        serde_json::to_vec(&approval.proof)?.len() <= 16 * 1024 * 1024,
        "organization merge proof exceeds implementation limit"
    );
    library.verify_metadata_merge(base, local, remote, &approval.target, &approval.proof)?;
    library.validate_library_metadata(&approval.target)?;
    Ok(())
}
fn metadata_target(plan: &TransactionPlan) -> Result<Option<&LibraryMetadataSnapshot>> {
    let Some(m) = &plan.preview.metadata else {
        return Ok(None);
    };
    let selected = match m.action {
        SyncAction::Push => m.local.as_ref(),
        SyncAction::Pull | SyncAction::Converged | SyncAction::Unchanged => m.remote.as_ref(),
        SyncAction::Conflict if plan.metadata_merge.is_some() => {
            plan.metadata_merge.as_ref().map(|a| &a.target)
        }
        SyncAction::Conflict => match plan.metadata_choice {
            Some(MetadataConflictChoice::Local) => m.local.as_ref(),
            Some(MetadataConflictChoice::Remote) => m.remote.as_ref(),
            None => bail!("unresolved organization metadata conflict"),
        },
        _ => bail!("invalid organization metadata action"),
    };
    ensure!(
        selected.is_some(),
        "unknown organization snapshot cannot be selected"
    );
    Ok(selected)
}
fn metadata_needs_publish(plan: &TransactionPlan) -> Result<bool> {
    Ok(metadata_target(plan)?
        != plan
            .remote_before
            .as_ref()
            .and_then(|c| c.metadata.as_ref()))
}
fn build_preview(
    state: &DeviceState,
    remote: Option<&LibraryCatalog>,
    local: &[LocalUnitState],
    local_metadata: Option<&LibraryMetadataSnapshot>,
) -> Result<LibrarySyncPreview> {
    let local = local_map(local)?;
    let mut ids = BTreeSet::new();
    ids.extend(local.keys().cloned());
    if let Some(c) = &state.baseline {
        ids.extend(c.entries.iter().map(|e| e.unit_id.clone()));
    }
    if let Some(c) = remote {
        ids.extend(c.entries.iter().map(|e| e.unit_id.clone()));
    }
    ensure!(
        ids.len() <= MAX_UNITS,
        "union of synchronized unit IDs exceeds limit"
    );
    let mut folded = BTreeSet::new();
    let mut units = Vec::with_capacity(ids.len());
    for unit in ids {
        ensure!(
            folded.insert(unit.to_ascii_lowercase()),
            "conflicting case-folded unit IDs across local and remote"
        );
        let base = get_entry(state.baseline.as_ref(), &unit);
        let remote = get_entry(remote, &unit);
        let local = local.get(&unit).cloned();
        let (action, reason) = classify(base.as_ref(), local.as_ref(), remote.as_ref());
        units.push(SyncUnitPreview {
            unit_id: unit,
            base,
            local,
            remote,
            action,
            reason,
        });
    }
    let metadata = metadata_preview(
        state.baseline.as_ref().and_then(|c| c.metadata.as_ref()),
        local_metadata,
        remote.and_then(|c| c.metadata.as_ref()),
    )?;
    let warnings = if remote.is_none() {
        vec!["No published remote library catalog. Initial synchronization requires a verified empty independent-unit discovery; existing roots require explicit recovery and catalog reconstruction.".into()]
    } else {
        vec![]
    };
    Ok(LibrarySyncPreview {
        preview_id: Uuid::new_v4().to_string(),
        device_id: state.device_id.clone(),
        library_identity_sha256: sha(state.library_identity.as_bytes()),
        server: state.server.clone(),
        baseline_catalog_id: catalog_id(state.baseline.as_ref()),
        remote_catalog_id: catalog_id(remote),
        units,
        metadata,
        pending_transaction_id: state.active.clone(),
        warnings,
    })
}
fn same_preview(a: &LibrarySyncPreview, b: &LibrarySyncPreview) -> bool {
    a.device_id == b.device_id
        && a.library_identity_sha256 == b.library_identity_sha256
        && a.server == b.server
        && a.baseline_catalog_id == b.baseline_catalog_id
        && a.remote_catalog_id == b.remote_catalog_id
        && a.units == b.units
        && a.metadata == b.metadata
        && a.pending_transaction_id == b.pending_transaction_id
}
fn planned_local_matches(unit: &SyncUnitPreview, actual: Option<&LocalUnitState>) -> Result<bool> {
    let actual = actual.map(fingerprint).transpose()?;
    Ok(actual == unit.local)
}
fn actual_matches_remote(actual: Option<&LocalUnitState>, remote: &CatalogEntry) -> Result<bool> {
    Ok(actual
        .map(fingerprint)
        .transpose()?
        .is_some_and(|f| f.matches(remote)))
}
fn remote_inventory(m: &DirectoryManifest) -> Vec<InventoryFile> {
    m.files
        .iter()
        .map(|f| InventoryFile {
            relative_path: f.relative_path.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect()
}
fn planned_push(u: &SyncUnitPreview) -> bool {
    matches!(u.action, SyncAction::Push | SyncAction::Conflict)
}
fn planned_pull(u: &SyncUnitPreview) -> bool {
    matches!(u.action, SyncAction::Pull | SyncAction::RecoverMissingLocal)
}
fn tick(
    client:&DavClient,
    control: Option<&SyncControl<'_>>,
    plan: &TransactionPlan,
    phase: SyncPhase,
    unit: Option<&str>,
    done: usize,
    total: usize,
    message: &str,
) -> Result<()> {
    if let Some(control) = control {
        if control.cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            bail!("sync cancelled at safe boundary; device transaction retained for resume");
        }
        if let Some(progress) = control.progress {
            progress(&SyncProgress {
                transaction_id: plan.transaction_id.clone(),
                phase,
                unit_id: unit.map(str::to_owned),
                completed_units: done,
                total_units: total,
                message: message.into(),
                chunk_adaptation:client.directory_chunk_adaptation(),
            });
        }
        if control.cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            bail!("sync cancelled at safe boundary; device transaction retained for resume");
        }
    }
    Ok(())
}

impl DavClient {
    fn open_device_state(
        &self,
        dir: &Path,
        identity: &str,
        key: &dyn WireKey,
    ) -> Result<DeviceState> {
        ensure!(
            !identity.is_empty() && identity.len() <= 4096,
            "invalid stable local library identity"
        );
        make_dir(dir)?;
        let server = self.base.to_string();
        let path = dir.join("device-state.enc");
        let context = state_context(&server, identity, "state");
        if let Some(s) = load_json::<DeviceState>(&path, key, &context)? {
            ensure!(
                s.format_version == 1 && s.server == server && s.library_identity == identity,
                "device state bound to another server/library"
            );
            validate_plan(&s.device_id)?;
            if let Some(id) = &s.active {
                validate_plan(id)?;
            }
            return Ok(s);
        }
        let state = DeviceState {
            format_version: 1,
            server,
            library_identity: identity.to_owned(),
            device_id: Uuid::new_v4().to_string(),
            baseline: None,
            active: None,
            scrub_schedule: ScrubSchedule::default(),
        };
        self.save_device_state(dir, &state, key)?;
        Ok(state)
    }
    fn save_device_state(&self, dir: &Path, s: &DeviceState, key: &dyn WireKey) -> Result<()> {
        save_json(
            &dir.join("device-state.enc"),
            key,
            &state_context(&s.server, &s.library_identity, "state"),
            s,
        )
    }
    fn tx_dir(dir: &Path, id: &str) -> Result<PathBuf> {
        validate_plan(id)?;
        Ok(dir.join("transactions").join(id))
    }
    fn tx_context(s: &DeviceState, id: &str, kind: &str) -> String {
        state_context(
            &s.server,
            &s.library_identity,
            &format!("transaction/{id}/{kind}"),
        )
    }
    fn load_tx(
        &self,
        dir: &Path,
        s: &DeviceState,
        key: &dyn WireKey,
    ) -> Result<(PathBuf, TransactionPlan, TransactionStatus)> {
        let id = s
            .active
            .as_deref()
            .context("no unfinished device transaction")?;
        let tx = Self::tx_dir(dir, id)?;
        regular_dir(&tx)?;
        let plan: TransactionPlan =
            load_json(&tx.join("plan.enc"), key, &Self::tx_context(s, id, "plan"))?
                .context("transaction plan missing")?;
        let status: TransactionStatus = load_json(
            &tx.join("status.enc"),
            key,
            &Self::tx_context(s, id, "status"),
        )?
        .context("transaction status missing")?;
        ensure!(
            ((plan.format_version == 1
                && plan.preview.metadata.is_none()
                && plan.metadata_choice.is_none()
                && plan.metadata_merge.is_none())
                || (plan.format_version == 2
                    && plan.preview.metadata.is_some()
                    && plan.metadata_merge.is_none())
                || (plan.format_version == 3
                    && plan.preview.metadata.is_some()
                    && plan.metadata_merge.is_some()
                    && plan.metadata_choice.is_none())
                || (plan.format_version == 4
                    && (plan.metadata_merge.is_none()
                        || plan.preview.metadata.is_some() && plan.metadata_choice.is_none())))
                && plan.transaction_id == id
                && plan.preview.device_id == s.device_id
                && plan.preview.server == s.server
                && plan.preview.library_identity_sha256 == sha(s.library_identity.as_bytes()),
            "transaction identity mismatch"
        );
        validate_plan(&plan.candidate_catalog_id)?;
        Ok((tx, plan, status))
    }
    fn save_phase(
        &self,
        tx: &Path,
        s: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
        phase: SyncPhase,
    ) -> Result<()> {
        save_json(
            &tx.join("status.enc"),
            key,
            &Self::tx_context(s, &plan.transaction_id, "status"),
            &TransactionStatus { phase },
        )
    }
    fn save_committed(
        &self,
        tx: &Path,
        s: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
        catalog: &Option<LibraryCatalog>,
    ) -> Result<()> {
        save_json(
            &tx.join("committed.enc"),
            key,
            &Self::tx_context(s, &plan.transaction_id, "committed"),
            catalog,
        )
    }
    fn load_committed(
        &self,
        tx: &Path,
        s: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
    ) -> Result<Option<Option<LibraryCatalog>>> {
        load_json(
            &tx.join("committed.enc"),
            key,
            &Self::tx_context(s, &plan.transaction_id, "committed"),
        )
    }
    fn pushed_entry(
        &self,
        tx: &Path,
        s: &DeviceState,
        plan: &TransactionPlan,
        id: &str,
        key: &dyn WireKey,
    ) -> Result<Option<CatalogEntry>> {
        validate_unit(id)?;
        load_json(
            &tx.join("pushed").join(format!("{id}.enc")),
            key,
            &Self::tx_context(s, &plan.transaction_id, &format!("pushed/{id}")),
        )
    }
    fn save_pushed(
        &self,
        tx: &Path,
        s: &DeviceState,
        plan: &TransactionPlan,
        entry: &CatalogEntry,
        key: &dyn WireKey,
    ) -> Result<()> {
        validate_unit(&entry.unit_id)?;
        save_json(
            &tx.join("pushed").join(format!("{}.enc", entry.unit_id)),
            key,
            &Self::tx_context(
                s,
                &plan.transaction_id,
                &format!("pushed/{}", entry.unit_id),
            ),
            entry,
        )
    }
    fn verify_baseline_ancestry(
        &self,
        s: &DeviceState,
        remote: Option<&LibraryCatalog>,
        key: &dyn WireKey,
    ) -> Result<()> {
        if let Some(base) = &s.baseline {
            let remote=remote.context("previously synchronized catalog disappeared; preserve local baseline and recover remote history explicitly")?;
            if remote.catalog_id == base.catalog_id {
                ensure!(
                    remote == base,
                    "remote catalog reuses a different authenticated baseline identity"
                );
            } else if remote.parent_catalog_id.as_deref() == Some(base.catalog_id.as_str()) {
                ensure!(
                    remote.parent_manifest_sha256.as_deref() == Some(catalog_hash(base)?.as_str()),
                    "remote parent digest differs from device baseline"
                );
            } else {
                let historic=self.read_library_catalog_revision(&base.catalog_id,key)
                    .context("device baseline not reachable from authenticated remote catalog history; manual recovery required")?;
                ensure!(
                    historic == *base,
                    "historic baseline content differs from authenticated local baseline"
                );
            }
        }
        Ok(())
    }
    fn current_catalog_id(&self, key: &dyn WireKey) -> Result<Option<String>> {
        Ok(self
            .get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)?
            .and_then(|(head, _)| head.plan_id))
    }
    fn verify_remote_frozen(&self, plan: &TransactionPlan, key: &dyn WireKey) -> Result<()> {
        let actual = self.get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)?;
        let expected_hash = plan.remote_before.as_ref().map(catalog_hash).transpose()?;
        ensure!(actual.as_ref().and_then(|(head,_)|head.plan_id.as_ref())==plan.preview.remote_catalog_id.as_ref()
            && actual.as_ref().and_then(|(head,_)|head.manifest_sha256.as_ref())==expected_hash.as_ref(),
            "remote catalog changed during prepared sync; no automatic overwrite; device transaction retained");
        Ok(())
    }

    pub fn read_sync_status(
        &self,
        state_dir: &Path,
        library_identity: &str,
        key: &dyn WireKey,
    ) -> Result<DeviceSyncStatus> {
        self.ensure_wire_key(key)?;
        let s = self.open_device_state(state_dir, library_identity, key)?;
        let phase = if s.active.is_some() {
            Some(self.load_tx(state_dir, &s, key)?.2.phase)
        } else {
            None
        };
        Ok(DeviceSyncStatus {
            device_id: s.device_id,
            baseline_catalog_id: catalog_id(s.baseline.as_ref()),
            pending_transaction_id: s.active,
            phase,
            scrub_schedule: s.scrub_schedule,
        })
    }

    /// A missing Catalog proves neither a new library nor an empty unit
    /// collection. A fresh device cannot silently adopt or hide independent
    /// committed heads, failed uploads, or listing errors. Explicit discovery
    /// and reviewed recovery/reconstruction are the only adoption path.
    fn ensure_initial_remote_empty(&self, key: &dyn WireKey) -> Result<()> {
        let observed = self.list_remote_units(key)?;
        ensure!(
            observed.units.is_empty()
                && observed.organization_control.is_none()
                && observed.unpublished.is_empty()
                && observed.errors.is_empty(),
            "no published remote catalog, but independent units, organization control, incomplete uploads or discovery errors exist; recover and explicitly rebuild the catalog before new synchronization"
        );
        Ok(())
    }

    /// Read-only remote three-way preview using the device's last
    /// successfully synchronized authenticated catalog. Initial preview
    /// creates only the local encrypted device state, never remote files.
    pub fn preview_library_sync(
        &self,
        state_dir: &Path,
        library_identity: &str,
        key: &dyn WireKey,
        local: &[LocalUnitState],
    ) -> Result<LibrarySyncPreview> {
        self.ensure_wire_key(key)?;
        self.preview_library_sync_with_metadata(state_dir, library_identity, key, local, None)
    }

    pub fn preview_library_sync_with_metadata(
        &self,
        state_dir: &Path,
        library_identity: &str,
        key: &dyn WireKey,
        local: &[LocalUnitState],
        local_metadata: Option<&LibraryMetadataSnapshot>,
    ) -> Result<LibrarySyncPreview> {
        self.ensure_wire_key(key)?;
        let state = self.open_device_state(state_dir, library_identity, key)?;
        if state.active.is_some() {
            let (_, plan, _) = self.load_tx(state_dir, &state, key)?;
            let mut preview = plan.preview;
            preview.pending_transaction_id = state.active;
            preview.warnings.push("unfinished device transaction; resume or explicitly abandon; new approval is blocked".into());
            return Ok(preview);
        }
        let remote = self.read_library_catalog(key)?;
        self.verify_baseline_ancestry(&state, remote.as_ref(), key)?;
        if remote.is_none() {
            self.ensure_initial_remote_empty(key)?;
        }
        build_preview(&state, remote.as_ref(), local, local_metadata)
    }

    /// Stage the exact catalog remote branch for native semantic conflict
    /// preview. No native data is mutated. Caller must explicitly choose
    /// conflict resolutions, merge locally, re-preview, and provide an
    /// approved merged push with a Core provenance proof.
    pub fn stage_sync_conflict(
        &self,
        preview: &LibrarySyncPreview,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        ensure!(
            preview.server == self.base.to_string(),
            "conflict preview belongs to another server"
        );
        ensure!(
            preview.pending_transaction_id.is_none(),
            "use explicit pending transaction recovery before new merge"
        );
        let action = preview
            .units
            .iter()
            .find(|a| a.unit_id == unit)
            .context("unit not in preview")?;
        ensure!(
            matches!(action.action, SyncAction::Conflict | SyncAction::Pull)
                && action.local.is_some(),
            "unit has no existing local branch requiring remote semantic preview"
        );
        let expected = action
            .remote
            .as_ref()
            .context("conflict has no remote catalog unit to stage")?;
        let id = preview
            .remote_catalog_id
            .as_deref()
            .context("conflict has no remote catalog")?;
        let verified = self
            .open_library_catalog(Some(id), key)?
            .context("approved remote catalog unavailable")?;
        ensure!(
            get_entry(Some(verified.catalog()), unit).as_ref() == Some(expected),
            "remote catalog conflict reference changed"
        );
        self.download_catalog_unit(&verified, unit, destination, key, true)
    }

    pub fn execute_library_sync<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        options: &SyncOptions<impl WireKey>,
        library: &mut L,
        approved: &LibrarySyncPreview,
        merged_approvals: &[MergedPushApproval],
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        self.ensure_wire_key(&options.key)?;
        self.execute_library_sync_with_metadata_choice(
            state_dir,
            options,
            library,
            approved,
            merged_approvals,
            None,
            control,
        )
    }

    pub fn execute_library_sync_with_metadata_choice<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        options: &SyncOptions<impl WireKey>,
        library: &mut L,
        approved: &LibrarySyncPreview,
        merged_approvals: &[MergedPushApproval],
        metadata_choice: Option<MetadataConflictChoice>,
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        self.ensure_wire_key(&options.key)?;
        self.execute_library_sync_inner(
            state_dir,
            options,
            library,
            approved,
            merged_approvals,
            metadata_choice,
            None,
            control,
        )
    }

    pub fn execute_library_sync_with_metadata_merge<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        options: &SyncOptions<impl WireKey>,
        library: &mut L,
        approved: &LibrarySyncPreview,
        merged_approvals: &[MergedPushApproval],
        metadata_merge: &MetadataMergeApproval,
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        self.ensure_wire_key(&options.key)?;
        self.execute_library_sync_inner(
            state_dir,
            options,
            library,
            approved,
            merged_approvals,
            None,
            Some(metadata_merge),
            control,
        )
    }

    fn execute_library_sync_inner<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        options: &SyncOptions<impl WireKey>,
        library: &mut L,
        approved: &LibrarySyncPreview,
        merged_approvals: &[MergedPushApproval],
        metadata_choice: Option<MetadataConflictChoice>,
        metadata_merge: Option<&MetadataMergeApproval>,
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        let identity = library.library_identity()?;
        let mut state = self.open_device_state(state_dir, &identity, &options.key)?;
        ensure!(
            state.active.is_none() && approved.pending_transaction_id.is_none(),
            "unfinished transaction; use resume"
        );
        let remote = self.read_library_catalog(&options.key)?;
        self.verify_baseline_ancestry(&state, remote.as_ref(), &options.key)?;
        if remote.is_none() {
            // Recheck before saving a new active transaction or making any
            // remote mutation; a published standalone unit may have appeared
            // after approval. Resume uses its already frozen plan instead.
            self.ensure_initial_remote_empty(&options.key)?;
        }
        let local = library.list_units()?;
        let fresh = build_preview(
            &state,
            remote.as_ref(),
            &local,
            library.read_library_metadata()?.as_ref(),
        )?;
        ensure!(
            same_preview(approved, &fresh),
            "approved preview is stale; inspect updated local/remote plan"
        );
        if let Some(m) = &fresh.metadata {
            ensure!(
                m.local.is_some(),
                "organization metadata unsupported by local adapter"
            );
            ensure!(
                metadata_choice.is_none() || metadata_merge.is_none(),
                "cannot combine whole-snapshot and semantic choices"
            );
            ensure!(
                (m.action == SyncAction::Conflict)
                    == (metadata_choice.is_some() || metadata_merge.is_some()),
                "explicit organization conflict choice required only for conflict"
            );
            if let Some(approval) = metadata_merge {
                verify_metadata_merge(library, m, approval)?;
            } else {
                let target = match (m.action, metadata_choice) {
                    (SyncAction::Push, _)
                    | (SyncAction::Conflict, Some(MetadataConflictChoice::Local)) => {
                        m.local.as_ref()
                    }
                    _ => m.remote.as_ref(),
                }
                .context("cannot choose unknown organization snapshot")?;
                library.validate_library_metadata(target)?;
            }
        } else {
            ensure!(
                metadata_choice.is_none() && metadata_merge.is_none(),
                "no organization conflict to resolve"
            );
        }
        let mut approvals = BTreeMap::new();
        for approval in merged_approvals {
            validate_unit(&approval.unit_id)?;
            validate_plan(&approval.remote_plan_id)?;
            validate_sha(&approval.local_tree_sha256)?;
            ensure!(
                approvals
                    .insert(approval.unit_id.as_str(), approval)
                    .is_none(),
                "duplicate merge approval"
            );
        }
        for unit in &fresh.units {
            if unit.action == SyncAction::Conflict {
                let approval = approvals
                    .remove(unit.unit_id.as_str())
                    .with_context(|| format!("unresolved semantic conflict: {}", unit.unit_id))?;
                let remote = unit
                    .remote
                    .as_ref()
                    .context("merge conflict has no authenticated remote entry")?;
                let local = unit
                    .local
                    .as_ref()
                    .context("merge conflict has no local committed content")?;
                ensure!(
                    approval.remote_plan_id == remote.plan_id
                        && approval.local_tree_sha256 == local.tree_sha256,
                    "merge approval is stale for {}",
                    unit.unit_id
                );
                let manifest = self.read_catalog_entry(remote, &options.key)?;
                if manifest
                    .transport
                    .as_ref()
                    .is_some_and(|d| d.kind == UnitTransportKind::PackedV2)
                {
                    let temp = tempfile::tempdir_in(state_dir)?;
                    let stage = temp.path().join("pack");
                    self.stage_packed_metadata_exact(&manifest, &stage, &options.key)?;
                    library.verify_merged_packed_push(
                        &unit.unit_id,
                        &manifest,
                        &stage,
                        approval,
                    )?;
                } else {
                    library.verify_merged_push(&unit.unit_id, &manifest, approval)?;
                }
            }
        }
        ensure!(
            approvals.is_empty(),
            "merge approval given for a non-conflicting unit"
        );
        ensure!(
            (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&options.chunk_size),
            "chunk size outside supported limits"
        );
        let transaction_id = Uuid::new_v4().to_string();
        let tx = Self::tx_dir(state_dir, &transaction_id)?;
        make_dir(&state_dir.join("transactions"))?;
        fs::create_dir(&tx)?;
        make_dir(&tx.join("journals"))?;
        make_dir(&tx.join("pushed"))?;
        make_dir(&tx.join("pulls"))?;
        let plan = TransactionPlan {
            // Reject downgrading an unfinished organization-aware plan to
            // an old binary that would silently ignore its metadata.
            format_version: if fresh.metadata.is_some()
                || remote.as_ref().is_some_and(|c| c.format_version >= 3)
                || local
                    .iter()
                    .map(|u| library.unit_transport_descriptor(&u.unit_id))
                    .collect::<Result<Vec<_>>>()?
                    .iter()
                    .any(Option::is_some)
            {
                4
            } else {
                1
            },
            transaction_id: transaction_id.clone(),
            preview: fresh,
            remote_before: remote,
            merged_approvals: merged_approvals.to_vec(),
            chunk_size: options.chunk_size,
            candidate_catalog_id: Uuid::new_v4().to_string(),
            metadata_choice,
            metadata_merge: metadata_merge.cloned(),
        };
        save_json(
            &tx.join("plan.enc"),
            &options.key,
            &Self::tx_context(&state, &transaction_id, "plan"),
            &plan,
        )?;
        self.save_phase(&tx, &state, &plan, &options.key, SyncPhase::StagingPulls)?;
        state.active = Some(transaction_id);
        // Durable active pointer precedes every remote/local mutation.
        self.save_device_state(state_dir, &state, &options.key)?;
        self.run_transaction(
            state_dir,
            &mut state,
            &tx,
            &plan,
            SyncPhase::StagingPulls,
            library,
            &options.key,
            control,
        )
    }

    pub fn resume_library_sync<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        options: &SyncOptions<impl WireKey>,
        library: &mut L,
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        self.ensure_wire_key(&options.key)?;
        let identity = library.library_identity()?;
        let mut state = self.open_device_state(state_dir, &identity, &options.key)?;
        let (tx, plan, status) = self.load_tx(state_dir, &state, &options.key)?;
        // Resume uses the originally approved partition size/plan, not a
        // later settings change. User still supplies exact library key.
        self.run_transaction(
            state_dir,
            &mut state,
            &tx,
            &plan,
            status.phase,
            library,
            &options.key,
            control,
        )
    }

    /// Explicitly clear the ACTIVE pointer only; immutable transaction plan,
    /// remote candidates, upload journals, staged pulls and prior baseline
    /// are retained. Next preview may require manual reconciliation of
    /// independently advanced unit heads.
    pub fn abandon_library_sync(
        &self,
        state_dir: &Path,
        library_identity: &str,
        key: &dyn WireKey,
        transaction_id: &str,
    ) -> Result<()> {
        self.ensure_wire_key(key)?;
        validate_plan(transaction_id)?;
        let mut state = self.open_device_state(state_dir, library_identity, key)?;
        ensure!(
            state.active.as_deref() == Some(transaction_id),
            "active transaction differs; recheck status"
        );
        let (tx, plan, _) = self.load_tx(state_dir, &state, key)?;
        save_json(
            &tx.join("abandoned.enc"),
            key,
            &Self::tx_context(&state, &plan.transaction_id, "abandoned"),
            &SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
        )?;
        state.active = None;
        self.save_device_state(state_dir, &state, key)
    }

    fn expected_catalog_entries(
        &self,
        tx: &Path,
        state: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
    ) -> Result<Vec<CatalogEntry>> {
        let mut entries: BTreeMap<String, CatalogEntry> = plan
            .remote_before
            .as_ref()
            .map(|c| {
                c.entries
                    .iter()
                    .map(|entry| (entry.unit_id.clone(), entry.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for unit in plan.preview.units.iter().filter(|u| planned_push(u)) {
            let entry = self
                .pushed_entry(tx, state, plan, &unit.unit_id, key)?
                .context("prepared pushed unit entry missing")?;
            let local = unit
                .local
                .as_ref()
                .context("push has no local fingerprint")?;
            ensure!(
                entry.unit_id == unit.unit_id && local.matches(&entry),
                "pushed unit differs from frozen local fingerprint"
            );
            entries.insert(entry.unit_id.clone(), entry);
        }
        Ok(entries.into_values().collect())
    }

    fn expected_control_entry(
        &self,
        tx: &Path,
        state: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
    ) -> Result<Option<CatalogEntry>> {
        Ok(self
            .pushed_entry(tx, state, plan, ORGANIZATION_CONTROL_UNIT_ID, key)?
            .or_else(|| {
                plan.remote_before
                    .as_ref()
                    .and_then(|c| c.organization_control.clone())
            }))
    }
    fn stage_control_exact(
        &self,
        entry: &CatalogEntry,
        dest: &Path,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        let manifest = self.read_catalog_entry(entry, key)?;
        ensure!(
            manifest.unit_id == ORGANIZATION_CONTROL_UNIT_ID
                && manifest.transport.as_ref().is_some_and(|d| d.kind
                    == UnitTransportKind::OrganizationControl
                    && !d.tombstone),
            "invalid exact organization control reference"
        );
        match fs::symlink_metadata(dest) {
            Ok(_) => ensure!(
                verified_stage_inventory(dest)? == remote_inventory(&manifest),
                "staged organization control differs from authenticated inventory"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.restore_exact_manifest(&manifest, dest, key)?
            }
            Err(e) => return Err(e.into()),
        }
        Ok(manifest)
    }
    fn prepare_control<L: SyncLibrary + ?Sized>(
        &self,
        tx: &Path,
        state: &DeviceState,
        plan: &TransactionPlan,
        library: &L,
        key: &dyn WireKey,
    ) -> Result<Option<DirectoryManifest>> {
        let Some(target) = metadata_target(plan)? else {
            return Ok(None);
        };
        let prior = plan
            .remote_before
            .as_ref()
            .and_then(|c| c.organization_control.as_ref());
        let prior_path = tx.join("control-prior");
        if let Some(entry) = prior {
            self.stage_control_exact(entry, &prior_path, key)?;
        }
        let stage = tx.join("control-candidate");
        let Some(inventory) = library.prepare_organization_control(
            plan.preview
                .metadata
                .as_ref()
                .context("organization control reviewed preview missing")?,
            target,
            plan.metadata_merge.as_ref(),
            prior.map(|_| prior_path.as_path()),
            &stage,
        )?
        else {
            ensure!(
                prior.is_none(),
                "native adapter does not preserve existing organization control"
            );
            return Ok(None);
        };
        let verified = verified_stage_inventory(&stage)?;
        let tree = inventory_tree_sha256(&inventory)?;
        ensure!(
            inventory_tree_sha256(&verified)? == tree,
            "native control stage differs from frozen inventory"
        );
        let descriptor = UnitTransportDescriptor {
            kind: UnitTransportKind::OrganizationControl,
            tombstone: false,
        };
        if let Some(entry) =
            self.pushed_entry(tx, state, plan, ORGANIZATION_CONTROL_UNIT_ID, key)?
        {
            ensure!(
                entry.tree_sha256 == tree && entry.transport.as_ref() == Some(&descriptor),
                "prepared organization control differs from candidate"
            );
            return self.authenticate_pushed_head(&entry, key).map(Some);
        }
        if let Some(entry) =
            prior.filter(|e| e.tree_sha256 == tree && e.transport.as_ref() == Some(&descriptor))
        {
            // Pure unchanged target and retained history: exact existing
            // ref, no new probe/PUT/HEAD revision or catalog churn.
            let manifest = self.authenticate_pushed_head(entry, key)?;
            self.check_catalog_reference(&manifest, key)?;
            return Ok(Some(manifest));
        }
        let expected = prior.map(|e| e.plan_id.as_str());
        let expected_hash = prior.map(|e| e.manifest_sha256.as_str());
        let current = self.get_head_at(ORGANIZATION_CONTROL_UNIT_ID, key, DIR_HEAD, DIR_CONTEXT)?;
        let manifest = match &current {
            Some((head, _)) if head.plan_id.as_deref() != expected && head.plan_id.is_some() => {
                let published = self.read_dir_manifest(ORGANIZATION_CONTROL_UNIT_ID, head, key)?;
                ensure!(published.tree_sha256==tree && published.transport.as_ref()==Some(&descriptor)
                    && published.parent_plan_id.as_deref()==expected && published.parent_manifest_sha256.as_deref()==expected_hash,
                    "organization control HEAD independently advanced; preserve both branches, no overwrite");
                self.check_catalog_reference(&published, key)?;
                published
            }
            _ => {
                ensure!(
                    current.as_ref().and_then(|(h, _)| h.plan_id.as_deref()) == expected,
                    "organization control HEAD missing/differs from catalog baseline"
                );
                if let (Some((head, _)), Some(hash)) = (&current, expected_hash) {
                    ensure!(
                        head.manifest_sha256.as_deref() == Some(hash),
                        "organization control HEAD digest differs from catalog baseline"
                    );
                }
                let options = SyncOptions {
                    chunk_size: plan.chunk_size,
                    key: key.encoding(),
                };
                self.upload_unit_inventory_typed(
                    ORGANIZATION_CONTROL_UNIT_ID,
                    &stage,
                    &inventory,
                    &options,
                    &tx.join("journals").join("organization-control.enc"),
                    expected,
                    &descriptor,
                )?
            }
        };
        ensure!(
            manifest.tree_sha256 == tree && manifest.transport.as_ref() == Some(&descriptor),
            "published organization control differs from candidate"
        );
        let (head, _) = self
            .get_head_at(ORGANIZATION_CONTROL_UNIT_ID, key, DIR_HEAD, DIR_CONTEXT)?
            .context("organization control HEAD disappeared")?;
        ensure!(
            head.plan_id.as_deref() == Some(manifest.plan_id.as_str()),
            "organization control HEAD moved before commit marker"
        );
        let entry = CatalogEntry {
            unit_id: ORGANIZATION_CONTROL_UNIT_ID.into(),
            plan_id: manifest.plan_id.clone(),
            manifest_sha256: head
                .manifest_sha256
                .context("control manifest digest missing")?,
            tree_sha256: manifest.tree_sha256.clone(),
            tombstone: false,
            transport: Some(descriptor),
        };
        self.save_pushed(tx, state, plan, &entry, key)?;
        Ok(Some(manifest))
    }

    fn verify_committed_candidate(
        &self,
        tx: &Path,
        state: &DeviceState,
        plan: &TransactionPlan,
        key: &dyn WireKey,
        catalog: &LibraryCatalog,
    ) -> Result<()> {
        ensure!(
            catalog.catalog_id == plan.candidate_catalog_id
                && catalog.parent_catalog_id == plan.preview.remote_catalog_id,
            "committed catalog differs from frozen candidate identity/predecessor"
        );
        let parent_hash = plan.remote_before.as_ref().map(catalog_hash).transpose()?;
        ensure!(
            catalog.parent_manifest_sha256 == parent_hash,
            "committed catalog parent digest differs"
        );
        ensure!(
            catalog.entries == self.expected_catalog_entries(tx, state, plan, key)?
                && catalog.metadata.as_ref() == metadata_target(plan)?
                && catalog.organization_control
                    == self.expected_control_entry(tx, state, plan, key)?,
            "committed catalog entries differ from prepared transaction"
        );
        Ok(())
    }

    fn verified_remote_before(
        &self,
        plan: &TransactionPlan,
        key: &dyn WireKey,
    ) -> Result<Option<VerifiedLibraryCatalog>> {
        match &plan.remote_before {
            Some(c) => {
                let verified = self
                    .open_library_catalog(Some(&c.catalog_id), key)?
                    .context("frozen remote catalog unavailable")?;
                ensure!(
                    verified.catalog() == c,
                    "frozen remote catalog changed content"
                );
                Ok(Some(verified))
            }
            None => Ok(None),
        }
    }

    fn stage_pull(
        &self,
        tx: &Path,
        plan: &TransactionPlan,
        unit: &SyncUnitPreview,
        verified: &VerifiedLibraryCatalog,
        local: Option<&LocalUnitState>,
        key: &dyn WireKey,
    ) -> Result<(DirectoryManifest, PullMode)> {
        let expected = unit
            .remote
            .as_ref()
            .context("pull has no remote catalog reference")?;
        let manifest = self.read_catalog_unit_manifest(verified, &unit.unit_id, key, true)?;
        ensure!(
            manifest.plan_id == expected.plan_id && manifest.tree_sha256 == expected.tree_sha256,
            "staged pull differs from frozen catalog"
        );
        let dest = tx.join("pulls").join(&unit.unit_id);
        let inventory = remote_inventory(&manifest);
        let mode = if let Some(local) = local {
            let remote_by_path: BTreeMap<&str, &InventoryFile> = inventory
                .iter()
                .map(|f| (f.relative_path.as_str(), f))
                .collect();
            if local.inventory.iter().all(|prior| {
                remote_by_path.get(prior.relative_path.as_str()).copied() == Some(prior)
            }) {
                PullMode::SparsePrefix
            } else if let Some(base) = unit.base.as_ref().filter(|b| {
                b.transport
                    .as_ref()
                    .is_some_and(|d| d.kind == UnitTransportKind::PackedV2)
            }) {
                let prior = self.read_catalog_entry(base, key)?;
                if let Some(offsets) = packed_delta_offsets(&prior, &manifest, &local.inventory)? {
                    PullMode::PackedAppend(offsets)
                } else {
                    PullMode::VerifiedMergeAdoption
                }
            } else {
                PullMode::VerifiedMergeAdoption
            }
        } else {
            PullMode::NewFull
        };
        if let PullMode::PackedAppend(offsets) = &mode {
            match fs::symlink_metadata(&dest) {
                Ok(_) => verify_packed_delta_stage(&dest, &manifest, offsets)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.restore_packed_delta(&manifest, &dest, key, offsets)?
                }
                Err(e) => return Err(e.into()),
            }
            return Ok((manifest, mode));
        }
        let expected_stage = if mode == PullMode::SparsePrefix {
            let local = local.context("sparse pull has no local unit")?;
            let prior: BTreeMap<&str, &InventoryFile> = local
                .inventory
                .iter()
                .map(|f| (f.relative_path.as_str(), f))
                .collect();
            inventory
                .iter()
                .filter(|f| prior.get(f.relative_path.as_str()).copied() != Some(*f))
                .cloned()
                .collect::<Vec<_>>()
        } else {
            inventory.clone()
        };
        match fs::symlink_metadata(&dest) {
            Ok(_) => {
                let stage = verified_stage_inventory(&dest)?;
                ensure!(stage==expected_stage,"existing staged pull differs from exact remote candidate; preserve and inspect {}",unit.unit_id);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let actual = if mode == PullMode::SparsePrefix {
                    let local = local.context("sparse pull has no local unit")?;
                    self.download_catalog_unit_changes(
                        verified,
                        &unit.unit_id,
                        &dest,
                        key,
                        &local.inventory,
                        true,
                    )?
                } else {
                    self.download_catalog_unit(verified, &unit.unit_id, &dest, key, true)?
                };
                ensure!(
                    actual == manifest,
                    "downloaded unit differs from frozen catalog"
                );
            }
            Err(e) => return Err(e.into()),
        }
        // The root adapter separately validates native identity, tombstone
        // state, history prefix and staged bytes before any Core mutation.
        let _ = plan;
        Ok((manifest, mode))
    }

    fn authenticate_pushed_head(
        &self,
        entry: &CatalogEntry,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        let (head, _) = self
            .get_head_at(&entry.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("prepared unit HEAD vanished")?;
        ensure!(
            head.plan_id.as_deref() == Some(entry.plan_id.as_str())
                && head.manifest_sha256.as_deref() == Some(entry.manifest_sha256.as_str()),
            "prepared remote unit HEAD changed for {}; transaction retained",
            entry.unit_id
        );
        let manifest = self.read_catalog_entry(entry, key)?;
        Ok(manifest)
    }

    fn prepare_push<L: SyncLibrary + ?Sized>(
        &self,
        tx: &Path,
        state: &DeviceState,
        plan: &TransactionPlan,
        unit: &SyncUnitPreview,
        library: &L,
        key: &dyn WireKey,
    ) -> Result<()> {
        let local = library
            .local_unit(&unit.unit_id)?
            .context("planned push unit missing locally")?;
        ensure!(
            planned_local_matches(unit, Some(&local))?,
            "planned local push changed: {}",
            unit.unit_id
        );
        if unit.action == SyncAction::Conflict {
            let approval = plan
                .merged_approvals
                .iter()
                .find(|a| a.unit_id == unit.unit_id)
                .context("merged push approval missing")?;
            let remote = unit.remote.as_ref().context("merged push remote missing")?;
            ensure!(
                approval.remote_plan_id == remote.plan_id
                    && approval.local_tree_sha256 == fingerprint(&local)?.tree_sha256,
                "merged push fingerprint no longer matches approved conflict"
            );
            let manifest = self.read_catalog_entry(remote, key)?;
            if manifest
                .transport
                .as_ref()
                .is_some_and(|d| d.kind == UnitTransportKind::PackedV2)
            {
                let parent = tx.join("merge-proofs");
                make_dir(&parent)?;
                let stage = parent.join(&unit.unit_id);
                self.stage_packed_metadata_exact(&manifest, &stage, key)?;
                library.verify_merged_packed_push(&unit.unit_id, &manifest, &stage, approval)?;
            } else {
                library.verify_merged_push(&unit.unit_id, &manifest, approval)?;
            }
        }
        let fp = fingerprint(&local)?;
        let transport = library.unit_transport_descriptor(&unit.unit_id)?;
        ensure!(
            transport.as_ref().is_none_or(
                |d| d.kind == UnitTransportKind::PackedV2 && d.tombstone == local.tombstone
            ),
            "invalid typed native literature descriptor"
        );
        if let Some(entry) = self.pushed_entry(tx, state, plan, &unit.unit_id, key)? {
            ensure!(
                entry.unit_id == unit.unit_id && fp.matches(&entry) && entry.transport == transport,
                "prepared pushed entry differs from local freeze"
            );
            let manifest = self.authenticate_pushed_head(&entry, key)?;
            self.check_catalog_reference(&manifest, key)?;
            return Ok(());
        }
        let expected = unit.remote.as_ref().map(|e| e.plan_id.as_str());
        let expected_hash = unit.remote.as_ref().map(|e| e.manifest_sha256.as_str());
        let current = self.get_head_at(&unit.unit_id, key, DIR_HEAD, DIR_CONTEXT)?;
        let actual = match &current {
            Some((head, _)) if head.plan_id.as_deref() != expected && head.plan_id.is_some() => {
                let published = self.read_dir_manifest(&unit.unit_id, head, key)?;
                // Crash window: unit pointer committed but durable coordinator
                // marker not yet written. Adopt only exact desired local tree
                // and exact approved predecessor (not an unrelated advanced
                // remote branch). Candidate file plans must still validate.
                ensure!(published.tree_sha256==fp.tree_sha256 && published.transport==transport
                    &&published.parent_plan_id.as_deref()==expected
                    &&published.parent_manifest_sha256.as_deref()==expected_hash,
                    "unit {} has independently advanced unpublished remote HEAD; do not overwrite or adopt unrelated branch",unit.unit_id);
                self.check_catalog_reference(&published, key)?;
                published
            }
            _ => {
                ensure!(
                    current
                        .as_ref()
                        .and_then(|(head, _)| head.plan_id.as_deref())
                        == expected,
                    "unit {} remote HEAD missing/differs from expected catalog reference",
                    unit.unit_id
                );
                if let (Some((head, _)), Some(expected_hash)) = (&current, expected_hash) {
                    ensure!(
                        head.manifest_sha256.as_deref() == Some(expected_hash),
                        "unit HEAD digest differs from expected catalog reference"
                    );
                }
                let options = SyncOptions {
                    chunk_size: plan.chunk_size,
                    key: key.encoding(),
                };
                let source = library.unit_path(&unit.unit_id)?;
                let journal = tx.join("journals").join(format!("{}.enc", unit.unit_id));
                if let Some(descriptor) = &transport {
                    self.upload_unit_inventory_typed(
                        &unit.unit_id,
                        &source,
                        &local.inventory,
                        &options,
                        &journal,
                        expected,
                        descriptor,
                    )?
                } else {
                    self.upload_unit_inventory(
                        &unit.unit_id,
                        &source,
                        &local.inventory,
                        &options,
                        &journal,
                        expected,
                    )?
                }
            }
        };
        ensure!(
            actual.tree_sha256 == fp.tree_sha256 && actual.transport == transport,
            "prepared unit upload differs from frozen tree"
        );
        let (head, _) = self
            .get_head_at(&unit.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("prepared unit HEAD disappeared")?;
        ensure!(
            head.plan_id.as_deref() == Some(actual.plan_id.as_str()),
            "remote unit HEAD moved before coordinator commit marker"
        );
        let entry = CatalogEntry {
            unit_id: unit.unit_id.clone(),
            plan_id: actual.plan_id,
            manifest_sha256: head
                .manifest_sha256
                .context("prepared unit HEAD missing manifest digest")?,
            tree_sha256: actual.tree_sha256,
            tombstone: local.tombstone,
            transport,
        };
        self.save_pushed(tx, state, plan, &entry, key)
    }

    fn run_transaction<L: SyncLibrary + ?Sized>(
        &self,
        state_dir: &Path,
        state: &mut DeviceState,
        tx: &Path,
        plan: &TransactionPlan,
        phase: SyncPhase,
        library: &mut L,
        key: &dyn WireKey,
        control: Option<&SyncControl<'_>>,
    ) -> Result<LibrarySyncOutcome> {
        ensure!(
            (MIN_CHUNK_SIZE..=MAX_CHUNK_SIZE).contains(&plan.chunk_size),
            "invalid saved chunk size"
        );
        if let Some(approval) = &plan.metadata_merge {
            verify_metadata_merge(
                library,
                plan.preview
                    .metadata
                    .as_ref()
                    .context("stored merge preview missing")?,
                approval,
            )?;
        }
        let pushes: Vec<&SyncUnitPreview> = plan
            .preview
            .units
            .iter()
            .filter(|u| planned_push(u))
            .collect();
        let pulls: Vec<&SyncUnitPreview> = plan
            .preview
            .units
            .iter()
            .filter(|u| planned_pull(u))
            .collect();
        let total = pushes.len() + pulls.len();
        let metadata_publish = metadata_needs_publish(plan)?;
        let prior_control = plan
            .remote_before
            .as_ref()
            .and_then(|c| c.organization_control.as_ref());
        let mut committed = self.load_committed(tx, state, plan, key)?;
        // Recover response-loss/termination AFTER catalog publication but
        // BEFORE its device-local commit marker. The fixed candidate ID is
        // persisted before remote activity; only authenticated reachable
        // catalog history + exact frozen entries qualifies as success.
        if committed.is_none() && self.current_catalog_id(key)? != plan.preview.remote_catalog_id {
            ensure!(
                !pushes.is_empty()
                    || metadata_publish
                    || self.expected_control_entry(tx, state, plan, key)?.as_ref() != prior_control,
                "remote catalog advanced; prepared pull transaction retained"
            );
            let candidate = self
                .read_library_catalog_revision(&plan.candidate_catalog_id, key)
                .context(
                    "remote catalog advanced independently; prepared device transaction retained",
                )?;
            self.verify_committed_candidate(tx, state, plan, key, &candidate)?;
            self.save_committed(tx, state, plan, key, &Some(candidate.clone()))?;
            committed = Some(Some(candidate));
        }
        if committed.is_none() {
            ensure!(
                phase != SyncPhase::ApplyingPulls && phase != SyncPhase::Complete,
                "committed catalog marker missing"
            );
            self.verify_remote_frozen(plan, key)?;
            let verified = self.verified_remote_before(plan, key)?;
            self.save_phase(tx, state, plan, key, SyncPhase::StagingPulls)?;
            for (i, unit) in pulls.iter().enumerate() {
                tick(
                    self,
                    control,
                    plan,
                    SyncPhase::StagingPulls,
                    Some(&unit.unit_id),
                    i,
                    total,
                    "Stage exact remote candidate",
                )?;
                let local = library.local_unit(&unit.unit_id)?;
                ensure!(
                    planned_local_matches(unit, local.as_ref())?,
                    "local pull candidate changed since approval: {}",
                    unit.unit_id
                );
                self.stage_pull(
                    tx,
                    plan,
                    unit,
                    verified
                        .as_ref()
                        .context("approved pull has no frozen catalog")?,
                    local.as_ref(),
                    key,
                )?;
            }
            self.save_phase(tx, state, plan, key, SyncPhase::UploadingUnits)?;
            for (i, unit) in pushes.iter().enumerate() {
                tick(
                    self,
                    control,
                    plan,
                    SyncPhase::UploadingUnits,
                    Some(&unit.unit_id),
                    pulls.len() + i,
                    total,
                    "Prepare immutable unit revision",
                )?;
                self.verify_remote_frozen(plan, key)?;
                self.prepare_push(tx, state, plan, unit, library, key)?;
            }
            self.save_phase(tx, state, plan, key, SyncPhase::PublishingCatalog)?;
            tick(
                self,
                control,
                plan,
                SyncPhase::PublishingCatalog,
                None,
                total,
                total,
                "Recheck local freeze and publish catalog",
            )?;
            // No local pull mutations have occurred. All approved local
            // fingerprints, including other non-action units, must be the
            // exact freeze just before publication.
            let current = local_map(&library.list_units()?)?;
            let expected: BTreeMap<String, LocalFingerprint> = plan
                .preview
                .units
                .iter()
                .filter_map(|u| u.local.clone().map(|l| (u.unit_id.clone(), l)))
                .collect();
            ensure!(current==expected,"local unit set changed since approval; prepared remote refs retained, catalog unchanged");
            if let Some(m) = &plan.preview.metadata {
                ensure!(
                    library.read_library_metadata()? == m.local,
                    "local organization changed since approval; catalog unchanged"
                );
                if let Some(approval) = &plan.metadata_merge {
                    verify_metadata_merge(library, m, approval)?;
                } else {
                    library.validate_library_metadata(
                        metadata_target(plan)?.context("metadata target missing")?,
                    )?;
                }
            }
            self.verify_remote_frozen(plan, key)?;
            let control_candidate = self.prepare_control(tx, state, plan, library, key)?;
            let control_publish =
                self.expected_control_entry(tx, state, plan, key)?.as_ref() != prior_control;
            self.verify_remote_frozen(plan, key)?;
            let chosen: Option<LibraryCatalog> =
                if pushes.is_empty() && !metadata_publish && !control_publish {
                    plan.remote_before.clone()
                } else {
                    let mut selected = Vec::with_capacity(pushes.len());
                    let mut tombstones = vec![];
                    for unit in &pushes {
                        let entry = self
                            .pushed_entry(tx, state, plan, &unit.unit_id, key)?
                            .context("prepared unit entry missing before catalog")?;
                        selected.push(self.authenticate_pushed_head(&entry, key)?);
                        if entry.tombstone {
                            tombstones.push(entry.unit_id);
                        }
                    }
                    // The catalog method authenticates selected immutable unit
                    // history/parts and then takes its separate global LOCK +
                    // strong expected ETag. It rechecks predecessor in lock.
                    let expected_hash =
                        plan.remote_before.as_ref().map(catalog_hash).transpose()?;
                    let catalog = self.publish_library_catalog_with_candidate(
                        key,
                        plan.preview.remote_catalog_id.as_deref(),
                        &selected,
                        &tombstones,
                        &plan.candidate_catalog_id,
                        expected_hash.as_deref(),
                        metadata_target(plan)?,
                        control_candidate.as_ref(),
                    )?;
                    self.verify_committed_candidate(tx, state, plan, key, &catalog)?;
                    Some(catalog)
                };
            self.save_committed(tx, state, plan, key, &chosen)?;
            committed = Some(chosen);
        }
        let committed = committed.context("transaction committed snapshot missing")?;
        if let Some(catalog) = &committed {
            let current = self.read_library_catalog_revision(&catalog.catalog_id, key)?;
            ensure!(
                current == *catalog,
                "recorded committed catalog differs from authenticated history"
            );
        }
        self.save_phase(tx, state, plan, key, SyncPhase::ApplyingPulls)?;
        let verified = if let Some(c) = &committed {
            Some(
                self.open_library_catalog(Some(&c.catalog_id), key)?
                    .context("recorded catalog no longer reachable")?,
            )
        } else {
            None
        };
        for (i, unit) in pulls.iter().enumerate() {
            tick(
                self,
                control,
                plan,
                SyncPhase::ApplyingPulls,
                Some(&unit.unit_id),
                i,
                pulls.len(),
                "Validate and install native revision",
            )?;
            let expected = unit
                .remote
                .as_ref()
                .context("pull has no frozen remote entry")?;
            let catalog = committed
                .as_ref()
                .context("pull has no committed catalog")?;
            ensure!(
                get_entry(Some(catalog), &unit.unit_id).as_ref() == Some(expected),
                "committed catalog changed approved pull entry"
            );
            let actual = library.local_unit(&unit.unit_id)?;
            if actual_matches_remote(actual.as_ref(), expected)?
                && library.unit_transport_descriptor(&unit.unit_id)? == expected.transport
            {
                continue;
            } // crash after local commit before baseline
            ensure!(planned_local_matches(unit,actual.as_ref())?,"local unit changed while transaction was interrupted; preserve local edits/stage: {}",unit.unit_id);
            let (manifest, mode) = self.stage_pull(
                tx,
                plan,
                unit,
                verified.as_ref().unwrap(),
                actual.as_ref(),
                key,
            )?;
            let dest = tx.join("pulls").join(&unit.unit_id);
            let inventory = remote_inventory(&manifest);
            match mode{
                PullMode::SparsePrefix=>library.apply_sparse(&unit.unit_id,&dest,&inventory,expected.tombstone)
                    .with_context(||format!("native sparse apply rejected; candidate retained for {}",unit.unit_id))?,
                PullMode::PackedAppend(offsets)=>library.apply_packed_sparse(&unit.unit_id,&dest,&actual.as_ref().context("packed prior local unit missing")?.inventory,&inventory,&offsets,expected.tombstone)
                    .with_context(||format!("native packed sparse apply rejected; preserve candidate for {}",unit.unit_id))?,
                PullMode::NewFull=>library.recover_full(&unit.unit_id,&dest,&inventory,expected.tombstone)
                    .with_context(||format!("native full recovery rejected; candidate retained for {}",unit.unit_id))?,
                PullMode::VerifiedMergeAdoption=>library.adopt_merged(&unit.unit_id,&dest,&inventory,expected.tombstone)
                    .with_context(||format!("non-prefix remote candidate requires exact local-branch merge adoption proof; full candidate retained for {}",unit.unit_id))?,
            }
            let settled = library.local_unit(&unit.unit_id)?;
            ensure!(
                actual_matches_remote(settled.as_ref(), expected)?
                    && library.unit_transport_descriptor(&unit.unit_id)? == expected.transport,
                "native adapter did not install the exact authenticated tree/tombstone: {}",
                unit.unit_id
            );
        }
        if let Some(m) = &plan.preview.metadata {
            let target = metadata_target(plan)?.context("metadata target missing")?;
            ensure!(
                committed.as_ref().and_then(|c| c.metadata.as_ref()) == Some(target),
                "committed catalog metadata differs from approved target"
            );
            let actual = library.read_library_metadata()?;
            if let Some(approval) = &plan.metadata_merge {
                let expected = m.local.as_ref().context("merge local candidate missing")?;
                let remote = m
                    .remote
                    .as_ref()
                    .context("merge remote candidate missing")?;
                ensure!(
                    actual.as_ref() == Some(expected) || actual.as_ref() == Some(target),
                    "local organization changed after interruption; preserve edits"
                );
                // Always run native idempotent branch-retention apply,
                // including equal target and lost apply acknowledgement.
                library.apply_library_metadata_merge(
                    m.base.as_ref(),
                    expected,
                    remote,
                    target,
                    &approval.proof,
                )?;
                ensure!(
                    library.read_library_metadata()?.as_ref() == Some(target),
                    "adapter did not install exact merged organization"
                );
            } else if actual.as_ref() != Some(target) {
                ensure!(
                    actual == m.local,
                    "local organization changed after interruption; preserve edits"
                );
                library.validate_library_metadata(target)?;
                library.apply_library_metadata(m.local.as_ref(), target)?;
                ensure!(
                    library.read_library_metadata()?.as_ref() == Some(target),
                    "adapter did not install exact authenticated organization"
                );
            }
            if let Some(entry) = committed
                .as_ref()
                .and_then(|c| c.organization_control.as_ref())
            {
                let candidate = tx.join("control-candidate");
                let retained = tx.join("control-retain");
                let dest = if candidate.is_dir()
                    && inventory_tree_sha256(&verified_stage_inventory(&candidate)?)?
                        == entry.tree_sha256
                {
                    candidate
                } else {
                    retained
                };
                self.stage_control_exact(entry, &dest, key)?;
                library.retain_organization_control(&dest, target)?;
            }
        }
        tick(
            self,
            control,
            plan,
            SyncPhase::Complete,
            None,
            total,
            total,
            "Commit synchronized device baseline",
        )?;
        // Complete audit marker first; if the atomic active/baseline write
        // then fails, the still-active transaction remains idempotently
        // resumable from its committed snapshot.
        self.save_phase(tx, state, plan, key, SyncPhase::Complete)?;
        state.baseline = committed.clone();
        state.active = None;
        self.save_device_state(state_dir, state, key)?;
        Ok(LibrarySyncOutcome {
            transaction_id: plan.transaction_id.clone(),
            catalog_id: catalog_id(committed.as_ref()),
            pushed: pushes.iter().map(|u| u.unit_id.clone()).collect(),
            pulled: pulls.iter().map(|u| u.unit_id.clone()).collect(),
            baseline_updated: true,
            chunk_adaptation:self.directory_chunk_adaptation(),
        })
    }

    /// Periodic full integrity policy is an explicit device-local setting,
    /// not an implicitly spawned background thread. The host scheduler can
    /// inspect due_at(now), run exact catalog scrub, and record the verified
    /// result. Failed checks never reset the last successful scrub date.
    pub fn configure_sync_scrub_interval(
        &self,
        state_dir: &Path,
        identity: &str,
        key: &dyn WireKey,
        interval_days: u32,
    ) -> Result<ScrubSchedule> {
        self.ensure_wire_key(key)?;
        ensure!(
            (1..=3650).contains(&interval_days),
            "scrub interval must be 1–3650 days"
        );
        let mut state = self.open_device_state(state_dir, identity, key)?;
        state.scrub_schedule.interval_seconds = interval_days as u64 * 24 * 60 * 60;
        self.save_device_state(state_dir, &state, key)?;
        Ok(state.scrub_schedule)
    }
    /// Host scheduler entry point. Full byte scrub of every exact reference
    /// in the currently authenticated catalog (including last tombstone
    /// refs); no silent repair, no arbitrary background thread. If not due
    /// and force=false, returns None without GETting media. A failed or
    /// concurrently superseded scan never resets the successful interval.
    pub fn scrub_library_if_due(
        &self,
        state_dir: &Path,
        identity: &str,
        key: &dyn WireKey,
        force: bool,
    ) -> Result<Option<LibraryScrubOutcome>> {
        self.ensure_wire_key(key)?;
        let mut state = self.open_device_state(state_dir, identity, key)?;
        ensure!(
            state.active.is_none(),
            "finish/abandon active sync before periodic catalog scrub"
        );
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        if !force && !state.scrub_schedule.due_at(now) {
            return Ok(None);
        }
        let verified = self
            .open_library_catalog(None, key)?
            .context("no committed catalog to scrub")?;
        let catalog = verified.catalog().clone();
        state.scrub_schedule.last_attempt_unix = Some(now);
        state.scrub_schedule.last_attempt_healthy = None;
        state.scrub_schedule.last_checked_catalog_id = Some(catalog.catalog_id.clone());
        self.save_device_state(state_dir, &state, key)?;
        let mut outcome = LibraryScrubOutcome {
            catalog_id: catalog.catalog_id.clone(),
            checked_unix: now,
            healthy: true,
            catalog_still_current: None,
            catalog_check_error: None,
            reports: vec![],
            failures: BTreeMap::new(),
        };
        for entry in catalog
            .entries
            .iter()
            .chain(catalog.organization_control.iter())
        {
            match self
                .read_catalog_unit_manifest(&verified, &entry.unit_id, key, true)
                .and_then(|manifest| self.scrub_exact_manifest(&manifest, key))
            {
                Ok(report) => {
                    outcome.healthy &= report.healthy;
                    outcome.reports.push(report);
                }
                Err(error) => {
                    outcome.healthy = false;
                    outcome
                        .failures
                        .insert(entry.unit_id.clone(), error.to_string());
                }
            }
        }
        match self.get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT) {
            Ok(Some((current, _))) => {
                outcome.catalog_still_current = Some(
                    current.plan_id.as_deref() == Some(catalog.catalog_id.as_str())
                        && current.manifest_sha256.as_deref()
                            == Some(catalog_hash(&catalog)?.as_str()),
                )
            }
            Ok(None) => outcome.catalog_still_current = Some(false),
            Err(error) => outcome.catalog_check_error = Some(error.to_string()),
        }
        let successful = outcome.healthy && outcome.catalog_still_current == Some(true);
        state.scrub_schedule.last_attempt_healthy = Some(successful);
        if successful {
            state.scrub_schedule.last_success_unix =
                Some(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs());
        }
        self.save_device_state(state_dir, &state, key)?;
        Ok(Some(outcome))
    }
}

#[cfg(test)]
mod persistence_fault_tests {
    use super::*;
    #[test]
    fn atomic_encrypted_state_retains_prior_on_injected_enospc() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("state.enc");
        let key = [9; 32];
        let ctx = "test";
        save_json(&path, &key, ctx, &"prior").unwrap();
        let prior = fs::read(&path).unwrap();
        let failure = save_json_with(&path, &key, ctx, &"replacement", |file, bytes| {
            file.write_all(&bytes[..bytes.len() / 2])?;
            // Deterministic partial-write disk-full injection; no real disk
            // is intentionally exhausted. Uses the actual atomic save path.
            Err(std::io::Error::from_raw_os_error(if cfg!(windows) {
                112
            } else {
                28
            }))
        })
        .unwrap_err();
        assert!(failure.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(fs::read(&path).unwrap(), prior);
        assert_eq!(
            load_json::<String>(&path, &key, ctx).unwrap().as_deref(),
            Some("prior")
        );
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 1);
        let failure = save_json_with(&path, &key, ctx, &"replacement", |file, bytes| {
            file.write_all(bytes)?;
            // Model delayed writeback ENOSPC at fsync, before rename.
            Err(std::io::Error::from_raw_os_error(if cfg!(windows) {
                112
            } else {
                28
            }))
        })
        .unwrap_err();
        assert!(failure.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(fs::read(&path).unwrap(), prior);
        save_json(&path, &key, ctx, &"replacement").unwrap();
        assert_eq!(
            load_json::<String>(&path, &key, ctx).unwrap().as_deref(),
            Some("replacement")
        );
    }
}
