//! V3 phase A: authenticated per-unit relocation of exact legacy ciphertext.
//! No source deletion, no orphan GC, no cross-unit object pool. A complete
//! current storage map is independently readable from this unit's namespace.
use super::directory::{
    appendable_pack_path, part_aad, part_name, revision_aad, segment_plan, strong_tag,
    valid_relative, validate_manifest, DIR_CONTEXT, DIR_HEAD,
};
use super::*;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;

#[path = "direct_consolidation.rs"]
mod direct_consolidation;
pub use direct_consolidation::{
    read_ancestry_reclaim_backup_plan, restore_ancestry_reclaim_backup,
    verify_ancestry_reclaim_backup, verify_direct_container_reclaim_backup, AncestryArchivePack,
    AncestryArchivePlan, AncestryArchiveReport, AncestryArchiveSource, AncestryObjectKey,
    AncestryReclaimBackup, AncestryReclaimPlan, AncestryReclaimReport, CombinedMaintenancePlan,
    CombinedMaintenanceReport, CompactabilityReview, DirectConsolidationPlan,
    DirectConsolidationReport, DirectContainerCandidate, DirectContainerReclaimPlan,
    DirectContainerReclaimReport, DirectGateCatalogRef, DirectGateRepairPlan,
    DirectGateRepairReport, LiveAncestryActivationPlan, LiveAncestryActivationReport,
    LiveAncestryRetention, RetentionCatalogPin, RetentionGeneration, RetentionPage,
    RetentionTarget, UnitCompactability, UnitRetentionProof, DEFAULT_ANCESTRY_ARCHIVE_BYTES,
};
pub const DEFAULT_COMPACTION_CONTAINER_SIZE: usize = 64 * 1024 * 1024;
const MAX_CONTAINER_BYTES: usize = 64 * 1024 * 1024;
const MAX_MAP_BYTES: usize = 16 * 1024 * 1024;
const MAX_RECORDS: usize = 50_000;
const MAX_HISTORY: usize = 10_000;
const MAX_JOURNAL_BYTES: usize = 64 * 1024 * 1024;
fn is_false_paged(v: &bool) -> bool {
    !*v
}
const PAGE_BYTES: usize = 2 * 1024 * 1024;
const PAGED_TOTAL_BYTES: usize = 64 * 1024 * 1024;
const STORAGE_HEAD: &str = "STORAGEHEAD.enc";
const STORAGE_CONTEXT: &str = "STORAGE-HEAD-V3";

/// Stable logical identity of an already authenticated ciphertext object.
/// All DAV paths are reconstructed from these validated fields, not from
/// caller-supplied URLs or arbitrary path strings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CompactionObjectId {
    Chunk {
        file_plan_id: String,
        index: u64,
        relative_path: String,
        offset: u64,
        length: u64,
        plaintext_sha256: String,
        original_etag: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direct_locator: Option<super::directory::DirectChunkLocator>,
    },
    Manifest {
        plan_id: String,
        manifest_sha256: String,
    },
}
impl CompactionObjectId {
    pub(super) fn chunk(file: &DirectoryFile, c: &DirectoryChunk) -> Self {
        Self::Chunk {
            file_plan_id: segment_plan(file, c).to_owned(),
            index: c.index,
            relative_path: file.relative_path.clone(),
            offset: c.offset,
            length: c.length,
            plaintext_sha256: c.sha256.clone(),
            original_etag: c.remote_etag.clone(),
            direct_locator: c.direct_locator.clone(),
        }
    }
    pub(super) fn manifest(plan: &str, digest: &str) -> Self {
        Self::Manifest {
            plan_id: plan.into(),
            manifest_sha256: digest.into(),
        }
    }
    fn validate(&self) -> Result<()> {
        match self {
            Self::Chunk {
                file_plan_id,
                index,
                relative_path,
                offset,
                length,
                plaintext_sha256,
                original_etag,
                direct_locator,
            } => {
                validate_plan(file_plan_id)?;
                valid_relative(relative_path)?;
                ensure!(
                    appendable_pack_path(relative_path),
                    "relocation only permits known metadata paths"
                );
                ensure!(
                    *index < 100_000
                        && *length > 0
                        && *length <= MAX_CHUNK_SIZE as u64
                        && offset.checked_add(*length).is_some(),
                    "invalid chunk identity bounds"
                );
                validate_sha(plaintext_sha256)?;
                if let Some(l) = direct_locator {
                    ensure!(
                        original_etag.is_empty(),
                        "direct locator original ETag must be absent"
                    );
                    l.validate(*length)?;
                } else {
                    strong_tag(original_etag)?;
                }
            }
            Self::Manifest {
                plan_id,
                manifest_sha256,
            } => {
                validate_plan(plan_id)?;
                validate_sha(manifest_sha256)?;
            }
        }
        Ok(())
    }
    fn direct_record(&self) -> Option<(Record, Container)> {
        match self {
            Self::Chunk {
                direct_locator: Some(l),
                ..
            } => Some((
                Record {
                    object: self.clone(),
                    source_etag: String::new(),
                    container_id: l.container_id.clone(),
                    position: l.position,
                    wire_bytes: l.wire_bytes,
                    ciphertext_sha256: l.ciphertext_sha256.clone(),
                },
                Container {
                    id: l.container_id.clone(),
                    wire_bytes: l.container_wire_bytes,
                    ciphertext_sha256: l.container_sha256.clone(),
                    etag: l.container_etag.clone(),
                },
            )),
            _ => None,
        }
    }
    fn source_path(&self, unit: &str) -> Vec<String> {
        match self {
            Self::Chunk {
                file_plan_id,
                index,
                ..
            } => vec![
                "units".into(),
                unit.into(),
                "files".into(),
                file_plan_id.clone(),
                part_name(*index),
            ],
            Self::Manifest { plan_id, .. } => vec![
                "units".into(),
                unit.into(),
                "revisions".into(),
                plan_id.clone(),
                "manifest.enc".into(),
            ],
        }
    }
    fn verify_ciphertext(&self, unit: &str, bytes: &[u8], key: &dyn WireKey) -> Result<()> {
        self.validate()?;
        match self {
            Self::Chunk {
                file_plan_id,
                index,
                relative_path,
                offset,
                length,
                plaintext_sha256,
                ..
            } => {
                let plaintext = unseal(
                    key,
                    &part_aad(unit, file_plan_id, relative_path, *index, *offset),
                    bytes,
                )?;
                ensure!(
                    plaintext.len() as u64 == *length && sha(&plaintext) == *plaintext_sha256,
                    "relocated segment plaintext differs"
                );
            }
            Self::Manifest {
                plan_id,
                manifest_sha256,
            } => {
                let plaintext = unseal(key, &revision_aad(unit, plan_id), bytes)?;
                ensure!(
                    sha(&plaintext) == *manifest_sha256,
                    "relocated manifest hash differs"
                );
                let m: DirectoryManifest = serde_json::from_slice(&plaintext)?;
                validate_manifest(&m, unit, plan_id)?;
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CompactionCandidate {
    pub object: CompactionObjectId,
    pub source_etag: String,
    pub wire_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnitCompactionPlan {
    #[serde(default, skip_serializing_if = "is_false_paged")]
    pub paged_map: bool,
    pub unit_id: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: Option<String>,
    pub storage_map_sha256: Option<String>,
    pub target_container_bytes: usize,
    pub candidates: Vec<CompactionCandidate>,
    pub candidate_wire_bytes: u64,
    pub historical_manifests: usize,
    pub mapped_objects: usize,
    pub skipped_large_objects: usize,
    pub skipped_large_wire_bytes: u64,
    pub untouched_media_objects: usize,
    pub estimated_new_containers: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitCompactionReport {
    pub directory_format_version: Option<u32>,
    pub storage_map_format_version: Option<u32>,
    pub map_pages: usize,
    pub unit_id: String,
    pub storage_generation: Option<String>,
    pub storage_map_sha256: Option<String>,
    pub directory_plan_id: String,
    pub relocated_objects: usize,
    pub new_containers: usize,
    pub duplicated_ciphertext_bytes: u64,
    pub total_mapped_objects: usize,
    pub total_containers: usize,
    pub deleted_objects: usize,
    pub directory_version_gated: bool,
    pub resumed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitCompactionInspection {
    pub directory_format_version: Option<u32>,
    pub storage_map_format_version: Option<u32>,
    pub map_pages: usize,
    pub unit_id: String,
    pub storage_generation: Option<String>,
    pub storage_map_sha256: Option<String>,
    pub directory_version_gated: bool,
    pub mapped_objects: usize,
    pub containers: usize,
    pub container_ciphertext_bytes: u64,
    pub checked_containers: usize,
    pub checked_records: usize,
    /// False if any original path is missing or changed. A verified mapped
    /// copy can still allow exact recovery; phase A never removes originals.
    pub originals_intact: bool,
    pub original_issues: Vec<String>,
    pub map_and_containers_healthy: bool,
    pub errors: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectContainerDescriptor {
    pub id: String,
    pub wire_bytes: u64,
    pub ciphertext_sha256: String,
    pub etag: String,
}
type Container = DirectContainerDescriptor;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DirectMove {
    source: Container,
    bundle_id: String,
    position: u64,
    origin_manifest_sha256: String,
    coverage_sha256: String,
}
fn bundle_path<'a>(unit: &'a str, id: &'a str) -> [&'a str; 6] {
    ["units", unit, "storage", "v4", "direct-bundles", id]
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Record {
    object: CompactionObjectId,
    source_etag: String,
    container_id: String,
    position: u64,
    wire_bytes: u64,
    ciphertext_sha256: String,
}
/// Root4 immutable link to an exact staged ancestry index. No paths or
/// content outside the same validated unit/archive namespace are accepted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LiveAncestryArchiveRef {
    pub archive_id: String,
    pub index_plaintext_sha256: String,
    pub index_ciphertext_sha256: String,
    pub index_wire_bytes: u64,
    pub index_etag: String,
    pub archived_baseline_generation: String,
    pub archived_baseline_map_sha256: String,
}
impl LiveAncestryArchiveRef {
    fn validate(&self) -> Result<()> {
        validate_plan(&self.archive_id)?;
        validate_plan(&self.archived_baseline_generation)?;
        validate_sha(&self.archived_baseline_map_sha256)?;
        validate_sha(&self.index_plaintext_sha256)?;
        validate_sha(&self.index_ciphertext_sha256)?;
        strong_tag(&self.index_etag)?;
        ensure!(
            self.index_wire_bytes > ENVELOPE_OVERHEAD as u64
                && self.index_wire_bytes <= 16 * 1024 * 1024 + ENVELOPE_OVERHEAD as u64,
            "live ancestry index length bound"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StorageMap {
    format_version: u32,
    unit_id: String,
    generation: String,
    parent_generation: Option<String>,
    parent_sha256: Option<String>,
    based_on_directory_plan: String,
    based_on_directory_sha256: String,
    containers: Vec<Container>,
    records: Vec<Record>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bundles: Vec<Container>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    direct_moves: Vec<DirectMove>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    live_ancestry: Option<LiveAncestryArchiveRef>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct MapPageRef {
    index: usize,
    kind: String,
    count: usize,
    first: String,
    last: String,
    bytes: usize,
    sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PagedRoot {
    format_version: u32,
    header: StorageMap,
    pages: Vec<MapPageRef>,
    records: usize,
    containers: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    bundles: usize,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    direct_moves: usize,
}
fn is_zero_count(v: &usize) -> bool {
    *v == 0
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "items", rename_all = "snake_case")]
enum MapPage {
    Records(Vec<Record>),
    Containers(Vec<Container>),
    Bundles(Vec<Container>),
    DirectMoves(Vec<DirectMove>),
}
fn page_path<'a>(unit: &'a str, generation: &'a str, name: &'a str) -> [&'a str; 7] {
    ["units", unit, "storage", "v3", "pages", generation, name]
}
fn page_aad(unit: &str, generation: &str, index: usize) -> String {
    aad(unit, &format!("STORAGE-MAP-PAGE-V4/{generation}/{index}"))
}
fn page_keys(unit: &str, page: &MapPage) -> (String, Vec<String>) {
    match page {
        MapPage::Records(records) => (
            "records".into(),
            records
                .iter()
                .map(|r| r.object.source_path(unit).join("/"))
                .collect(),
        ),
        MapPage::Containers(containers) => (
            "containers".into(),
            containers.iter().map(|c| c.id.clone()).collect(),
        ),
        MapPage::Bundles(v) => ("bundles".into(), v.iter().map(|c| c.id.clone()).collect()),
        MapPage::DirectMoves(v) => (
            "direct_moves".into(),
            v.iter().map(|m| m.source.id.clone()).collect(),
        ),
    }
}
fn encode_paged_map(map: &StorageMap) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
    let mut records = map.records.clone();
    records.sort_by_key(|r| r.object.source_path(&map.unit_id));
    let mut pages = Vec::new();
    for part in map.containers.chunks(256) {
        pages.push(MapPage::Containers(part.to_vec()));
    }
    for part in records.chunks(256) {
        pages.push(MapPage::Records(part.to_vec()));
    }
    for part in map.bundles.chunks(256) {
        pages.push(MapPage::Bundles(part.to_vec()));
    }
    for part in map.direct_moves.chunks(256) {
        pages.push(MapPage::DirectMoves(part.to_vec()));
    }
    let mut refs = Vec::new();
    let mut bodies = Vec::new();
    let mut total = 0usize;
    for (index, page) in pages.iter().enumerate() {
        let (kind, keys) = page_keys(&map.unit_id, page);
        ensure!(
            !keys.is_empty() && keys.windows(2).all(|w| w[0] < w[1]),
            "duplicate paged map key"
        );
        let body = serde_json::to_vec(page)?;
        ensure!(body.len() <= PAGE_BYTES, "map page exceeds bound");
        total = total
            .checked_add(body.len())
            .context("paged map overflow")?;
        ensure!(
            total <= PAGED_TOTAL_BYTES,
            "paged map aggregate exceeds bounded limit"
        );
        refs.push(MapPageRef {
            index,
            kind,
            count: keys.len(),
            first: keys[0].clone(),
            last: keys.last().unwrap().clone(),
            bytes: body.len(),
            sha256: sha(&body),
        });
        bodies.push(body);
    }
    let mut header = map.clone();
    header.records.clear();
    header.containers.clear();
    header.bundles.clear();
    header.direct_moves.clear();
    let root = serde_json::to_vec(&PagedRoot {
        format_version: map.format_version,
        header,
        pages: refs,
        records: map.records.len(),
        containers: map.containers.len(),
        bundles: map.bundles.len(),
        direct_moves: map.direct_moves.len(),
    })?;
    ensure!(root.len() <= PAGE_BYTES, "paged map root exceeds bound");
    Ok((root, bodies))
}
fn map_path<'a>(unit: &'a str, generation: &'a str) -> [&'a str; 6] {
    ["units", unit, "storage", "v3", "maps", generation]
}
fn map_aad(unit: &str, generation: &str) -> String {
    aad(unit, &format!("STORAGE-MAP-V3/{generation}"))
}
pub(super) fn container_path<'a>(unit: &'a str, id: &'a str) -> [&'a str; 6] {
    ["units", unit, "storage", "v3", "containers", id]
}
fn path_refs(path: &[String]) -> Vec<&str> {
    path.iter().map(String::as_str).collect()
}

fn check_container_descriptor(c: &Container) -> Result<()> {
    validate_plan(&c.id)?;
    validate_sha(&c.ciphertext_sha256)?;
    strong_tag(&c.etag)?;
    ensure!(
        c.wire_bytes > 0 && c.wire_bytes <= MAX_CONTAINER_BYTES as u64,
        "invalid container bound"
    );
    Ok(())
}
impl StorageMap {
    fn page_count(&self) -> usize {
        if self.format_version >= 2 {
            self.records.len().div_ceil(256)
                + self.containers.len().div_ceil(256)
                + self.bundles.len().div_ceil(256)
                + self.direct_moves.len().div_ceil(256)
        } else {
            0
        }
    }
    fn validate(&self, unit: &str, generation: &str) -> Result<()> {
        ensure!(
            matches!(self.format_version, 1 | 2 | 3 | 4)
                && self.unit_id == unit
                && self.generation == generation,
            "wrong relocation map identity/version"
        );
        ensure!(
            (self.format_version == 4) == self.live_ancestry.is_some(),
            "root4 requires exact live ancestry reference; prior formats cannot carry it"
        );
        if let Some(link) = &self.live_ancestry {
            link.validate()?;
            ensure!(
                self.parent_generation.is_some(),
                "root4 requires committed predecessor"
            );
        }
        validate_unit(unit)?;
        validate_plan(generation)?;
        validate_plan(&self.based_on_directory_plan)?;
        validate_sha(&self.based_on_directory_sha256)?;
        match (&self.parent_generation, &self.parent_sha256) {
            (None, None) => (),
            (Some(id), Some(hash)) => {
                validate_plan(id)?;
                validate_sha(hash)?;
                ensure!(id != generation, "self-referential relocation map");
            }
            _ => bail!("invalid relocation map parent"),
        }
        ensure!(
            self.records.len() <= MAX_RECORDS && self.containers.len() <= MAX_RECORDS,
            "relocation map exceeds phase A count limit"
        );
        let mut ranges: BTreeMap<&str, Vec<(u64, u64)>> = BTreeMap::new();
        let mut prev = "";
        for c in &self.containers {
            validate_plan(&c.id)?;
            validate_sha(&c.ciphertext_sha256)?;
            strong_tag(&c.etag)?;
            ensure!(
                c.id.as_str() > prev
                    && c.wire_bytes > 0
                    && c.wire_bytes <= MAX_CONTAINER_BYTES as u64,
                "invalid/duplicate relocation container"
            );
            prev = &c.id;
        }
        let mut previous: Option<&CompactionObjectId> = None;
        let mut source_paths = BTreeSet::new();
        for r in &self.records {
            r.object.validate()?;
            ensure!(
                r.object.direct_record().is_none(),
                "direct locators may not appear in legacy relocation map"
            );
            strong_tag(&r.source_etag)?;
            validate_sha(&r.ciphertext_sha256)?;
            validate_plan(&r.container_id)?;
            ensure!(
                previous.is_none_or(|p| p < &r.object),
                "duplicate/unsorted relocation object identity"
            );
            previous = Some(&r.object);
            ensure!(
                source_paths.insert(r.object.source_path(unit)),
                "same original path appears under conflicting identities"
            );
            let c = self
                .container(&r.container_id)
                .context("relocation object references absent container")?;
            let end = r
                .position
                .checked_add(r.wire_bytes)
                .context("relocation range overflow")?;
            ensure!(
                r.wire_bytes >= ENVELOPE_OVERHEAD as u64 && end <= c.wire_bytes,
                "relocation range out of bounds"
            );
            if let CompactionObjectId::Chunk {
                length,
                original_etag,
                ..
            } = &r.object
            {
                ensure!(
                    r.wire_bytes == length + ENVELOPE_OVERHEAD as u64
                        && r.source_etag == *original_etag,
                    "relocation chunk identity mismatch"
                );
            }
            ranges
                .entry(&r.container_id)
                .or_default()
                .push((r.position, end));
        }
        for c in &self.containers {
            let spans = ranges
                .get_mut(c.id.as_str())
                .context("unreferenced relocation container")?;
            spans.sort_unstable();
            let mut cursor = 0;
            for &(start, end) in spans.iter() {
                ensure!(
                    start == cursor && end > start,
                    "overlapping or gapped relocation records"
                );
                cursor = end;
            }
            ensure!(
                cursor == c.wire_bytes,
                "relocation container coverage mismatch"
            );
        }
        ensure!(
            self.format_version >= 3 || (self.bundles.is_empty() && self.direct_moves.is_empty()),
            "legacy map cannot contain direct moves"
        );
        ensure!(
            self.bundles.len() <= MAX_RECORDS && self.direct_moves.len() <= MAX_RECORDS,
            "direct map limit"
        );
        let mut ids = BTreeSet::new();
        for c in &self.containers {
            ids.insert(c.id.clone());
        }
        let mut previous = "";
        for b in &self.bundles {
            check_container_descriptor(b)?;
            ensure!(
                b.id.as_str() > previous && ids.insert(b.id.clone()),
                "duplicate bundle identity"
            );
            previous = &b.id;
        }
        previous = "";
        let mut ranges: BTreeMap<String, Vec<(u64, u64)>> = BTreeMap::new();
        for m in &self.direct_moves {
            check_container_descriptor(&m.source)?;
            validate_sha(&m.origin_manifest_sha256)?;
            validate_sha(&m.coverage_sha256)?;
            ensure!(
                m.source.id.as_str() > previous && ids.insert(m.source.id.clone()),
                "duplicate/conflicting direct source identity"
            );
            previous = &m.source.id;
            let target = self.bundle(&m.bundle_id).context("bundle absent")?;
            let end = m
                .position
                .checked_add(m.source.wire_bytes)
                .context("direct move overflow")?;
            ensure!(end <= target.wire_bytes, "direct move out of bundle bounds");
            ranges
                .entry(target.id.clone())
                .or_default()
                .push((m.position, end));
        }
        for b in &self.bundles {
            let spans = ranges.get_mut(&b.id).context("unreferenced bundle")?;
            spans.sort_unstable();
            let mut cursor = 0;
            for &(a, z) in spans.iter() {
                ensure!(a == cursor && z > a, "gapped/overlapping bundle slices");
                cursor = z;
            }
            ensure!(cursor == b.wire_bytes, "bundle coverage incomplete");
        }
        Ok(())
    }
    fn bundle(&self, id: &str) -> Option<&Container> {
        self.bundles
            .binary_search_by(|c| c.id.as_str().cmp(id))
            .ok()
            .map(|i| &self.bundles[i])
    }
    fn direct_move(&self, id: &str) -> Option<&DirectMove> {
        self.direct_moves
            .binary_search_by(|m| m.source.id.as_str().cmp(id))
            .ok()
            .map(|i| &self.direct_moves[i])
    }
    fn record(&self, id: &CompactionObjectId) -> Option<&Record> {
        self.records
            .binary_search_by(|r| r.object.cmp(id))
            .ok()
            .map(|i| &self.records[i])
    }
    fn container(&self, id: &str) -> Option<&Container> {
        self.containers
            .binary_search_by(|c| c.id.as_str().cmp(id))
            .ok()
            .map(|i| &self.containers[i])
    }
}

// Optional operation-local ciphertext scratch. Two independent stores
// (physical targets and live archive inner ciphertext) together use at
// most 256MiB. Never persist receipts, use filenames, or store plaintext.
// The private anonymous file is closed on drop (also on process death).
const PROOF_SPOOL_CAP: u64 = 128 * 1024 * 1024;
#[derive(Clone, Copy)]
struct SpoolSlice {
    start: u64,
    len: u64,
}
#[derive(Default)]
struct VerifiedSpool {
    file: Option<File>,
    used: u64,
    disabled: bool,
}
impl VerifiedSpool {
    // Call only after complete remote authentication. No slot is exposed
    // until all bytes are written; a failed write disables further writes,
    // preserving already validated earlier slots. Cap is checked before IO.
    fn append(&mut self, bytes: &[u8]) -> Option<SpoolSlice> {
        let len = u64::try_from(bytes.len()).ok()?;
        let end = self.used.checked_add(len)?;
        if self.disabled || end > PROOF_SPOOL_CAP {
            return None;
        }
        if self.file.is_none() {
            match tempfile::tempfile() {
                Ok(f) => self.file = Some(f),
                Err(_) => {
                    self.disabled = true;
                    return None;
                }
            }
        }
        let f = self.file.as_mut()?;
        if f.seek(SeekFrom::Start(self.used))
            .and_then(|_| f.write_all(bytes))
            .is_err()
        {
            self.disabled = true;
            return None;
        }
        let slot = SpoolSlice {
            start: self.used,
            len,
        };
        self.used = end;
        Some(slot)
    }
    // No paths to reopen. A short/corrupted read is a proof error (caller
    // must check exact expected digest); a fresh operation revalidates all.
    fn read(&mut self, slot: SpoolSlice, offset: u64, len: usize) -> Result<Vec<u8>> {
        let n = u64::try_from(len)?;
        ensure!(
            len <= MAX_CONTAINER_BYTES
                && offset.checked_add(n).is_some_and(|z| z <= slot.len)
                && slot
                    .start
                    .checked_add(slot.len)
                    .is_some_and(|z| z <= self.used),
            "ciphertext spool slice outside authenticated bounds"
        );
        let start = slot
            .start
            .checked_add(offset)
            .context("ciphertext spool offset overflow")?;
        let f = self
            .file
            .as_mut()
            .context("verified ciphertext spool missing")?;
        f.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0; len];
        f.read_exact(&mut bytes)
            .context("verified ciphertext spool truncated")?;
        Ok(bytes)
    }
    fn read_checked(
        &mut self,
        slot: SpoolSlice,
        offset: u64,
        len: usize,
        expected: &str,
    ) -> Result<Vec<u8>> {
        let bytes = self.read(slot, offset, len)?;
        ensure!(
            sha(&bytes) == expected,
            "verified ciphertext spool slice digest differs"
        );
        Ok(bytes)
    }
}

#[derive(Default)]
struct Cache {
    heads: BTreeSet<String>,
    descriptors: BTreeMap<String, Container>,
    bytes: VecDeque<(String, Vec<u8>)>,
    range_unsupported: bool,
    // Present only for a single read-only retention proof.
    spool: Option<VerifiedSpool>,
    spooled: BTreeMap<String, SpoolSlice>,
}
/// A single authenticated map snapshot and bounded per-operation container
/// cache. Original paths remain valid in phase A. If a mapped destination
/// is damaged, fail closed rather than mask it as successful repair.
pub(super) struct UnitResolver<'a> {
    client: &'a DavClient,
    unit: &'a str,
    map: Option<StorageMap>,
    map_sha256: Option<String>,
    cache: Mutex<Cache>,
    full_container_only: bool,
}
pub(super) struct ResolvedCiphertext {
    pub bytes: Vec<u8>,
    pub original_etag: String,
    pub relocated: bool,
}
impl<'a> UnitResolver<'a> {
    pub(super) fn has_map(&self) -> bool {
        self.map.is_some()
    }
    pub(super) fn paged(&self) -> bool {
        self.map.as_ref().is_some_and(|m| m.format_version >= 2)
    }
    pub(super) fn storage_snapshot(&self) -> Option<(String, String)> {
        self.map
            .as_ref()
            .zip(self.map_sha256.as_ref())
            .map(|(m, h)| (m.generation.clone(), h.clone()))
    }
    pub(super) fn map_version(&self) -> u32 {
        self.map.as_ref().map(|m| m.format_version).unwrap_or(0)
    }
    fn direct_destination(&self, id: &CompactionObjectId) -> Result<Option<(Record, Container)>> {
        let Some((mut r, c)) = id.direct_record() else {
            return Ok(None);
        };
        id.validate()?;
        if let Some(m) = self.map.as_ref().and_then(|map| map.direct_move(&c.id)) {
            ensure!(
                m.source == c,
                "old direct container descriptor differs from authenticated move"
            );
            let b = self
                .map
                .as_ref()
                .unwrap()
                .bundle(&m.bundle_id)
                .context("bundle missing")?;
            r.position = m
                .position
                .checked_add(r.position)
                .context("direct slot offset overflow")?;
            ensure!(
                r.position
                    .checked_add(r.wire_bytes)
                    .is_some_and(|z| z <= b.wire_bytes),
                "direct slot beyond bundle"
            );
            r.container_id = b.id.clone();
            Ok(Some((r, b.clone())))
        } else {
            Ok(Some((r, c)))
        }
    }
    fn physical_path<'b>(&'b self, id: &'b str) -> [&'b str; 6] {
        if self.map.as_ref().is_some_and(|m| m.bundle(id).is_some()) {
            bundle_path(self.unit, id)
        } else {
            container_path(self.unit, id)
        }
    }
    pub(super) fn require_full_containers(mut self) -> Self {
        self.full_container_only = true;
        self
    }
    fn record(&self, id: &CompactionObjectId) -> Option<&Record> {
        self.map.as_ref().and_then(|m| m.record(id))
    }
    fn remember_descriptor(&self, c: &Container, cache: &mut Cache) -> Result<()> {
        if let Some(old) = cache.descriptors.get(&c.id) {
            ensure!(old == c, "conflicting authenticated container descriptors");
        } else {
            cache.descriptors.insert(c.id.clone(), c.clone());
        }
        Ok(())
    }
    fn verify_bundle_slices(&self, c: &Container, bytes: &[u8]) -> Result<()> {
        if let Some(map) = self.map.as_ref().filter(|m| m.bundle(&c.id).is_some()) {
            for mv in map.direct_moves.iter().filter(|m| m.bundle_id == c.id) {
                let a = mv.position as usize;
                let z = a
                    .checked_add(mv.source.wire_bytes as usize)
                    .context("bundle slice overflow")?;
                ensure!(
                    sha(bytes.get(a..z).context("bundle slice missing")?)
                        == mv.source.ciphertext_sha256,
                    "bundle source slice hash differs"
                );
            }
        }
        Ok(())
    }
    fn load_container(&self, c: &Container, cache: &mut Cache) -> Result<()> {
        self.remember_descriptor(c, cache)?;
        if let Some(i) = cache.bytes.iter().position(|(id, _)| id == &c.id) {
            let hit = cache.bytes.remove(i).unwrap();
            cache.bytes.push_back(hit);
            return Ok(());
        }
        // Do not transiently retain a third full wire container during a
        // miss. Integrity and the two-entry operation cache are unchanged.
        while cache.bytes.len() >= 2 {
            cache.bytes.pop_front();
        }
        let bytes = if let Some(slot) = cache.spooled.get(&c.id).copied() {
            let bytes = cache
                .spool
                .as_mut()
                .context("verified target spool absent")?
                .read_checked(slot, 0, c.wire_bytes as usize, &c.ciphertext_sha256)?;
            self.verify_bundle_slices(c, &bytes)?;
            bytes
        } else {
            let (bytes, tag) = self
                .client
                .get_tagged(&self.physical_path(&c.id), c.wire_bytes as usize)?
                .context("relocated container missing")?;
            ensure!(
                tag == c.etag
                    && bytes.len() as u64 == c.wire_bytes
                    && sha(&bytes) == c.ciphertext_sha256,
                "relocated container validator/length/hash mismatch"
            );
            self.verify_bundle_slices(c, &bytes)?;
            if let Some(slot) = cache.spool.as_mut().and_then(|s| s.append(&bytes)) {
                cache.spooled.insert(c.id.clone(), slot);
            }
            bytes
        };
        cache.heads.insert(c.id.clone());
        // At most two bounded wire containers retained per logical operation.
        while cache.bytes.len() >= 2 {
            cache.bytes.pop_front();
        }
        cache.bytes.push_back((c.id.clone(), bytes));
        Ok(())
    }
    // Retention only: consume the same completely authenticated physical
    // target as the historical file walker. Every legacy record still
    // receives its independent ciphertext and AEAD/AAD verification.
    fn verify_retained_batch(&self, b: &CompletedBatch, key: &dyn WireKey) -> Result<()> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow!("relocation cache poisoned"))?;
        self.load_container(&b.container, &mut cache)?;
        let bytes = &cache.bytes.back().context("verified target missing")?.1;
        verify_completed_batch_bytes(self.unit, b, key, bytes)
    }
    fn verify_retained_bundle(&self, c: &Container) -> Result<()> {
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow!("relocation cache poisoned"))?;
        self.load_container(c, &mut cache)
    }
    fn verify_retention_freshness(&self) -> Result<()> {
        ensure!(
            self.full_container_only,
            "retention freshness requires full physical proof"
        );
        let cache = self
            .cache
            .lock()
            .map_err(|_| anyhow!("relocation cache poisoned"))?;
        let map = self.map.as_ref().context("retention map missing")?;
        for c in map.containers.iter().chain(&map.bundles) {
            ensure!(
                cache.heads.contains(&c.id) && cache.descriptors.get(&c.id) == Some(c),
                "retention map target lacks complete authenticated physical proof"
            );
        }
        ensure!(
            cache.heads.len() == cache.descriptors.len(),
            "retention physical proof descriptor closure incomplete"
        );
        // Includes unrelocated original direct containers in addition to all
        // current map targets; both can hold reused immutable slot bytes.
        for (id, c) in &cache.descriptors {
            ensure!(
                cache.heads.contains(id),
                "retained physical descriptor has no full proof"
            );
            self.client.check_retained_physical_head(
                &self.physical_path(id),
                c.wire_bytes,
                &c.etag,
            )?;
        }
        Ok(())
    }
    pub(super) fn get(
        &self,
        id: &CompactionObjectId,
        max: usize,
    ) -> Result<Option<ResolvedCiphertext>> {
        // For ordinary, non-relocatable resource chunks avoid map identity
        // restrictions; no map can contain these (validated on load).
        let direct = self.direct_destination(id)?;
        if direct.is_some() {
            id.validate()?;
        }
        if let Some(record) = self.record(id).or_else(|| direct.as_ref().map(|v| &v.0)) {
            ensure!(
                record.wire_bytes <= max as u64,
                "relocated object exceeds requested bound"
            );
            let c = direct
                .as_ref()
                .map(|v| &v.1)
                .or_else(|| {
                    self.map
                        .as_ref()
                        .and_then(|m| m.container(&record.container_id))
                })
                .context("container missing")?;
            let mut cache = self
                .cache
                .lock()
                .map_err(|_| anyhow!("relocation cache poisoned"))?;
            self.remember_descriptor(c, &mut cache)?;
            // A verified operation-local slot never trusts an ETag alone:
            // the entire container was authenticated before append, and this
            // exact record ciphertext hash is checked again before AEAD.
            // Ordinary resolvers have no spool, and no proof uses Range here.
            if !cache.bytes.iter().any(|(id, _)| id == &c.id) {
                if let Some(slot) = cache.spooled.get(&c.id).copied() {
                    let bytes = cache
                        .spool
                        .as_mut()
                        .context("verified target spool absent")?
                        .read_checked(
                            slot,
                            record.position,
                            usize::try_from(record.wire_bytes)?,
                            &record.ciphertext_sha256,
                        )?;
                    return Ok(Some(ResolvedCiphertext {
                        bytes,
                        original_etag: record.source_etag.clone(),
                        relocated: true,
                    }));
                }
            }
            // Prefer exact bounded ranges for small records from larger
            // containers. A 200 means a server ignored Range: accept only
            // the complete verified bounded object, cache it and disable
            // further Range attempts for this operation.
            if !self.full_container_only
                && !cache.range_unsupported
                && !cache.bytes.iter().any(|(id, _)| id == &c.id)
                && c.wire_bytes >= 256 * 1024
                && record.wire_bytes <= c.wire_bytes / 4
            {
                let end = record
                    .position
                    .checked_add(record.wire_bytes)
                    .and_then(|x| x.checked_sub(1))
                    .context("range overflow")?;
                let response = self
                    .client
                    .request(Method::GET, &self.physical_path(&c.id))?
                    .header(RANGE, format!("bytes={}-{}", record.position, end))
                    .header(IF_MATCH, HeaderValue::from_str(&c.etag)?)
                    .header(ACCEPT_ENCODING, "identity")
                    .send()?;
                match response.status() {
                    StatusCode::PARTIAL_CONTENT => {
                        ensure!(
                            etag(response.headers())? == c.etag,
                            "range container validator changed"
                        );
                        let expected =
                            format!("bytes {}-{}/{}", record.position, end, c.wire_bytes);
                        ensure!(
                            response
                                .headers()
                                .get(CONTENT_RANGE)
                                .and_then(|v| v.to_str().ok())
                                == Some(expected.as_str()),
                            "invalid Content-Range for authenticated slot"
                        );
                        let bytes = read_bounded(response, record.wire_bytes as usize)?;
                        ensure!(
                            bytes.len() as u64 == record.wire_bytes
                                && sha(&bytes) == record.ciphertext_sha256,
                            "range ciphertext hash/length mismatch"
                        );
                        cache.heads.insert(c.id.clone());
                        return Ok(Some(ResolvedCiphertext {
                            bytes,
                            original_etag: record.source_etag.clone(),
                            relocated: true,
                        }));
                    }
                    StatusCode::OK => {
                        ensure!(
                            etag(response.headers())? == c.etag,
                            "range fallback validator changed"
                        );
                        while cache.bytes.len() >= 2 {
                            cache.bytes.pop_front();
                        }
                        let bytes = read_bounded(response, c.wire_bytes as usize)?;
                        ensure!(
                            bytes.len() as u64 == c.wire_bytes
                                && sha(&bytes) == c.ciphertext_sha256,
                            "range fallback full container hash/length mismatch"
                        );
                        self.verify_bundle_slices(c, &bytes)?;
                        cache.heads.insert(c.id.clone());
                        cache.range_unsupported = true;
                        while cache.bytes.len() >= 2 {
                            cache.bytes.pop_front();
                        }
                        cache.bytes.push_back((c.id.clone(), bytes));
                    }
                    StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED => {
                        cache.range_unsupported = true;
                    }
                    status => bail!("range request failed closed: {status}"),
                }
            }
            self.load_container(c, &mut cache)?;
            let data = &cache.bytes.back().unwrap().1;
            let start = record.position as usize;
            let end = start
                .checked_add(record.wire_bytes as usize)
                .context("relocation range overflow")?;
            let bytes = data
                .get(start..end)
                .context("relocation range outside verified container")?
                .to_vec();
            ensure!(
                sha(&bytes) == record.ciphertext_sha256,
                "relocated record ciphertext hash mismatch"
            );
            return Ok(Some(ResolvedCiphertext {
                bytes,
                original_etag: record.source_etag.clone(),
                relocated: true,
            }));
        }
        let source = id.source_path(self.unit);
        Ok(self
            .client
            .get_tagged(&path_refs(&source), max)?
            .map(|(bytes, original_etag)| ResolvedCiphertext {
                bytes,
                original_etag,
                relocated: false,
            }))
    }
    /// None -> original path HEAD should be checked by the caller. A mapped
    /// ref uses the *container* validator, never a fabricated old ETag.
    pub(super) fn mapped_intact(&self, id: &CompactionObjectId) -> Result<Option<bool>> {
        let direct = self.direct_destination(id)?;
        if direct.is_some() {
            id.validate()?;
        }
        let Some(r) = self.record(id).or_else(|| direct.as_ref().map(|v| &v.0)) else {
            return Ok(None);
        };
        let c = direct
            .as_ref()
            .map(|v| &v.1)
            .or_else(|| self.map.as_ref().and_then(|m| m.container(&r.container_id)))
            .context("container missing")?;
        let mut cache = self
            .cache
            .lock()
            .map_err(|_| anyhow!("relocation cache poisoned"))?;
        self.remember_descriptor(c, &mut cache)?;
        if cache.heads.contains(&c.id) {
            return Ok(Some(true));
        }
        let res = self
            .client
            .request(Method::HEAD, &self.physical_path(&c.id))?
            .header(IF_MATCH, HeaderValue::from_str(&c.etag)?)
            .send()?;
        ensure!(
            res.status() == StatusCode::OK,
            "mapped container HEAD missing/changed: {}",
            res.status()
        );
        let size = res
            .headers()
            .get(CONTENT_LENGTH)
            .context("mapped HEAD missing length")?
            .to_str()?
            .parse::<u64>()?;
        ensure!(
            etag(res.headers())? == c.etag && size == c.wire_bytes,
            "mapped container validator/length changed"
        );
        cache.heads.insert(c.id.clone());
        Ok(Some(true))
    }
}
impl DavClient {
    // Freshness guard only, after authenticating full physical bytes in
    // this proof. Never substitutes a validator for a ciphertext digest.
    fn check_retained_physical_head(
        &self,
        path: &[&str],
        wire_bytes: u64,
        expected_tag: &str,
    ) -> Result<()> {
        strong_tag(expected_tag)?;
        let response = self.request(Method::HEAD, path)?.send()?;
        ensure!(
            response.status() == StatusCode::OK,
            "retained physical target HEAD failed {}",
            response.status()
        );
        let length = response
            .headers()
            .get(CONTENT_LENGTH)
            .context("retained physical target missing length")?
            .to_str()?
            .parse::<u64>()?;
        ensure!(
            length == wire_bytes && etag(response.headers())? == expected_tag,
            "retained physical target validator or length changed"
        );
        Ok(())
    }
    fn read_storage_map(&self, unit: &str, head: &Head, key: &dyn WireKey) -> Result<StorageMap> {
        let map = self.read_storage_map_using(unit, head, key, &mut |generation, page, max| {
            self.read_map_ciphertext(unit, generation, page, max)
        })?;
        if map.live_ancestry.is_some() {
            self.verify_live_archive_dependency(&map, key)?;
        }
        Ok(map)
    }

    fn read_map_ciphertext(
        &self,
        unit: &str,
        generation: &str,
        page: Option<usize>,
        max: usize,
    ) -> Result<Vec<u8>> {
        if let Some(index) = page {
            let name = format!("{index:08}.enc");
            self.get_optional(&page_path(unit, generation, &name), max)?
                .context("authenticated page missing")
        } else {
            self.get_optional(&map_path(unit, generation), max)?
                .context("published relocation map missing")
        }
    }

    fn read_storage_map_using<F>(
        &self,
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
        load: &mut F,
    ) -> Result<StorageMap>
    where
        F: FnMut(&str, Option<usize>, usize) -> Result<Vec<u8>>,
    {
        Self::decode_storage_map_using(unit, head, key, load)
    }

    fn decode_storage_map_using<F>(
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
        load: &mut F,
    ) -> Result<StorageMap>
    where
        F: FnMut(&str, Option<usize>, usize) -> Result<Vec<u8>>,
    {
        let generation = head
            .plan_id
            .as_deref()
            .context("storage map not published")?;
        validate_plan(generation)?;
        let bytes = load(generation, None, MAX_MAP_BYTES + ENVELOPE_OVERHEAD)?;
        ensure!(
            bytes.len() <= MAX_MAP_BYTES + ENVELOPE_OVERHEAD,
            "map loader exceeded root bound"
        );
        let plain = unseal(key, &map_aad(unit, generation), &bytes)?;
        ensure!(
            head.manifest_sha256.as_deref() == Some(sha(&plain).as_str()),
            "relocation map digest differs from STORAGEHEAD"
        );
        let version = serde_json::from_slice::<serde_json::Value>(&plain)?
            .get("format_version")
            .and_then(|v| v.as_u64())
            .context("map format missing")?;
        if version == 1 {
            let map: StorageMap = serde_json::from_slice(&plain)?;
            map.validate(unit, generation)?;
            return Ok(map);
        }
        ensure!(
            matches!(version, 2 | 3 | 4) && plain.len() <= PAGE_BYTES,
            "unsupported or oversized paged map"
        );
        let root: PagedRoot = serde_json::from_slice(&plain)?;
        let mut map = root.header;
        ensure!(
            map.format_version as u64 == version
                && map.unit_id == unit
                && map.generation == generation,
            "paged map header identity/version differs"
        );
        ensure!(
            map.records.is_empty()
                && map.containers.is_empty()
                && root.records <= MAX_RECORDS
                && root.containers <= MAX_RECORDS
                && map.bundles.is_empty()
                && map.direct_moves.is_empty()
                && root.bundles <= MAX_RECORDS
                && root.direct_moves <= MAX_RECORDS
                && (version >= 3 || (root.bundles == 0 && root.direct_moves == 0))
                && root.pages.len() <= 4 * MAX_RECORDS,
            "invalid page inventory bounds"
        );
        let mut previous: BTreeMap<String, String> = BTreeMap::new();
        let mut total = 0usize;
        for (index, p) in root.pages.iter().enumerate() {
            ensure!(
                p.index == index && p.count > 0 && p.count <= 256 && p.bytes <= PAGE_BYTES,
                "invalid page descriptor"
            );
            validate_sha(&p.sha256)?;
            total = total
                .checked_add(p.bytes)
                .context("page aggregate overflow")?;
            ensure!(total <= PAGED_TOTAL_BYTES, "page aggregate exceeds bound");
            let enc = load(generation, Some(index), p.bytes + ENVELOPE_OVERHEAD)?;
            ensure!(
                enc.len() == p.bytes + ENVELOPE_OVERHEAD,
                "page ciphertext length mismatch"
            );
            let body = unseal(key, &page_aad(unit, generation, index), &enc)?;
            ensure!(
                body.len() == p.bytes && sha(&body) == p.sha256,
                "page digest mismatch"
            );
            let page: MapPage = serde_json::from_slice(&body)?;
            let (kind, keys) = page_keys(unit, &page);
            ensure!(
                kind == p.kind
                    && keys.len() == p.count
                    && keys.first() == Some(&p.first)
                    && keys.last() == Some(&p.last)
                    && keys.windows(2).all(|w| w[0] < w[1]),
                "page keys mismatch"
            );
            ensure!(
                previous.get(&kind).is_none_or(|v| v < &p.first),
                "overlapping map page keys"
            );
            previous.insert(kind, p.last.clone());
            match page {
                MapPage::Records(v) => map.records.extend(v),
                MapPage::Containers(v) => map.containers.extend(v),
                MapPage::Bundles(v) => map.bundles.extend(v),
                MapPage::DirectMoves(v) => map.direct_moves.extend(v),
            }
            ensure!(
                map.records.len() <= root.records
                    && map.containers.len() <= root.containers
                    && map.bundles.len() <= root.bundles
                    && map.direct_moves.len() <= root.direct_moves,
                "page count overflow"
            );
        }
        ensure!(
            map.records.len() == root.records
                && map.containers.len() == root.containers
                && map.bundles.len() == root.bundles
                && map.direct_moves.len() == root.direct_moves,
            "incomplete paged map"
        );
        map.records.sort_by(|a, b| a.object.cmp(&b.object));
        map.containers.sort_by(|a, b| a.id.cmp(&b.id));
        map.bundles.sort_by(|a, b| a.id.cmp(&b.id));
        map.direct_moves
            .sort_by(|a, b| a.source.id.cmp(&b.source.id));
        map.validate(unit, generation)?;
        Ok(map)
    }
    pub(super) fn unit_resolver<'a>(
        &'a self,
        unit: &'a str,
        key: &dyn WireKey,
    ) -> Result<UnitResolver<'a>> {
        validate_unit(unit)?;
        let (map, map_sha256) = match self.get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)? {
            Some((head, _)) if head.plan_id.is_some() => (
                Some(self.read_storage_map(unit, &head, key)?),
                head.manifest_sha256,
            ),
            _ => (None, None),
        };
        Ok(UnitResolver {
            client: self,
            unit,
            map,
            map_sha256,
            cache: Mutex::new(Cache::default()),
            full_container_only: false,
        })
    }
    /// The same DIRHEAD lock used by every storage-format migration guards
    /// the last pre-CAS storage pointer check. An in-flight current client
    /// cannot commit a cached gate4 upload after root4 publication, even
    /// when a fault interrupts the subsequent gate5 PUT.
    pub(super) fn publish_directory_guarded(
        &self,
        unit: &str,
        tag: &str,
        head: &Head,
        key: &dyn WireKey,
        expected_storage: Option<(String, String)>,
    ) -> Result<()> {
        self.publish_pointer_guarded(&["units",unit,DIR_HEAD],tag,head,key,&aad(unit,DIR_CONTEXT),||{
            let latest=self.get_head_at(unit,key,STORAGE_HEAD,STORAGE_CONTEXT)?.and_then(|(h,_)|h.plan_id.zip(h.manifest_sha256));
            ensure!(latest==expected_storage,"storage map changed during directory upload; staged journal and old HEAD retained");
            Ok(())
        })
    }
    fn source_metadata(
        &self,
        unit: &str,
        id: &CompactionObjectId,
    ) -> Result<Option<(String, u64)>> {
        let path = id.source_path(unit);
        let r = self.request(Method::HEAD, &path_refs(&path))?.send()?;
        if r.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        ensure!(
            r.status() == StatusCode::OK,
            "source HEAD failed: {}",
            r.status()
        );
        let size = r
            .headers()
            .get(CONTENT_LENGTH)
            .context("source HEAD missing length")?
            .to_str()?
            .parse::<u64>()?;
        Ok(Some((etag(r.headers())?, size)))
    }
    /// Read-only authenticated history inventory; not a PROPFIND-based
    /// orphan classifier. Unknown/unpublished objects are never deletable.
    pub fn plan_unit_compaction(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_container_bytes: usize,
    ) -> Result<UnitCompactionPlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        ensure!(
            (1024..=MAX_CONTAINER_BYTES).contains(&target_container_bytes),
            "container target must be 1KiB–64MiB"
        );
        let (head, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("unit has no published directory HEAD")?;
        let plan_id = head
            .plan_id
            .clone()
            .context("unit has no committed directory revision")?;
        let head_hash = head
            .manifest_sha256
            .clone()
            .context("unit HEAD digest missing")?;
        let resolver = self.unit_resolver(unit, key)?;
        ensure!(
            head.format_version == 1 || resolver.has_map(),
            "version-gated unit missing authenticated storage map"
        );
        ensure!(
            head.format_version < 3 || resolver.map_version() + 1 >= head.format_version,
            "gated unit missing required authenticated map"
        );
        ensure!(
            resolver.map_version() < 3 || head.format_version == resolver.map_version() + 1,
            "direct map gate incomplete; resume direct consolidation"
        );
        let mut manifest_head = head.clone();
        let mut seen = BTreeSet::new();
        let mut objects = BTreeSet::new();
        let mut media = BTreeSet::new();
        loop {
            let m = self.read_dir_manifest_resolved(unit, &manifest_head, key, &resolver)?;
            ensure!(
                seen.len() < MAX_HISTORY && seen.insert(m.plan_id.clone()),
                "unit history too long or cyclic; compaction blocked"
            );
            if seen.len() == 1 {
                ensure!(
                    m.transport.is_some(),
                    "phase A compaction only supports typed packed/control units"
                );
            }
            objects.insert(CompactionObjectId::manifest(
                &m.plan_id,
                manifest_head
                    .manifest_sha256
                    .as_deref()
                    .context("missing historical manifest digest")?,
            ));
            for f in &m.files {
                for c in &f.chunks {
                    if c.direct_locator.is_some() {
                        continue;
                    }
                    let id = CompactionObjectId::chunk(f, c);
                    if f.segmented && appendable_pack_path(&f.relative_path) {
                        objects.insert(id);
                    } else {
                        media.insert(id);
                    }
                }
            }
            match (&m.parent_plan_id, &m.parent_manifest_sha256) {
                (None, None) => break,
                (Some(p), Some(h)) => {
                    manifest_head = Head {
                        format_version: 1,
                        plan_id: Some(p.clone()),
                        manifest_sha256: Some(h.clone()),
                    }
                }
                _ => bail!("invalid historical manifest predecessor"),
            }
            ensure!(
                objects.len() <= MAX_RECORDS && media.len() <= MAX_RECORDS * 20,
                "compaction inventory exceeds phase A bounds"
            );
        }
        let mut seen_paths: BTreeSet<Vec<String>> = resolver
            .map
            .as_ref()
            .map(|m| {
                m.records
                    .iter()
                    .map(|r| r.object.source_path(unit))
                    .collect()
            })
            .unwrap_or_default();
        let mut candidates = vec![];
        let mut skipped = 0;
        let mut skipped_bytes = 0u64;
        for object in objects {
            if resolver.record(&object).is_some() {
                continue;
            }
            ensure!(
                seen_paths.insert(object.source_path(unit)),
                "same original path has conflicting authenticated identities; compaction blocked"
            );
            let (tag, wire) = self
                .source_metadata(unit, &object)?
                .context("unmapped original object missing; compaction blocked")?;
            if let CompactionObjectId::Chunk {
                length,
                original_etag,
                ..
            } = &object
            {
                ensure!(
                    wire == length + ENVELOPE_OVERHEAD as u64 && tag == *original_etag,
                    "original chunk validator/length changed; scrub before compaction"
                );
            }
            if wire > target_container_bytes as u64 {
                skipped += 1;
                skipped_bytes = skipped_bytes.saturating_add(wire);
                continue;
            }
            ensure!(
                wire >= ENVELOPE_OVERHEAD as u64,
                "source ciphertext truncated"
            );
            candidates.push(CompactionCandidate {
                object,
                source_etag: tag,
                wire_bytes: wire,
            });
        }
        let mapped = resolver.map.as_ref().map(|m| m.records.len()).unwrap_or(0);
        ensure!(
            mapped.saturating_add(candidates.len()) <= MAX_RECORDS,
            "relocation map record limit; paging required before further compaction"
        );
        let groups = group_candidates(&candidates, target_container_bytes);
        let (storage_generation, storage_map_sha256) = match &resolver.map {
            Some(m) => (Some(m.generation.clone()), resolver.map_sha256.clone()),
            None => (None, None),
        };
        Ok(UnitCompactionPlan {
            paged_map: head.format_version >= 3 || resolver.paged(),
            unit_id: unit.into(),
            directory_plan_id: plan_id,
            directory_manifest_sha256: head_hash,
            directory_etag: dt,
            storage_generation,
            storage_map_sha256,
            target_container_bytes,
            candidate_wire_bytes: candidates.iter().map(|c| c.wire_bytes).sum(),
            historical_manifests: seen.len(),
            mapped_objects: mapped,
            skipped_large_objects: skipped,
            skipped_large_wire_bytes: skipped_bytes,
            untouched_media_objects: media.len(),
            estimated_new_containers: groups.len(),
            candidates,
        })
    }
}
impl DavClient {
    pub fn plan_unit_paged_compaction(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_container_bytes: usize,
    ) -> Result<UnitCompactionPlan> {
        self.ensure_wire_key(key)?;
        let mut p = self.plan_unit_compaction(unit, key, target_container_bytes)?;
        p.paged_map = true;
        Ok(p)
    }
}
fn group_candidates(candidates: &[CompactionCandidate], target: usize) -> Vec<Vec<usize>> {
    let mut groups = vec![];
    let mut current = vec![];
    let mut size = 0u64;
    for (i, c) in candidates.iter().enumerate() {
        if !current.is_empty() && size + c.wire_bytes > target as u64 {
            groups.push(std::mem::take(&mut current));
            size = 0;
        }
        current.push(i);
        size += c.wire_bytes;
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Batch {
    id: String,
    indices: Vec<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct CompletedBatch {
    container: Container,
    records: Vec<Record>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CompactionJournal {
    format_version: u32,
    server: String,
    approved: UnitCompactionPlan,
    candidate_generation: String,
    storage_baseline_etag: Option<String>,
    batches: Vec<Batch>,
    completed: Vec<CompletedBatch>,
}
fn journal_aad(unit: &str, server: &str) -> String {
    aad(
        unit,
        &format!("COMPACTION-JOURNAL-V3/{}", sha(server.as_bytes())),
    )
}
fn validate_journal_path(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            ensure!(
                m.is_file() && !m.file_type().is_symlink(),
                "compaction journal must be ordinary file"
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    m.file_attributes() & 0x400 == 0,
                    "journal reparse point refused"
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        Err(e) => return Err(e.into()),
    }
    Ok(())
}
fn save_journal(path: &Path, j: &CompactionJournal, key: &dyn WireKey) -> Result<()> {
    validate_journal_path(path)?;
    let plain = serde_json::to_vec(j)?;
    ensure!(
        plain.len() <= MAX_JOURNAL_BYTES,
        "compaction journal exceeds limit"
    );
    let envelope = seal(key, &journal_aad(&j.approved.unit_id, &j.server), &plain)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let m = fs::symlink_metadata(parent)?;
    ensure!(
        m.is_dir() && !m.file_type().is_symlink(),
        "compaction journal parent must be a real directory"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "journal parent reparse point refused"
        );
    }
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.as_file_mut().write_all(&envelope)?;
    temp.as_file_mut().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn load_journal(
    path: &Path,
    unit: &str,
    server: &str,
    key: &dyn WireKey,
) -> Result<Option<CompactionJournal>> {
    validate_journal_path(path)?;
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        m.len() <= MAX_JOURNAL_BYTES as u64 + ENVELOPE_OVERHEAD as u64,
        "compaction journal exceeds limit"
    );
    let plain = unseal(key, &journal_aad(unit, server), &fs::read(path)?)?;
    Ok(Some(serde_json::from_slice(&plain)?))
}
fn validate_journal(
    j: &CompactionJournal,
    approved: &UnitCompactionPlan,
    server: &str,
) -> Result<()> {
    ensure!(
        j.format_version == 1 && j.server == server && &j.approved == approved,
        "compaction journal belongs to another approved plan/server"
    );
    validate_plan(&j.candidate_generation)?;
    ensure!(
        j.completed.len() <= j.batches.len() && j.batches.len() <= MAX_RECORDS,
        "invalid saved compaction progress"
    );
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for batch in &j.batches {
        validate_plan(&batch.id)?;
        ensure!(
            ids.insert(&batch.id) && !batch.indices.is_empty(),
            "duplicate/empty compaction batch"
        );
        let mut bytes = 0u64;
        for &i in &batch.indices {
            ensure!(seen.insert(i), "duplicate compaction object in journal");
            bytes = bytes
                .checked_add(
                    approved
                        .candidates
                        .get(i)
                        .context("invalid journal candidate index")?
                        .wire_bytes,
                )
                .context("compaction batch overflow")?;
        }
        ensure!(
            bytes <= approved.target_container_bytes as u64,
            "journal batch exceeds approved bound"
        );
    }
    ensure!(
        seen.len() == approved.candidates.len(),
        "compaction journal does not cover approved candidates"
    );
    if let Some(tag) = &j.storage_baseline_etag {
        strong_tag(tag)?;
    }
    for (b, c) in j.batches.iter().zip(&j.completed) {
        ensure!(
            b.id == c.container.id && b.indices.len() == c.records.len(),
            "completed compaction batch differs from journal"
        );
        let mut pos = 0u64;
        for (&i, r) in b.indices.iter().zip(&c.records) {
            let a = &approved.candidates[i];
            ensure!(
                r.object == a.object
                    && r.source_etag == a.source_etag
                    && r.wire_bytes == a.wire_bytes
                    && r.container_id == b.id
                    && r.position == pos,
                "completed record differs from approved object"
            );
            validate_sha(&r.ciphertext_sha256)?;
            pos += r.wire_bytes;
        }
        ensure!(
            pos == c.container.wire_bytes,
            "completed container length differs"
        );
        validate_sha(&c.container.ciphertext_sha256)?;
        strong_tag(&c.container.etag)?;
    }
    Ok(())
}
impl DavClient {
    fn prepare_storage(&self, unit: &str) -> Result<()> {
        self.probe_webdav_write_capabilities()?;
        self.mkcol(&["units", unit, "storage"])?;
        self.mkcol(&["units", unit, "storage", "v3"])?;
        self.mkcol(&["units", unit, "storage", "v3", "containers"])?;
        self.mkcol(&["units", unit, "storage", "v3", "maps"])?;
        Ok(())
    }
    fn original_ciphertext(
        &self,
        unit: &str,
        c: &CompactionCandidate,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        c.object.validate()?;
        let source = c.object.source_path(unit);
        let (bytes, tag) = self
            .get_tagged(&path_refs(&source), c.wire_bytes as usize)?
            .context("approved original ciphertext missing")?;
        ensure!(
            tag == c.source_etag && bytes.len() as u64 == c.wire_bytes,
            "approved source changed; compaction aborted"
        );
        c.object.verify_ciphertext(unit, &bytes, key)?;
        Ok(bytes)
    }
    pub(super) fn put_raw_container(
        &self,
        unit: &str,
        id: &str,
        bytes: &[u8],
    ) -> std::result::Result<String, PartFailure> {
        self.put_raw_at(&container_path(unit, id), bytes)
    }
    fn put_raw_at(&self, path: &[&str], bytes: &[u8]) -> std::result::Result<String, PartFailure> {
        let verify = |existing: Vec<u8>, tag: String| -> std::result::Result<String, PartFailure> {
            if existing == bytes {
                Ok(tag)
            } else {
                Err(PartFailure::Collision)
            }
        };
        if let Some((data, tag)) = self.get_tagged(&path, bytes.len())? {
            return verify(data, tag);
        }
        let mut error = None;
        for attempt in 0..3 {
            match self
                .request(Method::PUT, &path)?
                .header(IF_NONE_MATCH, "*")
                .body(bytes.to_vec())
                .send()
            {
                Ok(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                    return Err(PartFailure::TooLarge)
                }
                Ok(r)
                    if r.status().is_success() || r.status() == StatusCode::PRECONDITION_FAILED =>
                {
                    ()
                }
                Ok(r)
                    if r.status().is_server_error()
                        || r.status() == StatusCode::TOO_MANY_REQUESTS =>
                {
                    error = Some(anyhow!("container PUT failed {}", r.status()))
                }
                Ok(r) => return Err(anyhow!("container PUT failed {}", r.status()).into()),
                Err(e) => error = Some(anyhow!(e)),
            }
            match self.get_tagged(&path, bytes.len()) {
                Ok(Some((data, tag))) => return verify(data, tag),
                Ok(None) => (),
                Err(e) => error = Some(e),
            }
            if attempt < 2 {
                thread::sleep(Duration::from_millis(250 * (1 << attempt)));
            }
        }
        Err(error
            .unwrap_or_else(|| anyhow!("container PUT unconfirmed"))
            .into())
    }
    fn upload_compaction_batch(
        &self,
        j: &CompactionJournal,
        b: &Batch,
        key: &dyn WireKey,
    ) -> std::result::Result<CompletedBatch, PartFailure> {
        let unit = &j.approved.unit_id;
        let mut bytes = vec![];
        let mut records = vec![];
        for &i in &b.indices {
            let a = &j.approved.candidates[i];
            let data = self.original_ciphertext(unit, a, key)?;
            records.push(Record {
                object: a.object.clone(),
                source_etag: a.source_etag.clone(),
                container_id: b.id.clone(),
                position: bytes.len() as u64,
                wire_bytes: data.len() as u64,
                ciphertext_sha256: sha(&data),
            });
            bytes.extend_from_slice(&data);
        }
        if bytes.len() > j.approved.target_container_bytes || bytes.len() > MAX_CONTAINER_BYTES {
            return Err(anyhow!("container exceeds approved wire cap").into());
        }
        let tag = self.put_raw_container(unit, &b.id, &bytes)?;
        Ok(CompletedBatch {
            container: Container {
                id: b.id.clone(),
                wire_bytes: bytes.len() as u64,
                ciphertext_sha256: sha(&bytes),
                etag: tag,
            },
            records,
        })
    }
    fn verify_completed_batch(
        &self,
        unit: &str,
        b: &CompletedBatch,
        key: &dyn WireKey,
    ) -> Result<()> {
        let c = &b.container;
        let (bytes, tag) = self
            .get_tagged(&container_path(unit, &c.id), c.wire_bytes as usize)?
            .context("prepared relocation container missing")?;
        ensure!(
            tag == c.etag
                && bytes.len() as u64 == c.wire_bytes
                && sha(&bytes) == c.ciphertext_sha256,
            "prepared relocation container changed"
        );
        verify_completed_batch_bytes(unit, b, key, &bytes)
    }
    fn build_map(&self, j: &CompactionJournal, key: &dyn WireKey) -> Result<StorageMap> {
        ensure!(
            j.completed.len() == j.batches.len(),
            "compaction batches incomplete"
        );
        let (mut containers, mut records, bundles, direct_moves, prior_version, live_ancestry) =
            match (
                &j.approved.storage_generation,
                &j.approved.storage_map_sha256,
            ) {
                (Some(id), Some(hash)) => {
                    let prior = self.read_storage_map(
                        &j.approved.unit_id,
                        &Head {
                            format_version: 1,
                            plan_id: Some(id.clone()),
                            manifest_sha256: Some(hash.clone()),
                        },
                        key,
                    )?;
                    (
                        prior.containers,
                        prior.records,
                        prior.bundles,
                        prior.direct_moves,
                        prior.format_version,
                        prior.live_ancestry,
                    )
                }
                (None, None) => (vec![], vec![], vec![], vec![], 1, None),
                _ => bail!("invalid approved storage baseline"),
            };
        for b in &j.completed {
            containers.push(b.container.clone());
            records.extend(b.records.clone());
        }
        containers.sort_by(|a, b| a.id.cmp(&b.id));
        records.sort_by(|a, b| a.object.cmp(&b.object));
        let m = StorageMap {
            format_version: prior_version.max(if j.approved.paged_map { 2 } else { 1 }),
            unit_id: j.approved.unit_id.clone(),
            generation: j.candidate_generation.clone(),
            parent_generation: j.approved.storage_generation.clone(),
            parent_sha256: j.approved.storage_map_sha256.clone(),
            based_on_directory_plan: j.approved.directory_plan_id.clone(),
            based_on_directory_sha256: j.approved.directory_manifest_sha256.clone(),
            containers,
            records,
            bundles,
            direct_moves,
            live_ancestry,
        };
        m.validate(&m.unit_id, &m.generation)?;
        ensure!(
            j.approved.paged_map || serde_json::to_vec(&m)?.len() <= MAX_MAP_BYTES,
            "relocation map exceeds phase A byte limit; source objects retained"
        );
        Ok(m)
    }
    fn matches_storage_base(head: &Head, p: &UnitCompactionPlan) -> bool {
        head.plan_id == p.storage_generation && head.manifest_sha256 == p.storage_map_sha256
    }
    fn matches_dir_plan(head: &Head, p: &UnitCompactionPlan) -> bool {
        head.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
            && head.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str())
    }
    fn publish_storage_and_gate(
        &self,
        j: &CompactionJournal,
        map_head: &Head,
        gate_version: u32,
        key: &dyn WireKey,
    ) -> Result<()> {
        let p = &j.approved;
        let unit = &p.unit_id;
        let dir_path = ["units", unit, DIR_HEAD];
        let token = self.lock_pointer(&dir_path)?;
        let result = (|| -> Result<()> {
            let (dir, tag) = self
                .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .context("directory HEAD disappeared before compaction commit")?;
            ensure!(
                Self::matches_dir_plan(&dir, p),
                "directory HEAD advanced since compaction approval; old data retained"
            );
            let (storage, storage_tag) = self
                .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .context("storage HEAD disappeared")?;
            if storage != *map_head {
                ensure!(
                    tag == p.directory_etag,
                    "directory validator changed before compaction map publication"
                );
                ensure!(
                    Self::matches_storage_base(&storage, p)
                        && Some(&storage_tag) == j.storage_baseline_etag.as_ref(),
                    "storage HEAD changed since compaction approval"
                );
                self.publish_at(
                    unit,
                    &storage_tag,
                    map_head,
                    key,
                    STORAGE_HEAD,
                    STORAGE_CONTEXT,
                )?;
            }
            // Same plan/hash, only version gate. An old in-flight directory
            // writer with a prior ETag fails; no logical revision rewritten.
            if dir.format_version < gate_version {
                ensure!(
                    tag == p.directory_etag,
                    "directory validator changed before version gate"
                );
                let gate = Head {
                    format_version: gate_version,
                    plan_id: dir.plan_id.clone(),
                    manifest_sha256: dir.manifest_sha256.clone(),
                };
                let encoded = seal(key, &aad(unit, DIR_CONTEXT), &serde_json::to_vec(&gate)?)?;
                let response = self
                    .request(Method::PUT, &dir_path)?
                    .header(IF_MATCH, HeaderValue::from_str(&tag)?)
                    .header("If", HeaderValue::from_str(&format!("({token})"))?)
                    .body(encoded)
                    .send();
                if let Ok(ref r) = response {
                    ensure!(
                        r.status().is_success(),
                        "directory version gate PUT failed {}",
                        r.status()
                    );
                }
                let (confirmed, _) = self
                    .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                    .context("directory gate confirmation missing")?;
                ensure!(
                    confirmed == gate,
                    "directory version gate commit unconfirmed; map/copies retained"
                );
            }
            Ok(())
        })();
        let release = self.unlock_pointer(&dir_path, &token);
        result?;
        release
            .context("compaction committed but directory unlock failed; resume after lock expiry")
    }
    /// Execute only a freshly reviewed authenticated plan, or resume the
    /// exact encrypted journal. Never DELETE any original or candidate.
    pub fn execute_unit_compaction(
        &self,
        approved: &UnitCompactionPlan,
        key: &dyn WireKey,
        journal: &Path,
    ) -> Result<UnitCompactionReport> {
        self.ensure_wire_key(key)?;
        validate_unit(&approved.unit_id)?;
        ensure!(
            approved.candidates.len() <= MAX_RECORDS,
            "approved compaction plan exceeds limit"
        );
        let unit = &approved.unit_id;
        let server = self.base.to_string();
        let existing = load_journal(journal, unit, &server, key)?;
        let resumed = existing.is_some();
        let mut j = if let Some(j) = existing {
            validate_journal(&j, approved, &server)?;
            j
        } else {
            let fresh = if approved.paged_map {
                self.plan_unit_paged_compaction(unit, key, approved.target_container_bytes)?
            } else {
                self.plan_unit_compaction(unit, key, approved.target_container_bytes)?
            };
            ensure!(
                &fresh == approved,
                "approved compaction plan stale or modified; review fresh inventory"
            );
            if approved.candidates.is_empty()
                && (!approved.paged_map
                    || self
                        .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                        .is_some_and(|(h, _)| h.format_version >= 3))
            {
                let map = self.unit_resolver(unit, key)?.map;
                let version = self
                    .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                    .map(|(h, _)| h.format_version);
                let gated = version.is_some_and(|v| v >= 2);
                return Ok(UnitCompactionReport {
                    directory_format_version: version,
                    storage_map_format_version: map.as_ref().map(|m| m.format_version),
                    map_pages: map.as_ref().map_or(0, StorageMap::page_count),
                    unit_id: unit.clone(),
                    storage_generation: approved.storage_generation.clone(),
                    storage_map_sha256: approved.storage_map_sha256.clone(),
                    directory_plan_id: approved.directory_plan_id.clone(),
                    relocated_objects: 0,
                    new_containers: 0,
                    duplicated_ciphertext_bytes: 0,
                    total_mapped_objects: approved.mapped_objects,
                    total_containers: map.as_ref().map(|m| m.containers.len()).unwrap_or(0),
                    deleted_objects: 0,
                    directory_version_gated: gated,
                    resumed: false,
                });
            }
            let batches = group_candidates(&approved.candidates, approved.target_container_bytes)
                .into_iter()
                .map(|indices| Batch {
                    id: Uuid::new_v4().to_string(),
                    indices,
                })
                .collect();
            let j = CompactionJournal {
                format_version: 1,
                server: server.clone(),
                approved: approved.clone(),
                candidate_generation: Uuid::new_v4().to_string(),
                storage_baseline_etag: None,
                batches,
                completed: vec![],
            };
            save_journal(journal, &j, key)?;
            j
        };
        validate_journal(&j, approved, &server)?;
        // Re-check exact unit state before any real candidate write. A map
        // ACK-loss retry may already have gated this same exact plan.
        let (dir, tag) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            Self::matches_dir_plan(&dir, approved),
            "directory HEAD changed; compaction candidate retained"
        );
        self.prepare_storage(unit)?;
        let (storage, storage_tag) =
            self.ensure_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?;
        let already_published = storage.plan_id.as_deref() == Some(j.candidate_generation.as_str());
        if already_published {
            ensure!(
                j.completed.len() == j.batches.len(),
                "published map not backed by complete durable journal"
            );
        } else {
            ensure!(
                Self::matches_storage_base(&storage, approved) && tag == approved.directory_etag,
                "compaction approved predecessor changed"
            );
            if let Some(expected) = &j.storage_baseline_etag {
                ensure!(
                    expected == &storage_tag,
                    "storage validator changed since transaction"
                );
            } else {
                j.storage_baseline_etag = Some(storage_tag);
                save_journal(journal, &j, key)?;
            }
        }
        for b in &j.completed {
            self.verify_completed_batch(unit, b, key)?;
        }
        if !already_published {
            while j.completed.len() < j.batches.len() {
                let i = j.completed.len();
                let batch = j.batches[i].clone();
                match self.upload_compaction_batch(&j,&batch,key){
                    Ok(done)=>{j.completed.push(done);save_journal(journal,&j,key)?;}
                    Err(PartFailure::TooLarge) if batch.indices.len()>1=>{
                        let mid=batch.indices.len()/2;
                        let left=Batch{id:Uuid::new_v4().to_string(),indices:batch.indices[..mid].to_vec()};
                        let right=Batch{id:Uuid::new_v4().to_string(),indices:batch.indices[mid..].to_vec()};
                        j.batches.splice(i..i+1,[left,right]);save_journal(journal,&j,key)?;
                    }
                    Err(PartFailure::TooLarge)=>bail!("413 for single original record; original retained, choose smaller object set"),
                    Err(PartFailure::Collision)=>bail!("immutable container collision; journal and originals retained"),
                    Err(PartFailure::Other(e))=>return Err(e),
                }
            }
        }
        let map = self.build_map(&j, key)?;
        if map.format_version >= 3 {
            self.verify_all_bundles(unit, &map)?;
        }
        if approved.paged_map {
            for container in &map.containers {
                self.verify_completed_batch(
                    unit,
                    &CompletedBatch {
                        container: container.clone(),
                        records: map
                            .records
                            .iter()
                            .filter(|r| r.container_id == container.id)
                            .cloned()
                            .collect(),
                    },
                    key,
                )?;
            }
        }
        let (plain, pages) = if approved.paged_map {
            encode_paged_map(&map)?
        } else {
            (serde_json::to_vec(&map)?, vec![])
        };
        let map_head = Head {
            format_version: 1,
            plan_id: Some(map.generation.clone()),
            manifest_sha256: Some(sha(&plain)),
        };
        if already_published {
            ensure!(
                storage == map_head && self.read_storage_map(unit, &storage, key)? == map,
                "published map differs from exact saved candidate"
            );
        } else {
            if approved.paged_map {
                self.mkcol(&["units", unit, "storage", "v3", "pages"])?;
                self.mkcol(&["units", unit, "storage", "v3", "pages", &map.generation])?;
                for (index, body) in pages.iter().enumerate() {
                    let name = format!("{index:08}.enc");
                    self.put_immutable(
                        &page_path(unit, &map.generation, &name),
                        &page_aad(unit, &map.generation, index),
                        body,
                        key,
                    )
                    .map_err(|_| {
                        anyhow!("immutable map page PUT failed; original and prior map retained")
                    })?;
                }
            }
            match self.put_immutable(
                &map_path(unit, &map.generation),
                &map_aad(unit, &map.generation),
                &plain,
                key,
            ) {
                Ok(()) => (),
                Err(PartFailure::Collision) => bail!("immutable relocation map collision"),
                Err(PartFailure::TooLarge) => {
                    bail!("relocation map exceeds HTTP limit; original paths retained")
                }
                Err(PartFailure::Other(e)) => return Err(e),
            }
            ensure!(
                self.read_storage_map(unit, &map_head, key)? == map,
                "uploaded relocation map differs"
            );
        }
        self.publish_storage_and_gate(&j, &map_head, map.format_version + 1, key)?;
        let (confirmed, _) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage commit missing")?;
        ensure!(confirmed == map_head, "storage map commit changed");
        let (directory, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory gate missing")?;
        ensure!(
            directory.format_version == map.format_version + 1
                && Self::matches_dir_plan(&directory, approved),
            "directory head gate changed"
        );
        Ok(UnitCompactionReport {
            directory_format_version: Some(directory.format_version),
            storage_map_format_version: Some(map.format_version),
            map_pages: pages.len(),
            unit_id: unit.clone(),
            storage_generation: map_head.plan_id,
            storage_map_sha256: map_head.manifest_sha256,
            directory_plan_id: approved.directory_plan_id.clone(),
            relocated_objects: approved.candidates.len(),
            new_containers: j.completed.len(),
            duplicated_ciphertext_bytes: j.completed.iter().map(|b| b.container.wire_bytes).sum(),
            total_mapped_objects: map.records.len(),
            total_containers: map.containers.len(),
            deleted_objects: 0,
            directory_version_gated: true,
            resumed,
        })
    }
    /// Deep verify each relocated ciphertext and original source copy. The
    /// former and latter statuses are separate; phase A is not reclamation.
    pub fn inspect_unit_compaction(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<UnitCompactionInspection> {
        self.ensure_wire_key(key)?;
        let resolver = self.unit_resolver(unit, key)?;
        let version = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .map(|(h, _)| h.format_version);
        let gated = version.is_some_and(|v| v >= 2);
        let mut r = UnitCompactionInspection {
            directory_format_version: version,
            storage_map_format_version: resolver.map.as_ref().map(|m| m.format_version),
            map_pages: resolver.map.as_ref().map_or(0, StorageMap::page_count),
            unit_id: unit.into(),
            storage_generation: None,
            storage_map_sha256: None,
            directory_version_gated: gated,
            mapped_objects: 0,
            containers: 0,
            container_ciphertext_bytes: 0,
            checked_containers: 0,
            checked_records: 0,
            originals_intact: true,
            original_issues: vec![],
            map_and_containers_healthy: !gated || resolver.has_map(),
            errors: vec![],
        };
        let Some(map) = &resolver.map else {
            if gated {
                r.errors
                    .push("version-gated unit missing relocation map".into());
            }
            return Ok(r);
        };
        if version.is_some_and(|v| v != map.format_version + 1) {
            r.map_and_containers_healthy = false;
            r.errors
                .push("directory gate and storage map format differ; migration must finish".into());
        }
        r.storage_generation = Some(map.generation.clone());
        r.storage_map_sha256 = resolver.map_sha256.clone();
        r.mapped_objects = map.records.len();
        r.containers = map.containers.len();
        r.container_ciphertext_bytes = map.containers.iter().map(|c| c.wire_bytes).sum();
        for c in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|x| x.container_id == c.id)
                .cloned()
                .collect::<Vec<_>>();
            match self.verify_completed_batch(
                unit,
                &CompletedBatch {
                    container: c.clone(),
                    records: records.clone(),
                },
                key,
            ) {
                Ok(()) => {
                    r.checked_containers += 1;
                    r.checked_records += records.len();
                }
                Err(e) => {
                    r.map_and_containers_healthy = false;
                    r.errors.push(format!("container {}: {e:#}", c.id));
                }
            }
            for record in records {
                let candidate = CompactionCandidate {
                    object: record.object,
                    source_etag: record.source_etag,
                    wire_bytes: record.wire_bytes,
                };
                match self.original_ciphertext(unit, &candidate, key) {
                    Ok(bytes) if sha(&bytes) == record.ciphertext_sha256 => (),
                    Ok(_) => {
                        r.originals_intact = false;
                        r.original_issues
                            .push("original ciphertext differs from exact relocated copy".into());
                    }
                    Err(e) => {
                        r.originals_intact = false;
                        r.original_issues
                            .push(format!("{:?}: {e:#}", candidate.object));
                    }
                }
            }
        }
        if let Err(e) = self.verify_all_bundles(unit, map) {
            r.map_and_containers_healthy = false;
            r.errors.push(format!("direct bundles: {e:#}"));
        }
        Ok(r)
    }
}

// Phase B: only exact duplicate original paths, never logical history GC.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReclaimCandidate {
    pub object: CompactionObjectId,
    pub source_etag: String,
    pub wire_bytes: u64,
    pub ciphertext_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnitReclaimPlan {
    pub unit_id: String,
    pub server_sha256: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub storage_etag: String,
    pub candidates: Vec<ReclaimCandidate>,
    pub candidate_wire_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnitReclaimBackup {
    pub unit_id: String,
    pub plan_sha256: String,
    pub verified_revisions: usize,
    pub verified_objects: usize,
    pub verified_ciphertext_bytes: u64,
    pub inventory_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnitReclaimReport {
    pub unit_id: String,
    pub directory_plan_id: String,
    pub storage_generation: String,
    pub deleted_objects: usize,
    pub reclaimed_ciphertext_bytes: u64,
    pub backup: UnitReclaimBackup,
    pub resumed: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReclaimJournal {
    plan: UnitReclaimPlan,
    backup: UnitReclaimBackup,
    completed: usize,
    pending: bool,
}
fn reclaim_digest(p: &UnitReclaimPlan) -> Result<String> {
    Ok(sha(&serde_json::to_vec(p)?))
}
fn reclaim_backup_aad(p: &UnitReclaimPlan) -> Result<String> {
    Ok(aad(
        &p.unit_id,
        &format!("RECLAIM-BACKUP-V3/{}", reclaim_digest(p)?),
    ))
}
fn reclaim_journal_aad(p: &UnitReclaimPlan) -> Result<String> {
    Ok(aad(
        &p.unit_id,
        &format!("RECLAIM-JOURNAL-V3/{}", reclaim_digest(p)?),
    ))
}
fn real_directory(path: &Path) -> Result<()> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    for ancestor in absolute.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(ancestor)?;
        ensure!(
            m.is_dir() && !m.file_type().is_symlink(),
            "expected ordinary directory component: {}",
            ancestor.display()
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                m.file_attributes() & 0x400 == 0,
                "directory reparse point refused"
            );
        }
    }
    Ok(())
}
fn private_new_directory(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    real_directory(parent)?;
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    builder.create(path)?;
    real_directory(path)?;
    Ok(())
}
pub(super) fn read_regular(path: &Path, max: usize) -> Result<Vec<u8>> {
    real_directory(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )?;
    validate_journal_path(path)?;
    let before = fs::symlink_metadata(path)?;
    ensure!(
        before.is_file() && before.len() <= max as u64,
        "invalid local backup file or size"
    );
    let mut f = File::open(path)?;
    let opened = f.metadata()?;
    ensure!(
        opened.is_file() && opened.len() == before.len(),
        "backup file changed while opening"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            before.dev() == opened.dev() && before.ino() == opened.ino(),
            "backup inode changed while opening"
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            opened.file_attributes() & 0x400 == 0,
            "backup reparse point refused"
        );
    }
    let size =
        usize::try_from(opened.len()).context("backup file length exceeds platform limit")?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .context("allocate bounded backup object")?;
    bytes.resize(size, 0);
    f.read_exact(&mut bytes)?;
    let mut extra = [0u8; 1];
    ensure!(
        f.read(&mut extra)? == 0,
        "local backup object grew while reading"
    );
    validate_journal_path(path)?;
    let after = fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            after.dev() == opened.dev() && after.ino() == opened.ino(),
            "backup inode replaced while reading"
        );
    }
    ensure!(
        after.len() == opened.len(),
        "backup file changed during read"
    );
    Ok(bytes)
}
fn persist_reclaim_bytes(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    real_directory(parent)?;
    validate_journal_path(path)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.as_file_mut().write_all(bytes)?;
    temp.as_file_mut().sync_all()?;
    if replace {
        temp.persist(path).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(path).map_err(|e| e.error)?;
    }
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
fn backup_object_path(dir: &Path, id: &CompactionObjectId) -> Result<PathBuf> {
    Ok(dir
        .join("objects")
        .join(format!("{}.enc", sha(&serde_json::to_vec(id)?))))
}
fn validate_reclaim_plan(p: &UnitReclaimPlan) -> Result<()> {
    validate_unit(&p.unit_id)?;
    validate_plan(&p.directory_plan_id)?;
    validate_plan(&p.storage_generation)?;
    validate_sha(&p.directory_manifest_sha256)?;
    validate_sha(&p.storage_map_sha256)?;
    validate_sha(&p.server_sha256)?;
    strong_tag(&p.directory_etag)?;
    strong_tag(&p.storage_etag)?;
    ensure!(
        p.candidates.len() <= MAX_RECORDS,
        "reclaim exceeds record bound"
    );
    let mut sum = 0u64;
    let mut paths = BTreeSet::new();
    for c in &p.candidates {
        c.object.validate()?;
        strong_tag(&c.source_etag)?;
        validate_sha(&c.ciphertext_sha256)?;
        ensure!(
            c.wire_bytes >= ENVELOPE_OVERHEAD as u64 && c.wire_bytes <= MAX_CONTAINER_BYTES as u64,
            "reclaim candidate length invalid"
        );
        ensure!(
            paths.insert(c.object.source_path(&p.unit_id)),
            "duplicate reclaim path"
        );
        sum = sum
            .checked_add(c.wire_bytes)
            .context("reclaim byte overflow")?;
    }
    ensure!(sum == p.candidate_wire_bytes, "reclaim size changed");
    Ok(())
}
/// Volatile receipts for one completely verified segmented appendable file.
/// Identity SHA binds the full canonical logical object descriptor (including
/// original ETag/direct locator, retained segment plan and AAD fields). Wire
/// bytes for every such identity were independently loaded, authenticated and
/// entered in the operation's object inventory before this receipt exists.
/// No payload or hash state is retained and no receipt survives the operation.
#[derive(Default)]
struct VerifiedPrefix {
    boundaries: Vec<PrefixBoundary>,
}
struct PrefixBoundary {
    identity_sha256: [u8; 32],
    end: u64,
    plaintext_prefix_sha256: [u8; 32],
}
impl VerifiedPrefix {
    fn eligible(f: &DirectoryFile) -> bool {
        f.segmented && appendable_pack_path(&f.relative_path) && f.chunks.len() <= MAX_RECORDS
    }
    fn identity(id: &CompactionObjectId) -> Result<[u8; 32]> {
        Ok(Sha256::digest(serde_json::to_vec(id)?).into())
    }
    fn push(&mut self, id: &CompactionObjectId, end: u64, hasher: &Sha256) -> Result<()> {
        self.boundaries.push(PrefixBoundary {
            identity_sha256: Self::identity(id)?,
            end,
            plaintext_prefix_sha256: hasher.clone().finalize().into(),
        });
        Ok(())
    }
    /// Caller has already validated manifest ordering/offsets/lengths. Match
    /// every exact ordered identity, then the entire historical file digest;
    /// never infer a prefix from size, current path or plaintext hashes alone.
    fn proves(&self, f: &DirectoryFile) -> Result<bool> {
        if !Self::eligible(f) || f.chunks.len() > self.boundaries.len() {
            return Ok(false);
        }
        if f.chunks.is_empty() {
            return Ok(f.size == 0 && f.sha256 == sha(&[]));
        }
        let last = &self.boundaries[f.chunks.len() - 1];
        if last.end != f.size || hex::encode(last.plaintext_prefix_sha256) != f.sha256 {
            return Ok(false);
        }
        for (chunk, boundary) in f.chunks.iter().zip(&self.boundaries) {
            if chunk.offset.checked_add(chunk.length) != Some(boundary.end)
                || Self::identity(&CompactionObjectId::chunk(f, chunk))? != boundary.identity_sha256
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Authenticate an entire committed revision chain independently of HTTP.
/// Every file digest is checked after decrypting each original ciphertext, not
/// merely by reading the metadata. Reconstruct a selected revision only in a
/// freshly created staging directory; no overwriting user files.
fn walk_reclaim_history<F>(
    p: &UnitReclaimPlan,
    key: &dyn WireKey,
    mut load: F,
    restore: Option<(&str, &Path)>,
) -> Result<(UnitReclaimBackup, Option<DirectoryManifest>)>
where
    F: FnMut(&CompactionObjectId, usize) -> Result<Vec<u8>>,
{
    validate_reclaim_plan(p)?;
    let unit = &p.unit_id;
    let mut plan = p.directory_plan_id.clone();
    let mut hash = p.directory_manifest_sha256.clone();
    let mut seen = BTreeSet::new();
    let mut object_hashes = BTreeMap::<CompactionObjectId, (usize, String)>::new();
    let mut total = 0u64;
    let mut restored = None;
    let mut verified_files = BTreeSet::new();
    // At most five exact appendable path names, each <=MAX_RECORDS
    // fixed-size boundary receipts. Never cache native content or trust
    // receipts from a prior proof operation.
    let mut prefixes = BTreeMap::<String, VerifiedPrefix>::new();
    let mut fetch = |id: &CompactionObjectId, max: usize| -> Result<Vec<u8>> {
        let bytes = load(id, max)?;
        ensure!(bytes.len() <= max, "history ciphertext bound exceeded");
        let descriptor = (bytes.len(), sha(&bytes));
        if let Some(previous) = object_hashes.get(id) {
            ensure!(
                previous == &descriptor,
                "same logical object ciphertext changed"
            );
        } else {
            total = total
                .checked_add(bytes.len() as u64)
                .context("backup size overflow")?;
            ensure!(
                object_hashes.len() < MAX_RECORDS * 20,
                "history backup object bound exceeded"
            );
            object_hashes.insert(id.clone(), descriptor);
        }
        Ok(bytes)
    };
    loop {
        ensure!(
            seen.len() < MAX_HISTORY && seen.insert(plan.clone()),
            "invalid/overlong committed history"
        );
        let id = CompactionObjectId::manifest(&plan, &hash);
        let ciphertext = fetch(&id, MAX_MANIFEST_SIZE + ENVELOPE_OVERHEAD)?;
        let plain = unseal_owned(key, &revision_aad(unit, &plan), ciphertext)?;
        ensure!(sha(&plain) == hash, "backup exact manifest hash mismatch");
        let m: DirectoryManifest = serde_json::from_slice(&plain)?;
        validate_manifest(&m, unit, &plan)?;
        let dest = restore
            .filter(|(wanted, _)| *wanted == plan)
            .map(|(_, dir)| dir);
        for f in &m.files {
            let file_identity = sha(&serde_json::to_vec(f)?);
            if dest.is_none() && verified_files.contains(&file_identity) {
                continue;
            }
            if dest.is_none() {
                if let Some(receipt) = prefixes.get(&f.relative_path) {
                    if receipt.proves(f)? {
                        verified_files.insert(file_identity);
                        continue;
                    }
                }
            }
            let mut prefix = VerifiedPrefix::eligible(f).then(VerifiedPrefix::default);
            let mut h = Sha256::new();
            let mut size = 0u64;
            let mut output = if let Some(dir) = dest {
                valid_relative(&f.relative_path)?;
                let path = dir.join(&f.relative_path);
                fs::create_dir_all(path.parent().context("backup path missing parent")?)?;
                Some(OpenOptions::new().write(true).create_new(true).open(path)?)
            } else {
                None
            };
            for c in &f.chunks {
                let id = CompactionObjectId::chunk(f, c);
                let limit = usize::try_from(c.length)?
                    .checked_add(ENVELOPE_OVERHEAD)
                    .context("backup chunk overflow")?;
                let bytes = fetch(&id, limit)?;
                let data = unseal_owned(
                    key,
                    &part_aad(
                        unit,
                        segment_plan(f, c),
                        &f.relative_path,
                        c.index,
                        c.offset,
                    ),
                    bytes,
                )?;
                ensure!(
                    data.len() as u64 == c.length && sha(&data) == c.sha256,
                    "backup chunk plaintext mismatch"
                );
                h.update(&data);
                size = size
                    .checked_add(data.len() as u64)
                    .context("backup file size overflow")?;
                if let Some(receipt) = prefix.as_mut() {
                    receipt.push(&id, size, &h)?;
                }
                if let Some(out) = output.as_mut() {
                    out.write_all(&data)?;
                }
            }
            ensure!(
                size == f.size && hex::encode(h.finalize()) == f.sha256,
                "backup complete file digest differs"
            );
            if let Some(out) = output {
                out.sync_all()?;
            }
            // Publish only after whole-file authentication succeeded. Keep
            // a longer matching proof for other ancestors after selected
            // revision restore; replace on independently verified divergence.
            if let Some(prefix) = prefix {
                let keep = match prefixes.get(&f.relative_path) {
                    Some(existing) => existing.proves(f)?,
                    None => false,
                };
                if !keep {
                    prefixes.insert(f.relative_path.clone(), prefix);
                }
            }
            verified_files.insert(file_identity);
        }
        if dest.is_some() {
            restored = Some(m.clone());
        }
        match (&m.parent_plan_id, &m.parent_manifest_sha256) {
            (None, None) => break,
            (Some(a), Some(b)) => {
                plan = a.clone();
                hash = b.clone();
            }
            _ => bail!("backup history parent incomplete"),
        }
    }
    for candidate in &p.candidates {
        ensure!(
            object_hashes.get(&candidate.object)
                == Some(&(
                    candidate.wire_bytes as usize,
                    candidate.ciphertext_sha256.clone()
                )),
            "candidate is not an exact authenticated committed-history backup object"
        );
    }
    if restore.is_some() {
        ensure!(
            restored.is_some(),
            "requested revision not in committed chain"
        );
    }
    Ok((
        UnitReclaimBackup {
            unit_id: unit.clone(),
            plan_sha256: reclaim_digest(p)?,
            verified_revisions: seen.len(),
            verified_objects: object_hashes.len(),
            verified_ciphertext_bytes: total,
            inventory_sha256: sha(&serde_json::to_vec(
                &object_hashes.iter().collect::<Vec<_>>(),
            )?),
        },
        restored,
    ))
}
impl DavClient {
    fn reclaim_current_map(&self, p: &UnitReclaimPlan, key: &dyn WireKey) -> Result<StorageMap> {
        validate_reclaim_plan(p)?;
        ensure!(
            p.server_sha256 == sha(self.base.as_str().as_bytes()),
            "reclaim plan belongs to another server"
        );
        let (h, t) = self
            .get_head_at(&p.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            h.format_version >= 2
                && h.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                && h.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str())
                && t == p.directory_etag,
            "reclaim directory HEAD or old-client gate changed"
        );
        let (storage, tag) = self
            .get_head_at(&p.unit_id, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage head missing")?;
        ensure!(
            storage.plan_id.as_deref() == Some(p.storage_generation.as_str())
                && storage.manifest_sha256.as_deref() == Some(p.storage_map_sha256.as_str())
                && tag == p.storage_etag,
            "reclaim storage map changed; review again"
        );
        ensure!(
            h.format_version <= 4,
            "gate5 reclaim is not enabled; preserve all sources"
        );
        let map = self.read_storage_map(&p.unit_id, &storage, key)?;
        ensure!(
            h.format_version == map.format_version + 1,
            "directory gate and map format differ; resume migration before reclaim"
        );
        for c in &p.candidates {
            let r = map
                .record(&c.object)
                .context("reclaim candidate no longer mapped")?;
            ensure!(
                r.source_etag == c.source_etag
                    && r.wire_bytes == c.wire_bytes
                    && r.ciphertext_sha256 == c.ciphertext_sha256,
                "reclaim candidate differs from authenticated map"
            );
        }
        Ok(map)
    }
    pub fn plan_unit_reclaim(&self, unit: &str, key: &dyn WireKey) -> Result<UnitReclaimPlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let (h, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            h.format_version >= 2,
            "old-client format gate has not been published"
        );
        ensure!(
            h.format_version <= 4,
            "gate5 reclaim is not enabled; preserve all sources"
        );
        let (s, st) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let map = self.read_storage_map(unit, &s, key)?;
        let mut candidates = vec![];
        for r in &map.records {
            if let Some((tag, size)) = self.source_metadata(unit, &r.object)? {
                ensure!(
                    tag == r.source_etag && size == r.wire_bytes,
                    "original source changed; reclaim refused"
                );
                candidates.push(ReclaimCandidate {
                    object: r.object.clone(),
                    source_etag: tag,
                    wire_bytes: size,
                    ciphertext_sha256: r.ciphertext_sha256.clone(),
                });
            }
        }
        let p = UnitReclaimPlan {
            unit_id: unit.into(),
            server_sha256: sha(self.base.as_str().as_bytes()),
            directory_plan_id: h.plan_id.context("directory revision missing")?,
            directory_manifest_sha256: h.manifest_sha256.context("directory digest missing")?,
            directory_etag: dt,
            storage_generation: s.plan_id.context("storage generation missing")?,
            storage_map_sha256: s.manifest_sha256.context("storage digest missing")?,
            storage_etag: st,
            candidate_wire_bytes: candidates.iter().map(|r| r.wire_bytes).sum(),
            candidates,
        };
        self.reclaim_current_map(&p, key)?;
        Ok(p)
    }
    pub fn create_unit_reclaim_backup(
        &self,
        p: &UnitReclaimPlan,
        key: &dyn WireKey,
        dir: &Path,
    ) -> Result<UnitReclaimBackup> {
        self.ensure_wire_key(key)?;
        let map = self.reclaim_current_map(p, key)?;
        // Explicitly full container validation (not a Range-only proof).
        for c in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|r| r.container_id == c.id)
                .cloned()
                .collect();
            self.verify_completed_batch(
                &p.unit_id,
                &CompletedBatch {
                    container: c.clone(),
                    records,
                },
                key,
            )?;
        }
        ensure!(
            self.plan_unit_reclaim(&p.unit_id, key)? == *p,
            "reviewed reclaim plan is stale"
        );
        private_new_directory(dir).context("backup directory must be new and absent")?;
        private_new_directory(&dir.join("objects"))?;
        let plan_plain = serde_json::to_vec(p)?;
        ensure!(
            plan_plain.len() <= MAX_JOURNAL_BYTES,
            "backup plan exceeds bound"
        );
        persist_reclaim_bytes(&dir.join("unit-id.txt"), p.unit_id.as_bytes(), false)?;
        if let WireEncoding::Plaintext(token) = key.encoding() {
            persist_reclaim_bytes(
                &dir.join(PLAINTEXT_MARKER),
                &plaintext_marker(token)?,
                false,
            )?;
        }
        persist_reclaim_bytes(
            &dir.join("plan.enc"),
            &seal(key, &aad(&p.unit_id, "RECLAIM-BACKUP-PLAN-V3"), &plan_plain)?,
            false,
        )?;
        let resolver = self
            .unit_resolver(&p.unit_id, key)?
            .require_full_containers();
        let (report, _) = walk_reclaim_history(
            p,
            key,
            |id, max| {
                let path = backup_object_path(dir, id)?;
                if path.exists() {
                    return read_regular(&path, max);
                }
                let resolved = resolver
                    .get(id, max)?
                    .context("history object unavailable")?;
                if let CompactionObjectId::Chunk { original_etag, .. } = id {
                    ensure!(
                        &resolved.original_etag == original_etag,
                        "backup source validator changed"
                    );
                }
                persist_reclaim_bytes(&path, &resolved.bytes, false)?;
                Ok(resolved.bytes)
            },
            None,
        )?;
        self.reclaim_current_map(p, key)?;
        let receipt = seal(key, &reclaim_backup_aad(p)?, &serde_json::to_vec(&report)?)?;
        persist_reclaim_bytes(&dir.join("receipt.enc"), &receipt, false)?;
        verify_unit_reclaim_backup(p, key, dir)
    }
}
/// Recover the authenticated reviewed plan from the backup alone; the
/// plaintext unit ID is only an AAD routing hint and must match inside.
pub fn read_unit_reclaim_backup_plan(key: &dyn WireKey, dir: &Path) -> Result<UnitReclaimPlan> {
    real_directory(dir)?;
    let unit = String::from_utf8(read_regular(&dir.join("unit-id.txt"), 256)?)?;
    validate_unit(&unit)?;
    let plan: UnitReclaimPlan = serde_json::from_slice(&unseal(
        key,
        &aad(&unit, "RECLAIM-BACKUP-PLAN-V3"),
        &read_regular(&dir.join("plan.enc"), MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
    )?)?;
    ensure!(plan.unit_id == unit, "backup plan unit routing differs");
    validate_reclaim_plan(&plan)?;
    Ok(plan)
}
pub fn verify_unit_reclaim_backup(
    p: &UnitReclaimPlan,
    key: &dyn WireKey,
    dir: &Path,
) -> Result<UnitReclaimBackup> {
    real_directory(dir)?;
    real_directory(&dir.join("objects"))?;
    ensure!(
        read_unit_reclaim_backup_plan(key, dir)? == *p,
        "backup internal plan differs from reviewed plan"
    );
    let receipt: UnitReclaimBackup = serde_json::from_slice(&unseal(
        key,
        &reclaim_backup_aad(p)?,
        &read_regular(&dir.join("receipt.enc"), 1024 * 1024)?,
    )?)?;
    let (report, _) = walk_reclaim_history(
        p,
        key,
        |id, max| read_regular(&backup_object_path(dir, id)?, max),
        None,
    )?;
    ensure!(
        receipt == report,
        "independent backup receipt or history differs"
    );
    Ok(report)
}
pub fn restore_unit_reclaim_backup(
    p: &UnitReclaimPlan,
    key: &dyn WireKey,
    dir: &Path,
    revision_plan_id: &str,
    dest: &Path,
) -> Result<DirectoryManifest> {
    validate_plan(revision_plan_id)?;
    verify_unit_reclaim_backup(p, key, dir)?;
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    real_directory(parent)?;
    ensure!(
        matches!(fs::symlink_metadata(dest),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        "restore destination already exists"
    );
    let stage = tempfile::tempdir_in(parent)?;
    let (_, m) = walk_reclaim_history(
        p,
        key,
        |id, max| read_regular(&backup_object_path(dir, id)?, max),
        Some((revision_plan_id, stage.path())),
    )?;
    real_directory(parent)?;
    ensure!(
        matches!(fs::symlink_metadata(dest),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        "restore destination now exists"
    );
    fs::rename(stage.path(), dest)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(m.context("backup restore revision missing")?)
}
impl DavClient {
    fn probe_conditional_delete(&self) -> Result<()> {
        self.probe_webdav_write_capabilities()?;
        let name = format!("{}.reclaim-probe", Uuid::new_v4());
        let path = ["lit-sync-capability-probes", name.as_str()];
        let bytes = Uuid::new_v4().as_bytes().to_vec();
        ensure!(
            self.get_tagged(&path, 128)?.is_none(),
            "probe path occupied"
        );
        ensure!(
            self.request(Method::PUT, &path)?
                .header(IF_NONE_MATCH, "*")
                .body(bytes.clone())
                .send()?
                .status()
                .is_success(),
            "conditional DELETE probe PUT failed"
        );
        let (got, tag) = self
            .get_tagged(&path, 128)?
            .context("DELETE probe missing")?;
        ensure!(got == bytes, "DELETE probe content differs");
        let token = self.lock_pointer(&path)?;
        let result = (|| -> Result<()> {
            self.refresh_reclaim_lock(&path, &token)?;
            let wrong = self
                .request(Method::DELETE, &path)?
                .header(IF_MATCH, "\"lit-known-wrong-etag\"")
                .header("If", format!("({token})"))
                .send()?;
            ensure!(
                wrong.status() == StatusCode::PRECONDITION_FAILED,
                "server ignores conditional DELETE; reclaim forbidden: {}",
                wrong.status()
            );
            ensure!(
                self.get_tagged(&path, 128)? == Some((bytes.clone(), tag.clone())),
                "wrong DELETE altered probe"
            );
            let missing_token = self
                .request(Method::DELETE, &path)?
                .header(IF_MATCH, tag.as_str())
                .send()?;
            ensure!(
                matches!(
                    missing_token.status(),
                    StatusCode::LOCKED | StatusCode::PRECONDITION_FAILED
                ),
                "server ignores DELETE lock token"
            );
            ensure!(
                self.get_tagged(&path, 128)? == Some((bytes.clone(), tag.clone())),
                "unlocked DELETE altered probe"
            );
            let valid = self
                .request(Method::DELETE, &path)?
                .header(IF_MATCH, tag.as_str())
                .header("If", format!("({token})"))
                .send()?;
            ensure!(
                valid.status().is_success(),
                "conditional locked DELETE refused: {}",
                valid.status()
            );
            ensure!(
                self.get_tagged(&path, 128)?.is_none(),
                "conditional DELETE unconfirmed"
            );
            Ok(())
        })();
        // DELETE commonly releases lock automatically; on failure release only own lock.
        if result.is_err() {
            let _ = self.unlock_pointer(&path, &token);
        }
        result
    }
    /// RFC 4918 LOCK refresh with an existing exact token. Refresh immediately
    /// before any irreversible request; a slow verification must not rely on
    /// the original lease still being valid.
    fn refresh_reclaim_lock(&self, path: &[&str], token: &str) -> Result<()> {
        let r = self
            .request(Method::from_bytes(b"LOCK")?, path)?
            .header("If", format!("({token})"))
            .header("Timeout", "Second-300")
            .send()?;
        ensure!(
            r.status().is_success(),
            "reclaim lock refresh failed: {}",
            r.status()
        );
        if let Some(reported) = r.headers().get("Lock-Token") {
            ensure!(
                reported.to_str()? == token,
                "reclaim lock token changed on refresh"
            );
        }
        if let Some(timeout) = r.headers().get("Timeout") {
            let timeout = timeout.to_str()?;
            if !timeout.eq_ignore_ascii_case("Infinite") {
                let seconds = timeout
                    .strip_prefix("Second-")
                    .context("invalid refreshed lock timeout")?
                    .parse::<u64>()?;
                ensure!(seconds >= 30, "server granted too-short reclaim lock lease");
            }
        }
        Ok(())
    }
    pub fn execute_unit_reclaim(
        &self,
        p: &UnitReclaimPlan,
        key: &dyn WireKey,
        backup_dir: &Path,
        journal: &Path,
        old_clients_isolated: bool,
    ) -> Result<UnitReclaimReport> {
        self.ensure_wire_key(key)?;
        ensure!(
            old_clients_isolated,
            "explicit old/unsupported client isolation attestation required"
        );
        let map = self.reclaim_current_map(p, key)?;
        let backup = verify_unit_reclaim_backup(p, key, backup_dir)?;
        // Mixed gate4 maps must also have healthy direct bundle slices
        // before a legacy redundant path can be reclaimed.
        self.verify_all_bundles(&p.unit_id, &map)?;
        validate_journal_path(journal)?;
        let jp = journal
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        real_directory(jp)?;
        ensure!(
            !fs::canonicalize(jp)?.starts_with(fs::canonicalize(backup_dir)?),
            "journal must be separate from backup files"
        );
        // Device-local OS file lock survives process crashes by automatic
        // unlock on handle close. Never remove the lock inode: another
        // process may be waiting on it.
        let mut lock_name = journal
            .file_name()
            .context("journal filename required")?
            .to_os_string();
        lock_name.push(".lock");
        let lock_path = jp.join(lock_name);
        validate_journal_path(&lock_path)?;
        let local_lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)?;
        local_lock
            .try_lock()
            .context("another local reclaim process holds this journal")?;
        let existing = journal.exists();
        let mut j = if existing {
            let j: ReclaimJournal = serde_json::from_slice(&unseal(
                key,
                &reclaim_journal_aad(p)?,
                &read_regular(journal, MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
            )?)?;
            ensure!(
                j.plan == *p
                    && j.backup == backup
                    && j.completed <= p.candidates.len()
                    && (!j.pending || j.completed < p.candidates.len()),
                "invalid or stale reclaim journal"
            );
            j
        } else {
            ensure!(
                self.plan_unit_reclaim(&p.unit_id, key)? == *p,
                "reclaim plan stale; review exact originals again"
            );
            ReclaimJournal {
                plan: p.clone(),
                backup: backup.clone(),
                completed: 0,
                pending: false,
            }
        };
        let save = |j: &ReclaimJournal| -> Result<()> {
            let plain = serde_json::to_vec(j)?;
            ensure!(
                plain.len() <= MAX_JOURNAL_BYTES,
                "reclaim journal too large"
            );
            persist_reclaim_bytes(journal, &seal(key, &reclaim_journal_aad(p)?, &plain)?, true)
        };
        // Verify every mapped record independent of its original path, then
        // verify again per source's container within its deletion fence.
        for c in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|r| r.container_id == c.id)
                .cloned()
                .collect();
            self.verify_completed_batch(
                &p.unit_id,
                &CompletedBatch {
                    container: c.clone(),
                    records,
                },
                key,
            )?;
        }
        for c in &p.candidates[..j.completed] {
            ensure!(
                self.source_metadata(&p.unit_id, &c.object)?.is_none(),
                "completed source path has reappeared; stop"
            );
        }
        self.probe_conditional_delete()?;
        if !existing {
            save(&j)?;
        }
        let unit = p.unit_id.as_str();
        while j.completed < p.candidates.len() {
            let c = &p.candidates[j.completed];
            let dir_path = ["units", unit, DIR_HEAD];
            let dir_token = self.lock_pointer(&dir_path)?;
            let outcome = (|| -> Result<()> {
                let map = self.reclaim_current_map(p, key)?;
                let record = map.record(&c.object).context("mapped object missing")?;
                let container = map
                    .container(&record.container_id)
                    .context("container missing")?;
                // Strong fresh full container verification, including every
                // record; never delete on a Range-only or HEAD-only proof.
                self.verify_completed_batch(
                    unit,
                    &CompletedBatch {
                        container: container.clone(),
                        records: map
                            .records
                            .iter()
                            .filter(|r| r.container_id == container.id)
                            .cloned()
                            .collect(),
                    },
                    key,
                )?;
                let local = read_regular(
                    &backup_object_path(backup_dir, &c.object)?,
                    c.wire_bytes as usize,
                )?;
                ensure!(
                    sha(&local) == c.ciphertext_sha256 && local.len() as u64 == c.wire_bytes,
                    "backup candidate changed"
                );
                c.object.verify_ciphertext(unit, &local, key)?;
                let present = self.source_metadata(unit, &c.object)?;
                if present.is_none() {
                    ensure!(
                        j.pending,
                        "source missing without durable delete intent; stop"
                    );
                    return Ok(());
                }
                ensure!(
                    present == Some((c.source_etag.clone(), c.wire_bytes)),
                    "source changed before DELETE"
                );
                let source = c.object.source_path(unit);
                let path = path_refs(&source);
                let source_token = self.lock_pointer(&path)?;
                let attempt = (|| -> Result<()> {
                    let bytes = self.original_ciphertext(
                        unit,
                        &CompactionCandidate {
                            object: c.object.clone(),
                            source_etag: c.source_etag.clone(),
                            wire_bytes: c.wire_bytes,
                        },
                        key,
                    )?;
                    ensure!(
                        sha(&bytes) == c.ciphertext_sha256 && bytes == local,
                        "source is not exact backup duplicate"
                    );
                    self.reclaim_current_map(p, key)?;
                    j.pending = true;
                    save(&j)?;
                    let refresh_started = std::time::Instant::now();
                    self.refresh_reclaim_lock(&dir_path, &dir_token)?;
                    self.refresh_reclaim_lock(&path, &source_token)?;
                    ensure!(
                        refresh_started.elapsed() < Duration::from_secs(20),
                        "reclaim lock refresh took too long; no delete attempted"
                    );
                    let response = self
                        .request(Method::DELETE, &path)?
                        .header(IF_MATCH, c.source_etag.as_str())
                        .header("If", format!("({source_token})"))
                        .send();
                    if let Ok(ref r) = response {
                        ensure!(
                            r.status().is_success(),
                            "conditional source DELETE refused {}",
                            r.status()
                        );
                    }
                    ensure!(
                        self.source_metadata(unit, &c.object)?.is_none(),
                        "source DELETE unconfirmed; resume from journal"
                    );
                    Ok(())
                })();
                if attempt.is_err() {
                    let _ = self.unlock_pointer(&path, &source_token);
                }
                attempt
            })();
            let release = self.unlock_pointer(&dir_path, &dir_token);
            outcome?;
            release?;
            j.completed += 1;
            j.pending = false;
            save(&j)?;
        }
        let report = UnitReclaimReport {
            unit_id: unit.into(),
            directory_plan_id: p.directory_plan_id.clone(),
            storage_generation: p.storage_generation.clone(),
            deleted_objects: j.completed,
            reclaimed_ciphertext_bytes: p.candidate_wire_bytes,
            backup,
            resumed: existing,
        };
        Ok(report)
    }
}

fn verify_completed_batch_bytes(
    unit: &str,
    b: &CompletedBatch,
    key: &dyn WireKey,
    bytes: &[u8],
) -> Result<()> {
    for r in &b.records {
        let begin = usize::try_from(r.position)?;
        let end = begin
            .checked_add(usize::try_from(r.wire_bytes)?)
            .context("record range overflow")?;
        let data = bytes
            .get(begin..end)
            .context("prepared record range invalid")?;
        ensure!(
            sha(data) == r.ciphertext_sha256,
            "prepared relocation record hash mismatch"
        );
        r.object.verify_ciphertext(unit, data, key)?;
    }
    Ok(())
}

#[cfg(test)]
mod paging_tests {
    use super::*;
    #[test]
    fn paged_map_exceeds_legacy_size_with_bounded_authenticated_descriptors() {
        let unit = "page-bounds";
        let generation = Uuid::from_u128(1).to_string();
        let container = Uuid::from_u128(2).to_string();
        let tag = format!("\"{}\"", "x".repeat(128));
        let hash = sha(b"test");
        let count = 38_000usize;
        let mut records = Vec::with_capacity(count);
        for index in 0..count {
            let file_plan_id = Uuid::from_u128(100 + index as u128).to_string();
            records.push(Record {
                object: CompactionObjectId::Chunk {
                    file_plan_id,
                    index: 0,
                    relative_path: "unit.meta".into(),
                    offset: index as u64,
                    length: 1,
                    plaintext_sha256: hash.clone(),
                    original_etag: tag.clone(),
                    direct_locator: None,
                },
                source_etag: tag.clone(),
                container_id: container.clone(),
                position: index as u64 * 41,
                wire_bytes: 41,
                ciphertext_sha256: hash.clone(),
            });
        }
        records.sort_by(|a, b| a.object.cmp(&b.object));
        let map = StorageMap {
            format_version: 2,
            unit_id: unit.into(),
            generation: generation.clone(),
            parent_generation: None,
            parent_sha256: None,
            based_on_directory_plan: Uuid::from_u128(3).to_string(),
            based_on_directory_sha256: hash.clone(),
            containers: vec![Container {
                id: container,
                wire_bytes: count as u64 * 41,
                ciphertext_sha256: hash,
                etag: tag,
            }],
            records,
            bundles: vec![],
            direct_moves: vec![],
            live_ancestry: None,
        };
        map.validate(unit, &generation).unwrap();
        let legacy = serde_json::to_vec(&map).unwrap().len();
        assert!(legacy > MAX_MAP_BYTES);
        let (root, bodies) = encode_paged_map(&map).unwrap();
        let decoded: PagedRoot = serde_json::from_slice(&root).unwrap();
        assert_eq!(decoded.records, count);
        assert_eq!(decoded.pages.len(), bodies.len());
        assert!(bodies.len() > 100 && root.len() <= PAGE_BYTES);
        for (descriptor, bytes) in decoded.pages.iter().zip(&bodies) {
            assert!(bytes.len() <= PAGE_BYTES);
            assert_eq!(descriptor.sha256, sha(bytes));
        }
        eprintln!("synthetic structural bound: {} exact logical descriptor records, legacy JSON {}B >16MiB, {} pages, maximum page {}B, root {}B",count,legacy,bodies.len(),bodies.iter().map(Vec::len).max().unwrap(),root.len());
    }
}

#[cfg(test)]
mod prefix_proof_tests {
    use super::*;
    const KEY: [u8; 32] = [44; 32];
    const UNIT: &str = "prefix-proof-test";
    fn uid(n: u128) -> String {
        Uuid::from_u128(n).to_string()
    }
    fn chunk(plan: u128, index: u64, offset: u64, data: &[u8]) -> DirectoryChunk {
        DirectoryChunk {
            index,
            offset,
            length: data.len() as u64,
            sha256: sha(data),
            remote_etag: format!("\"source-{plan}\""),
            segment_plan_id: Some(uid(plan)),
            direct_locator: None,
        }
    }
    fn file(path: &str, n: u128, data: &[u8], chunks: Vec<DirectoryChunk>) -> DirectoryFile {
        DirectoryFile {
            relative_path: path.into(),
            file_plan_id: uid(n),
            size: data.len() as u64,
            sha256: sha(data),
            chunk_size: MIN_CHUNK_SIZE,
            chunks,
            segmented: true,
        }
    }
    type Wires = BTreeMap<CompactionObjectId, Vec<u8>>;
    fn add_file_wires(wires: &mut Wires, f: &DirectoryFile, data: &[u8]) {
        for c in &f.chunks {
            let id = CompactionObjectId::chunk(f, c);
            wires.entry(id).or_insert_with(|| {
                seal(
                    &KEY,
                    &part_aad(
                        UNIT,
                        segment_plan(f, c),
                        &f.relative_path,
                        c.index,
                        c.offset,
                    ),
                    &data[c.offset as usize..(c.offset + c.length) as usize],
                )
                .unwrap()
            });
        }
    }
    fn manifest(
        wires: &mut Wires,
        n: u128,
        parent: Option<(String, String)>,
        files: Vec<DirectoryFile>,
    ) -> (String, String) {
        let id = uid(n);
        let hash = inventory_tree_sha256(
            &files
                .iter()
                .map(|f| InventoryFile {
                    relative_path: f.relative_path.clone(),
                    size: f.size,
                    sha256: f.sha256.clone(),
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let m = DirectoryManifest {
            format_version: 3,
            unit_id: UNIT.into(),
            plan_id: id.clone(),
            parent_plan_id: parent.as_ref().map(|p| p.0.clone()),
            parent_manifest_sha256: parent.map(|p| p.1),
            tree_sha256: hash,
            directories: vec![],
            files,
            transport: Some(UnitTransportDescriptor {
                kind: UnitTransportKind::PackedV2,
                tombstone: false,
            }),
        };
        validate_manifest(&m, UNIT, &id).unwrap();
        let bytes = serde_json::to_vec(&m).unwrap();
        let digest = sha(&bytes);
        wires.insert(
            CompactionObjectId::manifest(&id, &digest),
            seal(&KEY, &revision_aad(UNIT, &id), &bytes).unwrap(),
        );
        (id, digest)
    }
    fn fixture(
        bad_old_sha: bool,
        independent_old_chunk: bool,
        direct: bool,
    ) -> (UnitReclaimPlan, Wires, String, CompactionObjectId) {
        let mut wires = Wires::new();
        let head = file("unit.head", 10, b"", vec![]);
        let mut shared = chunk(20, 0, 0, b"abc");
        if direct {
            let wire = seal(&KEY, &part_aad(UNIT, &uid(20), "unit.meta", 0, 0), b"abc").unwrap();
            shared.remote_etag.clear();
            shared.direct_locator = Some(DirectChunkLocator {
                container_id: uid(999),
                container_wire_bytes: wire.len() as u64,
                container_sha256: sha(&wire),
                container_etag: "\"direct-source\"".into(),
                position: 0,
                wire_bytes: wire.len() as u64,
                ciphertext_sha256: sha(&wire),
            });
            wires.insert(
                CompactionObjectId::chunk(
                    &file("unit.meta", 20, b"abc", vec![shared.clone()]),
                    &shared,
                ),
                wire,
            );
        }
        let old_chunk = if independent_old_chunk {
            chunk(21, 0, 0, b"abc")
        } else {
            shared.clone()
        };
        let mut old = file("unit.meta", 20, b"abc", vec![old_chunk]);
        let old_object = CompactionObjectId::chunk(&old, &old.chunks[0]);
        add_file_wires(&mut wires, &old, b"abc");
        if bad_old_sha {
            old.sha256 = sha(b"bad");
        }
        let old_id = manifest(&mut wires, 100, None, vec![head.clone(), old]);
        let newest = file(
            "unit.meta",
            22,
            b"abcdef",
            vec![shared, chunk(22, 1, 3, b"def")],
        );
        add_file_wires(&mut wires, &newest, b"abcdef");
        let (plan, digest) = manifest(&mut wires, 101, Some(old_id.clone()), vec![head, newest]);
        let p = UnitReclaimPlan {
            unit_id: UNIT.into(),
            server_sha256: sha(b"server"),
            directory_plan_id: plan,
            directory_manifest_sha256: digest,
            directory_etag: "\"head\"".into(),
            storage_generation: uid(200),
            storage_map_sha256: sha(b"map"),
            storage_etag: "\"storage\"".into(),
            candidates: vec![],
            candidate_wire_bytes: 0,
        };
        (p, wires, old_id.0, old_object)
    }
    fn walk(
        p: &UnitReclaimPlan,
        wires: &Wires,
        restore: Option<(&str, &Path)>,
    ) -> (
        Result<(UnitReclaimBackup, Option<DirectoryManifest>)>,
        BTreeMap<CompactionObjectId, usize>,
    ) {
        let mut reads = BTreeMap::new();
        let result = walk_reclaim_history(
            p,
            &KEY,
            |id, _| {
                *reads.entry(id.clone()).or_insert(0) += 1;
                wires.get(id).cloned().context("test exact object missing")
            },
            restore,
        );
        (result, reads)
    }
    #[test]
    fn complete_prefix_proof_reads_shared_wire_once_and_restores_every_selected_byte() {
        for direct in [false, true] {
            let (p, wires, old, shared) = fixture(false, false, direct);
            let (report, reads) = walk(&p, &wires, None);
            let report = report.unwrap().0;
            assert_eq!(reads[&shared], 1);
            assert_eq!(report.verified_revisions, 2);
            assert_eq!(report.verified_objects, wires.len());
            assert_eq!(
                report.verified_ciphertext_bytes,
                wires.values().map(|b| b.len() as u64).sum::<u64>()
            );
            let temp = tempfile::tempdir().unwrap();
            let (restored, reads) = walk(&p, &wires, Some((&old, temp.path())));
            assert_eq!(restored.unwrap().0, report);
            assert_eq!(reads[&shared], 2);
            assert_eq!(fs::read(temp.path().join("unit.meta")).unwrap(), b"abc");
            assert_eq!(fs::read(temp.path().join("unit.head")).unwrap(), b"");
            // A subsequent proof must re-read the shared original identity;
            // no stale receipt survives the first operation.
            let mut damaged = wires.clone();
            damaged.get_mut(&shared).unwrap()[24] ^= 1;
            assert!(walk(&p, &damaged, None).0.is_err());
            damaged.remove(&shared);
            assert!(walk(&p, &damaged, None).0.is_err());
        }
    }
    #[test]
    fn historical_wrong_digest_and_same_plaintext_different_identity_do_not_get_skipped() {
        let (p, wires, _, shared) = fixture(true, false, false);
        let (result, reads) = walk(&p, &wires, None);
        assert!(format!("{:#}", result.unwrap_err()).contains("complete file digest"));
        assert_eq!(reads[&shared], 2);
        let (p, mut wires, _, old_unique) = fixture(false, true, false);
        let (ok, reads) = walk(&p, &wires, None);
        assert_eq!(ok.unwrap().0.verified_objects, wires.len());
        assert_eq!(reads[&old_unique], 1);
        wires.remove(&old_unique);
        assert!(walk(&p, &wires, None).0.is_err());
    }
}

#[cfg(test)]
mod verified_spool_tests {
    use super::*;

    #[test]
    fn spool_exact_private_ranges_bounded_and_short_read_refused() {
        let mut spool = VerifiedSpool::default();
        let first = spool.append(b"authenticated ciphertext one").unwrap();
        let second = spool.append(b"authenticated ciphertext two").unwrap();
        assert_eq!(first.start, 0);
        assert_eq!(second.start, first.len);
        assert_eq!(spool.read(first, 14, 10).unwrap(), b"ciphertext");
        assert_eq!(
            spool.read(second, 0, second.len as usize).unwrap(),
            b"authenticated ciphertext two"
        );
        assert!(spool.read(first, first.len - 1, 2).is_err());
        assert_eq!(
            spool
                .read_checked(first, 14, 10, &sha(b"ciphertext"))
                .unwrap(),
            b"ciphertext"
        );
        // Same-length local corruption cannot pass even if all metadata
        // and original remote strong validator remain unchanged.
        let f = spool.file.as_mut().unwrap();
        f.seek(SeekFrom::Start(first.start + 14)).unwrap();
        f.write_all(b"X").unwrap();
        assert!(spool
            .read_checked(first, 14, 10, &sha(b"ciphertext"))
            .is_err());
        let before = spool.used;
        spool.used = PROOF_SPOOL_CAP;
        assert!(spool.append(b"no space at fixed budget").is_none());
        spool.used = before;
        spool.file.as_mut().unwrap().set_len(first.len).unwrap();
        assert!(spool.read(second, 0, second.len as usize).is_err());
        // Discarding the operation destroys all slots; a new operation
        // cannot read a stale slot or inherit proof state.
        drop(spool);
        assert!(VerifiedSpool::default().read(first, 0, 1).is_err());
    }

    #[test]
    fn spool_write_failure_leaves_no_new_receipt_and_fails_over() {
        let mut spool = VerifiedSpool::default();
        let saved = spool.append(b"known wire").unwrap();
        spool.disabled = true;
        assert!(spool.append(b"not persisted").is_none());
        assert_eq!(
            spool.read(saved, 0, saved.len as usize).unwrap(),
            b"known wire"
        );
        // Real write error on a read-only file descriptor (portable).
        let fixture = tempfile::NamedTempFile::new().unwrap();
        let read_only = File::open(fixture.path()).unwrap();
        let mut failed = VerifiedSpool {
            file: Some(read_only),
            ..VerifiedSpool::default()
        };
        assert!(failed.append(b"cannot write").is_none());
        assert!(failed.disabled && failed.used == 0);
        assert!(failed.append(b"no retry slot").is_none());
        // Successful write into a new proof remains possible.
        assert!(VerifiedSpool::default().append(b"fresh proof").is_some());
    }
}
