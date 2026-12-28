//! Gate4 copy-first consolidation of complete committed direct containers.
//! Original locator/manifest bytes are never rewritten. Reclaim is separate,
//! explicit, exact-source-only, and requires independently verified history.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectContainerCandidate {
    pub source: DirectContainerDescriptor,
    pub origin_manifest_sha256: String,
    pub slots: Vec<CompactionObjectId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectConsolidationPlan {
    pub unit_id: String,
    pub server_sha256: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub storage_etag: String,
    pub target_container_bytes: usize,
    pub candidates: Vec<DirectContainerCandidate>,
    pub candidate_wire_bytes: u64,
    pub historical_manifests: usize,
    pub mapped_sources: usize,
    pub estimated_bundles: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectConsolidationReport {
    pub unit_id: String,
    pub directory_plan_id: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub directory_format_version: u32,
    pub storage_map_format_version: u32,
    pub map_pages: usize,
    pub relocated_sources: usize,
    pub new_bundles: usize,
    pub duplicated_ciphertext_bytes: u64,
    pub total_mapped_sources: usize,
    pub total_bundles: usize,
    pub deleted_objects: usize,
    pub resumed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectContainerReclaimPlan {
    pub unit_id: String,
    pub backup_plan: UnitReclaimPlan,
    pub candidates: Vec<DirectContainerCandidate>,
    pub candidate_wire_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectContainerReclaimReport {
    pub unit_id: String,
    pub directory_plan_id: String,
    pub storage_generation: String,
    pub deleted_objects: usize,
    pub reclaimed_ciphertext_bytes: u64,
    pub backup: UnitReclaimBackup,
    pub resumed: bool,
}
fn candidate_coverage(c: &DirectContainerCandidate) -> Result<String> {
    Ok(sha(&serde_json::to_vec(c)?))
}
fn validate_candidate(c: &DirectContainerCandidate) -> Result<()> {
    check_container_descriptor(&c.source)?;
    validate_sha(&c.origin_manifest_sha256)?;
    ensure!(
        !c.slots.is_empty() && c.slots.len() <= MAX_RECORDS,
        "invalid direct slot coverage count"
    );
    let mut cursor = 0u64;
    let mut ids = BTreeSet::new();
    for id in &c.slots {
        id.validate()?;
        let (r, source) = id
            .direct_record()
            .context("source proof contains non-direct chunk")?;
        ensure!(
            source == c.source && r.position == cursor && ids.insert(id),
            "direct origin slots gap/overlap or identity differs"
        );
        cursor = cursor
            .checked_add(r.wire_bytes)
            .context("direct source coverage overflow")?;
    }
    ensure!(
        cursor == c.source.wire_bytes,
        "direct origin coverage incomplete"
    );
    Ok(())
}
fn verify_candidate_bytes(
    unit: &str,
    c: &DirectContainerCandidate,
    bytes: &[u8],
    key: &dyn WireKey,
) -> Result<()> {
    validate_candidate(c)?;
    ensure!(
        bytes.len() as u64 == c.source.wire_bytes && sha(bytes) == c.source.ciphertext_sha256,
        "direct source whole digest mismatch"
    );
    for id in &c.slots {
        let (r, _) = id.direct_record().context("direct slot missing")?;
        let a = r.position as usize;
        let z = a
            .checked_add(r.wire_bytes as usize)
            .context("slot overflow")?;
        let data = bytes.get(a..z).context("slot out of bounds")?;
        ensure!(
            sha(data) == r.ciphertext_sha256,
            "direct source slot ciphertext mismatch"
        );
        id.verify_ciphertext(unit, data, key)?;
    }
    Ok(())
}
struct OriginInventory {
    descriptor: Container,
    referenced: BTreeSet<CompactionObjectId>,
    origin: Option<(String, BTreeSet<CompactionObjectId>)>,
}
impl DavClient {
    /// Scan committed independent directory ancestry; uncommitted direct
    /// candidates can never enter inventory. The origin plan must contain a
    /// complete coverage of every original direct container byte.
    fn direct_inventory(
        &self,
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
        resolver: &UnitResolver<'_>,
    ) -> Result<(Vec<DirectContainerCandidate>, usize)> {
        self.direct_inventory_with_parent_pin(unit, head, key, resolver, None)
    }
    fn direct_inventory_with_parent_pin(
        &self,
        unit: &str,
        head: &Head,
        key: &dyn WireKey,
        resolver: &UnitResolver<'_>,
        required_parent: Option<(&str, &str)>,
    ) -> Result<(Vec<DirectContainerCandidate>, usize)> {
        let mut h = head.clone();
        let mut visited = BTreeSet::new();
        let mut history = BTreeMap::new();
        let mut table: BTreeMap<String, OriginInventory> = BTreeMap::new();
        let mut count = 0usize;
        loop {
            let manifest = self.read_dir_manifest_resolved(unit, &h, key, resolver)?;
            ensure!(
                visited.len() < MAX_HISTORY && visited.insert(manifest.plan_id.clone()),
                "direct origin history cycle/limit"
            );
            let origin_hash = h
                .manifest_sha256
                .clone()
                .context("origin manifest digest absent")?;
            history.insert(
                manifest.plan_id.clone(),
                (
                    origin_hash.clone(),
                    manifest.tree_sha256.clone(),
                    manifest.transport.clone(),
                ),
            );
            let mut origin_slots = BTreeSet::new();
            for f in &manifest.files {
                for chunk in &f.chunks {
                    if chunk.direct_locator.is_none() {
                        continue;
                    }
                    let id = CompactionObjectId::chunk(f, chunk);
                    let (_, desc) = id.direct_record().context("direct locator missing")?;
                    let entry = table.entry(desc.id.clone()).or_insert(OriginInventory {
                        descriptor: desc.clone(),
                        referenced: BTreeSet::new(),
                        origin: None,
                    });
                    ensure!(
                        entry.descriptor == desc,
                        "conflicting history direct source descriptor"
                    );
                    if entry.referenced.insert(id.clone()) {
                        count += 1;
                        ensure!(
                            count <= MAX_RECORDS,
                            "direct inventory exceeds bounded slot count"
                        );
                    }
                    if desc.id == manifest.plan_id {
                        origin_slots.insert(id);
                    }
                }
            }
            if !origin_slots.is_empty() {
                let entry = table
                    .get_mut(&manifest.plan_id)
                    .context("direct origin absent")?;
                ensure!(
                    entry.origin.replace((origin_hash, origin_slots)).is_none(),
                    "duplicate origin manifest"
                );
            }
            match (&manifest.parent_plan_id, &manifest.parent_manifest_sha256) {
                (None, None) => break,
                (Some(p), Some(s)) => {
                    h = Head {
                        format_version: 1,
                        plan_id: Some(p.clone()),
                        manifest_sha256: Some(s.clone()),
                    }
                }
                _ => bail!("direct origin history incomplete"),
            }
        }
        if let Some((plan, hash)) = required_parent {
            ensure!(
                history.get(plan).is_some_and(|h| h.0 == hash),
                "root2 predecessor baseline is not an exact committed directory ref"
            );
        }
        self.verify_direct_catalog_pins(unit, &history, key)?;
        let mut out = Vec::new();
        for (_, entry) in table {
            let (origin_manifest_sha256, origin) = entry
                .origin
                .context("direct container has no authenticated committed origin")?;
            ensure!(
                entry.referenced == origin,
                "direct references outside complete origin slot proof"
            );
            let mut slots = origin.into_iter().collect::<Vec<_>>();
            slots.sort_by_key(|id| id.direct_record().map(|r| r.0.position).unwrap_or(u64::MAX));
            let c = DirectContainerCandidate {
                source: entry.descriptor,
                origin_manifest_sha256,
                slots,
            };
            validate_candidate(&c)?;
            if let Some(m) = resolver
                .map
                .as_ref()
                .and_then(|map| map.direct_move(&c.source.id))
            {
                ensure!(
                    m.source == c.source
                        && m.origin_manifest_sha256 == c.origin_manifest_sha256
                        && m.coverage_sha256 == candidate_coverage(&c)?,
                    "direct map origin proof changed"
                );
            }
            out.push(c);
        }
        if let Some(map) = resolver.map.as_ref() {
            for m in &map.direct_moves {
                ensure!(
                    out.binary_search_by(|c| c.source.id.cmp(&m.source.id))
                        .is_ok(),
                    "mapped source not in committed history"
                );
            }
        }
        Ok((out, visited.len()))
    }
    fn direct_source_bytes(
        &self,
        unit: &str,
        c: &DirectContainerCandidate,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        let (bytes, tag) = self
            .get_tagged(
                &container_path(unit, &c.source.id),
                c.source.wire_bytes as usize,
            )?
            .context("direct original source missing")?;
        ensure!(tag == c.source.etag, "direct source ETag changed");
        verify_candidate_bytes(unit, c, &bytes, key)?;
        Ok(bytes)
    }
    fn direct_source_head(&self, unit: &str, c: &Container) -> Result<bool> {
        let r = self
            .request(Method::HEAD, &container_path(unit, &c.id))?
            .send()?;
        if r.status() == StatusCode::NOT_FOUND {
            return Ok(false);
        }
        ensure!(
            r.status() == StatusCode::OK,
            "direct source HEAD failed {}",
            r.status()
        );
        let size = r
            .headers()
            .get(CONTENT_LENGTH)
            .context("direct source missing length")?
            .to_str()?
            .parse::<u64>()?;
        ensure!(
            etag(r.headers())? == c.etag && size == c.wire_bytes,
            "direct original source changed"
        );
        Ok(true)
    }
    fn get_bundle_bytes(&self, unit: &str, c: &Container) -> Result<Vec<u8>> {
        let (bytes, tag) = self
            .get_tagged(&bundle_path(unit, &c.id), c.wire_bytes as usize)?
            .context("consolidation bundle missing")?;
        ensure!(
            tag == c.etag
                && bytes.len() as u64 == c.wire_bytes
                && sha(&bytes) == c.ciphertext_sha256,
            "consolidation bundle validator/hash differs"
        );
        Ok(bytes)
    }
    pub(super) fn verify_all_bundles(&self, unit: &str, map: &StorageMap) -> Result<()> {
        for bundle in &map.bundles {
            let bytes = self.get_bundle_bytes(unit, bundle)?;
            for mv in map.direct_moves.iter().filter(|m| m.bundle_id == bundle.id) {
                let a = mv.position as usize;
                let z = a
                    .checked_add(mv.source.wire_bytes as usize)
                    .context("slice overflow")?;
                ensure!(
                    sha(bytes.get(a..z).context("slice missing")?) == mv.source.ciphertext_sha256,
                    "bundle whole source slice differs"
                );
            }
        }
        Ok(())
    }
    pub fn plan_direct_container_consolidation(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_container_bytes: usize,
    ) -> Result<DirectConsolidationPlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        ensure!(
            (1024..=MAX_CONTAINER_BYTES).contains(&target_container_bytes),
            "bundle target must be 1KiB–64MiB"
        );
        let (h, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            h.format_version >= 3,
            "paged gate3 required before direct consolidation"
        );
        let (s, st) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let resolver = self.unit_resolver(unit, key)?;
        let map = resolver.map.as_ref().context("paged map missing")?;
        ensure!(
            h.format_version == map.format_version + 1
                && s.plan_id.as_deref() == Some(map.generation.as_str())
                && s.manifest_sha256 == resolver.map_sha256,
            "incomplete or changed gate/map migration: resume exact approved journal"
        );
        let (inventory, historical_manifests) = self.direct_inventory(unit, &h, key, &resolver)?;
        let mut candidates = Vec::new();
        for c in inventory {
            if map.direct_move(&c.source.id).is_some()
                || c.source.wire_bytes > target_container_bytes as u64
            {
                continue;
            }
            ensure!(
                self.direct_source_head(unit, &c.source)?,
                "unmapped committed direct source absent"
            );
            candidates.push(c);
        }
        let candidate_wire_bytes = candidates.iter().map(|c| c.source.wire_bytes).sum();
        let estimated_bundles = direct_groups(&candidates, target_container_bytes).len();
        Ok(DirectConsolidationPlan {
            unit_id: unit.into(),
            server_sha256: sha(self.base.as_str().as_bytes()),
            directory_plan_id: h.plan_id.context("no directory revision")?,
            directory_manifest_sha256: h.manifest_sha256.context("no directory digest")?,
            directory_etag: dt,
            storage_generation: s.plan_id.context("no storage generation")?,
            storage_map_sha256: s.manifest_sha256.context("no storage digest")?,
            storage_etag: st,
            target_container_bytes,
            candidates,
            candidate_wire_bytes,
            historical_manifests,
            mapped_sources: map.direct_moves.len(),
            estimated_bundles,
        })
    }
}
fn direct_groups(candidates: &[DirectContainerCandidate], target: usize) -> Vec<Vec<usize>> {
    let mut result = vec![];
    let mut current = vec![];
    let mut total = 0u64;
    for (i, c) in candidates.iter().enumerate() {
        if !current.is_empty() && total + c.source.wire_bytes > target as u64 {
            result.push(std::mem::take(&mut current));
            total = 0;
        }
        current.push(i);
        total += c.source.wire_bytes;
    }
    if !current.is_empty() {
        result.push(current)
    }
    result
}
fn validate_direct_plan(p: &DirectConsolidationPlan) -> Result<()> {
    validate_unit(&p.unit_id)?;
    validate_sha(&p.server_sha256)?;
    validate_plan(&p.directory_plan_id)?;
    validate_sha(&p.directory_manifest_sha256)?;
    validate_plan(&p.storage_generation)?;
    validate_sha(&p.storage_map_sha256)?;
    strong_tag(&p.directory_etag)?;
    strong_tag(&p.storage_etag)?;
    ensure!(
        (1024..=MAX_CONTAINER_BYTES).contains(&p.target_container_bytes)
            && p.candidates.len() <= MAX_RECORDS,
        "direct plan bounds"
    );
    let mut count = 0usize;
    let mut bytes = 0u64;
    let mut previous = "";
    for c in &p.candidates {
        validate_candidate(c)?;
        ensure!(
            c.source.id.as_str() > previous
                && c.source.wire_bytes <= p.target_container_bytes as u64,
            "direct candidate ordering/size"
        );
        previous = &c.source.id;
        count = count
            .checked_add(c.slots.len())
            .context("slot count overflow")?;
        bytes = bytes
            .checked_add(c.source.wire_bytes)
            .context("source bytes overflow")?;
    }
    ensure!(
        count <= MAX_RECORDS
            && bytes == p.candidate_wire_bytes
            && direct_groups(&p.candidates, p.target_container_bytes).len() == p.estimated_bundles,
        "direct plan inventory changed"
    );
    Ok(())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BundleBatch {
    bundle: Container,
    moves: Vec<DirectMove>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectJournal {
    approved: DirectConsolidationPlan,
    generation: String,
    batches: Vec<Batch>,
    completed: Vec<BundleBatch>,
}
fn direct_journal_aad(p: &DirectConsolidationPlan) -> Result<String> {
    Ok(aad(
        &p.unit_id,
        &format!(
            "DIRECT-CONSOLIDATION-JOURNAL-V1/{}",
            sha(&serde_json::to_vec(p)?)
        ),
    ))
}
fn save_direct_state<T: Serialize>(
    path: &Path,
    key: &dyn WireKey,
    associated: &str,
    value: &T,
) -> Result<()> {
    let plain = serde_json::to_vec(value)?;
    ensure!(plain.len() <= MAX_JOURNAL_BYTES, "direct journal too large");
    persist_reclaim_bytes(path, &seal(key, associated, &plain)?, true)
}
fn lock_local_journal(path: &Path) -> Result<File> {
    validate_journal_path(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    real_directory(parent)?;
    let mut name = path
        .file_name()
        .context("journal filename missing")?
        .to_os_string();
    name.push(".lock");
    let lock = parent.join(name);
    validate_journal_path(&lock)?;
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock)?;
    f.try_lock()
        .context("another direct maintenance transaction holds this journal")?;
    Ok(f)
}
fn validate_direct_journal(j: &DirectJournal, p: &DirectConsolidationPlan) -> Result<()> {
    ensure!(
        j.approved == *p && j.completed.len() <= j.batches.len(),
        "direct consolidation journal differs"
    );
    validate_plan(&j.generation)?;
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for (index, b) in j.batches.iter().enumerate() {
        validate_plan(&b.id)?;
        ensure!(
            ids.insert(&b.id) && !b.indices.is_empty(),
            "duplicate/empty bundle candidate"
        );
        let mut total = 0u64;
        for &i in &b.indices {
            let c = p.candidates.get(i).context("bundle index out of range")?;
            ensure!(seen.insert(i), "duplicate source index");
            total += c.source.wire_bytes;
        }
        ensure!(
            total <= p.target_container_bytes as u64,
            "bundle exceeds target"
        );
        if let Some(done) = j.completed.get(index) {
            check_container_descriptor(&done.bundle)?;
            ensure!(
                done.bundle.id == b.id
                    && done.bundle.wire_bytes == total
                    && done.moves.len() == b.indices.len(),
                "bundle completed descriptor mismatch"
            );
            let mut position = 0;
            for (&i, mv) in b.indices.iter().zip(&done.moves) {
                let c = &p.candidates[i];
                ensure!(
                    mv.source == c.source
                        && mv.bundle_id == b.id
                        && mv.position == position
                        && mv.origin_manifest_sha256 == c.origin_manifest_sha256
                        && mv.coverage_sha256 == candidate_coverage(c)?,
                    "bundle completed source proof mismatch"
                );
                position += c.source.wire_bytes;
            }
        }
    }
    ensure!(
        seen.len() == p.candidates.len(),
        "bundle source coverage incomplete"
    );
    Ok(())
}
impl DavClient {
    fn verify_completed_bundle(
        &self,
        p: &DirectConsolidationPlan,
        b: &Batch,
        done: &BundleBatch,
        key: &dyn WireKey,
    ) -> Result<()> {
        let bytes = self.get_bundle_bytes(&p.unit_id, &done.bundle)?;
        for (&i, mv) in b.indices.iter().zip(&done.moves) {
            let a = mv.position as usize;
            let z = a
                .checked_add(mv.source.wire_bytes as usize)
                .context("bundle offset overflow")?;
            verify_candidate_bytes(
                &p.unit_id,
                &p.candidates[i],
                bytes.get(a..z).context("bundle slice absent")?,
                key,
            )?;
        }
        Ok(())
    }
    fn upload_bundle_batch(
        &self,
        p: &DirectConsolidationPlan,
        b: &Batch,
        key: &dyn WireKey,
    ) -> std::result::Result<BundleBatch, PartFailure> {
        let mut wire = Vec::new();
        let mut moves = Vec::new();
        for &i in &b.indices {
            let c = &p.candidates[i];
            let bytes = self.direct_source_bytes(&p.unit_id, c, key)?;
            let position = wire.len() as u64;
            wire.extend_from_slice(&bytes);
            moves.push(DirectMove {
                source: c.source.clone(),
                bundle_id: b.id.clone(),
                position,
                origin_manifest_sha256: c.origin_manifest_sha256.clone(),
                coverage_sha256: candidate_coverage(c)?,
            });
        }
        let tag = self.put_raw_at(&bundle_path(&p.unit_id, &b.id), &wire)?;
        let done = BundleBatch {
            bundle: Container {
                id: b.id.clone(),
                wire_bytes: wire.len() as u64,
                ciphertext_sha256: sha(&wire),
                etag: tag,
            },
            moves,
        };
        self.verify_completed_bundle(p, b, &done, key)?;
        Ok(done)
    }
    pub fn execute_direct_container_consolidation(
        &self,
        p: &DirectConsolidationPlan,
        key: &dyn WireKey,
        journal: &Path,
    ) -> Result<DirectConsolidationReport> {
        self.ensure_wire_key(key)?;
        validate_direct_plan(p)?;
        ensure!(
            p.server_sha256 == sha(self.base.as_str().as_bytes()),
            "wrong consolidation server"
        );
        let _local_lock = lock_local_journal(journal)?;
        let associated = direct_journal_aad(p)?;
        let resumed = journal.exists();
        let mut j = if resumed {
            serde_json::from_slice::<DirectJournal>(&unseal(
                key,
                &associated,
                &read_regular(journal, MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
            )?)?
        } else {
            ensure!(
                self.plan_direct_container_consolidation(
                    &p.unit_id,
                    key,
                    p.target_container_bytes
                )? == *p,
                "stale direct consolidation preview"
            );
            if p.candidates.is_empty() {
                let (h, _) = self
                    .get_head_at(&p.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
                    .context("directory missing")?;
                let map = self
                    .unit_resolver(&p.unit_id, key)?
                    .map
                    .context("map missing")?;
                return Ok(DirectConsolidationReport {
                    unit_id: p.unit_id.clone(),
                    directory_plan_id: p.directory_plan_id.clone(),
                    storage_generation: map.generation.clone(),
                    storage_map_sha256: p.storage_map_sha256.clone(),
                    directory_format_version: h.format_version,
                    storage_map_format_version: map.format_version,
                    map_pages: map.page_count(),
                    relocated_sources: 0,
                    new_bundles: 0,
                    duplicated_ciphertext_bytes: 0,
                    total_mapped_sources: map.direct_moves.len(),
                    total_bundles: map.bundles.len(),
                    deleted_objects: 0,
                    resumed: false,
                });
            }
            let j = DirectJournal {
                approved: p.clone(),
                generation: Uuid::new_v4().to_string(),
                batches: direct_groups(&p.candidates, p.target_container_bytes)
                    .into_iter()
                    .map(|indices| Batch {
                        id: Uuid::new_v4().to_string(),
                        indices,
                    })
                    .collect(),
                completed: vec![],
            };
            save_direct_state(journal, key, &associated, &j)?;
            j
        };
        validate_direct_journal(&j, p)?;
        let unit = p.unit_id.as_str();
        let (dir, dir_tag) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory missing")?;
        ensure!(
            dir.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                && dir.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str()),
            "direct consolidation directory advanced"
        );
        let (storage, storage_tag) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage missing")?;
        let published = storage.plan_id.as_deref() == Some(j.generation.as_str());
        if !published {
            ensure!(
                dir_tag == p.directory_etag
                    && storage_tag == p.storage_etag
                    && storage.plan_id.as_deref() == Some(p.storage_generation.as_str())
                    && storage.manifest_sha256.as_deref() == Some(p.storage_map_sha256.as_str()),
                "direct consolidation predecessor changed"
            );
        }
        let resolver = self.unit_resolver(unit, key)?;
        let (inventory, _) = self.direct_inventory(unit, &dir, key, &resolver)?;
        for c in &p.candidates {
            ensure!(
                inventory
                    .binary_search_by(|v| v.source.id.cmp(&c.source.id))
                    .ok()
                    .is_some_and(|i| inventory[i] == *c),
                "direct origin inventory changed"
            );
        }
        self.probe_webdav_write_capabilities()?;
        self.mkcol(&["units", unit, "storage", "v4"])?;
        self.mkcol(&["units", unit, "storage", "v4", "direct-bundles"])?;
        for (n, done) in j.completed.iter().enumerate() {
            self.verify_completed_bundle(p, &j.batches[n], done, key)?;
        }
        if published {
            ensure!(
                j.completed.len() == j.batches.len(),
                "published bundle transaction incomplete"
            )
        }
        while j.completed.len() < j.batches.len() {
            let i = j.completed.len();
            let batch = j.batches[i].clone();
            match self.upload_bundle_batch(p, &batch, key) {
                Ok(done) => {
                    j.completed.push(done);
                    save_direct_state(journal, key, &associated, &j)?;
                }
                Err(PartFailure::TooLarge) if batch.indices.len() > 1 => {
                    let mid = batch.indices.len() / 2;
                    j.batches.splice(
                        i..i + 1,
                        [
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: batch.indices[..mid].to_vec(),
                            },
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: batch.indices[mid..].to_vec(),
                            },
                        ],
                    );
                    save_direct_state(journal, key, &associated, &j)?;
                }
                Err(PartFailure::TooLarge) => {
                    bail!("413 indivisible direct source; originals retained")
                }
                Err(PartFailure::Collision) => {
                    bail!("immutable bundle collision; originals retained")
                }
                Err(PartFailure::Other(e)) => return Err(e),
            }
        }
        let mut map = self.read_storage_map(
            unit,
            &Head {
                format_version: 1,
                plan_id: Some(p.storage_generation.clone()),
                manifest_sha256: Some(p.storage_map_sha256.clone()),
            },
            key,
        )?;
        ensure!(
            map.format_version >= 2,
            "direct consolidation requires paged predecessor"
        );
        map.format_version = map.format_version.max(3);
        map.parent_generation = Some(p.storage_generation.clone());
        map.parent_sha256 = Some(p.storage_map_sha256.clone());
        map.generation = j.generation.clone();
        map.based_on_directory_plan = p.directory_plan_id.clone();
        map.based_on_directory_sha256 = p.directory_manifest_sha256.clone();
        for done in &j.completed {
            map.bundles.push(done.bundle.clone());
            map.direct_moves.extend(done.moves.clone());
        }
        map.bundles.sort_by(|a, b| a.id.cmp(&b.id));
        map.direct_moves
            .sort_by(|a, b| a.source.id.cmp(&b.source.id));
        map.validate(unit, &map.generation)?;
        self.verify_all_bundles(unit, &map)?;
        let (plain, pages) = encode_paged_map(&map)?;
        let next = Head {
            format_version: 1,
            plan_id: Some(map.generation.clone()),
            manifest_sha256: Some(sha(&plain)),
        };
        if published {
            ensure!(
                storage == next && self.read_storage_map(unit, &storage, key)? == map,
                "published bundle map differs"
            );
        } else {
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
                .map_err(|_| anyhow!("bundle map page PUT failed"))?;
            }
            self.put_immutable(
                &map_path(unit, &map.generation),
                &map_aad(unit, &map.generation),
                &plain,
                key,
            )
            .map_err(|_| anyhow!("bundle root PUT failed"))?;
            ensure!(
                self.read_storage_map(unit, &next, key)? == map,
                "bundle map readback differs"
            );
        }
        let dir_path = ["units", unit, DIR_HEAD];
        let token = self.lock_pointer(&dir_path)?;
        let result = (|| -> Result<()> {
            let (current, tag) = self
                .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .context("directory missing")?;
            ensure!(
                current.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                    && current.manifest_sha256.as_deref()
                        == Some(p.directory_manifest_sha256.as_str()),
                "direct directory changed"
            );
            let (stored, st) = self
                .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .context("storage missing")?;
            if stored != next {
                ensure!(
                    tag == p.directory_etag
                        && st == p.storage_etag
                        && stored.plan_id.as_deref() == Some(p.storage_generation.as_str())
                        && stored.manifest_sha256.as_deref() == Some(p.storage_map_sha256.as_str()),
                    "direct consolidation stale before commit"
                );
                self.publish_at(unit, &st, &next, key, STORAGE_HEAD, STORAGE_CONTEXT)?;
            }
            if current.format_version < map.format_version + 1 {
                ensure!(
                    tag == p.directory_etag,
                    "directory validator changed before gate4"
                );
                let gate = Head {
                    format_version: map.format_version + 1,
                    plan_id: current.plan_id.clone(),
                    manifest_sha256: current.manifest_sha256.clone(),
                };
                let encoded = seal(key, &aad(unit, DIR_CONTEXT), &serde_json::to_vec(&gate)?)?;
                let response = self
                    .request(Method::PUT, &dir_path)?
                    .header(IF_MATCH, tag.as_str())
                    .header("If", format!("({token})"))
                    .body(encoded)
                    .send();
                if let Ok(ref r) = response {
                    ensure!(
                        r.status().is_success(),
                        "gate4 publication refused {}",
                        r.status()
                    );
                }
                ensure!(
                    self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                        .is_some_and(|(h, _)| h == gate),
                    "gate4 commit unconfirmed"
                );
            }
            Ok(())
        })();
        let release = self.unlock_pointer(&dir_path, &token);
        result?;
        release?;
        ensure!(
            self.get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .is_some_and(|(h, _)| h == next),
            "bundle map commit changed"
        );
        ensure!(
            self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .is_some_and(|(h, _)| h.format_version == map.format_version + 1
                    && h.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                    && h.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str())),
            "gate4 directory changed"
        );
        Ok(DirectConsolidationReport {
            unit_id: unit.into(),
            directory_plan_id: p.directory_plan_id.clone(),
            storage_generation: map.generation.clone(),
            storage_map_sha256: next.manifest_sha256.unwrap(),
            directory_format_version: map.format_version + 1,
            storage_map_format_version: map.format_version,
            map_pages: pages.len(),
            relocated_sources: p.candidates.len(),
            new_bundles: j.completed.len(),
            duplicated_ciphertext_bytes: p.candidate_wire_bytes,
            total_mapped_sources: map.direct_moves.len(),
            total_bundles: map.bundles.len(),
            deleted_objects: 0,
            resumed,
        })
    }
}

fn validate_direct_reclaim_plan(p: &DirectContainerReclaimPlan) -> Result<()> {
    validate_unit(&p.unit_id)?;
    ensure!(
        p.unit_id == p.backup_plan.unit_id && p.candidates.len() <= MAX_RECORDS,
        "direct reclaim backup identity or bound differs"
    );
    validate_reclaim_plan(&p.backup_plan)?;
    let mut previous = "";
    let mut bytes = 0u64;
    let mut count = 0usize;
    for c in &p.candidates {
        validate_candidate(c)?;
        ensure!(
            c.source.id.as_str() > previous,
            "duplicate direct reclaim source"
        );
        previous = &c.source.id;
        bytes = bytes
            .checked_add(c.source.wire_bytes)
            .context("direct reclaim bytes overflow")?;
        count = count
            .checked_add(c.slots.len())
            .context("direct reclaim slot count overflow")?;
    }
    ensure!(
        bytes == p.candidate_wire_bytes && count <= MAX_RECORDS,
        "direct reclaim inventory differs"
    );
    Ok(())
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectReclaimJournal {
    approved: DirectContainerReclaimPlan,
    backup: UnitReclaimBackup,
    completed: usize,
    pending: bool,
}
fn direct_reclaim_aad(p: &DirectContainerReclaimPlan) -> Result<String> {
    Ok(aad(
        &p.unit_id,
        &format!("DIRECT-RECLAIM-JOURNAL-V1/{}", sha(&serde_json::to_vec(p)?)),
    ))
}
fn direct_backup_source(
    p: &DirectContainerReclaimPlan,
    c: &DirectContainerCandidate,
    key: &dyn WireKey,
    dir: &Path,
) -> Result<Vec<u8>> {
    // Prove this source UUID is the authenticated origin revision plan,
    // not a caller-supplied arbitrary collection of valid ciphertext slots.
    let id = CompactionObjectId::manifest(&c.source.id, &c.origin_manifest_sha256);
    let cipher = read_regular(
        &backup_object_path(dir, &id)?,
        MAX_MANIFEST_SIZE + ENVELOPE_OVERHEAD,
    )?;
    id.verify_ciphertext(&p.unit_id, &cipher, key)?;
    let plain = unseal(key, &revision_aad(&p.unit_id, &c.source.id), &cipher)?;
    let origin: DirectoryManifest = serde_json::from_slice(&plain)?;
    let mut origin_slots = Vec::new();
    for f in &origin.files {
        for chunk in &f.chunks {
            if chunk
                .direct_locator
                .as_ref()
                .is_some_and(|l| l.container_id == c.source.id)
            {
                origin_slots.push(CompactionObjectId::chunk(f, chunk));
            }
        }
    }
    origin_slots.sort_by_key(|id| id.direct_record().map(|r| r.0.position).unwrap_or(u64::MAX));
    ensure!(
        origin_slots == c.slots,
        "offline origin manifest slot coverage differs from reviewed direct source"
    );
    let mut wire = Vec::with_capacity(c.source.wire_bytes as usize);
    for id in &c.slots {
        let (r, _) = id
            .direct_record()
            .context("direct backup slot lacks locator")?;
        ensure!(
            r.position == wire.len() as u64,
            "direct backup slots not contiguous"
        );
        let part = read_regular(&backup_object_path(dir, id)?, r.wire_bytes as usize)?;
        ensure!(
            part.len() as u64 == r.wire_bytes && sha(&part) == r.ciphertext_sha256,
            "direct backup slot differs"
        );
        id.verify_ciphertext(&p.unit_id, &part, key)?;
        wire.extend_from_slice(&part);
    }
    // Independently reconstruct original WHOLE source bytes from the
    // separately encrypted committed-chain backup, not the live map.
    verify_candidate_bytes(&p.unit_id, c, &wire, key)?;
    Ok(wire)
}
/// Verify the nested independent backup and reconstruct every approved
/// original direct container from exact ciphertext slots, without HTTP.
pub fn verify_direct_container_reclaim_backup(
    p: &DirectContainerReclaimPlan,
    key: &dyn WireKey,
    backup_dir: &Path,
) -> Result<UnitReclaimBackup> {
    validate_direct_reclaim_plan(p)?;
    let report = verify_unit_reclaim_backup(&p.backup_plan, key, backup_dir)?;
    for c in &p.candidates {
        direct_backup_source(p, c, key, backup_dir)?;
    }
    Ok(report)
}
impl DavClient {
    fn direct_reclaim_map(
        &self,
        p: &DirectContainerReclaimPlan,
        key: &dyn WireKey,
    ) -> Result<StorageMap> {
        validate_direct_reclaim_plan(p)?;
        let map = self.reclaim_current_map(&p.backup_plan, key)?;
        ensure!(map.format_version == 3, "gate4/direct map required");
        for c in &p.candidates {
            let m = map
                .direct_move(&c.source.id)
                .context("direct source not mapped")?;
            ensure!(
                m.source == c.source
                    && m.origin_manifest_sha256 == c.origin_manifest_sha256
                    && m.coverage_sha256 == candidate_coverage(c)?,
                "direct source proof differs from current map"
            );
        }
        Ok(map)
    }
    pub fn plan_direct_container_reclaim(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<DirectContainerReclaimPlan> {
        self.ensure_wire_key(key)?;
        let backup_plan = self.plan_unit_reclaim(unit, key)?;
        let (h, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory missing")?;
        ensure!(h.format_version == 4, "gate4 required for direct reclaim");
        let resolver = self.unit_resolver(unit, key)?;
        let map = resolver.map.as_ref().context("direct map missing")?;
        ensure!(map.format_version == 3, "direct map format differs");
        let (inventory, _) = self.direct_inventory(unit, &h, key, &resolver)?;
        let mut candidates = vec![];
        for c in inventory {
            if map.direct_move(&c.source.id).is_some()
                && self.direct_source_head(unit, &c.source)?
            {
                candidates.push(c);
            }
        }
        let p = DirectContainerReclaimPlan {
            unit_id: unit.into(),
            backup_plan,
            candidate_wire_bytes: candidates.iter().map(|c| c.source.wire_bytes).sum(),
            candidates,
        };
        self.direct_reclaim_map(&p, key)?;
        Ok(p)
    }
    fn verified_direct_target(
        &self,
        unit: &str,
        map: &StorageMap,
        c: &DirectContainerCandidate,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        let mv = map
            .direct_move(&c.source.id)
            .context("direct mapping missing")?;
        ensure!(
            mv.source == c.source
                && mv.coverage_sha256 == candidate_coverage(c)?
                && mv.origin_manifest_sha256 == c.origin_manifest_sha256,
            "target source proof mismatch"
        );
        let b = map.bundle(&mv.bundle_id).context("direct target missing")?;
        let bytes = self.get_bundle_bytes(unit, b)?;
        let a = mv.position as usize;
        let z = a
            .checked_add(c.source.wire_bytes as usize)
            .context("target slice overflow")?;
        let slice = bytes.get(a..z).context("target source slice absent")?;
        verify_candidate_bytes(unit, c, slice, key)?;
        Ok(slice.to_vec())
    }
    pub fn execute_direct_container_reclaim(
        &self,
        p: &DirectContainerReclaimPlan,
        key: &dyn WireKey,
        backup_dir: &Path,
        journal: &Path,
        old_clients_isolated: bool,
    ) -> Result<DirectContainerReclaimReport> {
        self.ensure_wire_key(key)?;
        ensure!(
            old_clients_isolated,
            "explicit old-client isolation attestation required"
        );
        let map = self.direct_reclaim_map(p, key)?;
        let backup = verify_direct_container_reclaim_backup(p, key, backup_dir)?;
        let parent = journal
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        ensure!(
            !fs::canonicalize(parent)?.starts_with(fs::canonicalize(backup_dir)?),
            "journal must be separate from backup"
        );
        let _lock = lock_local_journal(journal)?;
        let associated = direct_reclaim_aad(p)?;
        let resumed = journal.exists();
        let mut j = if resumed {
            let j: DirectReclaimJournal = serde_json::from_slice(&unseal(
                key,
                &associated,
                &read_regular(journal, MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
            )?)?;
            ensure!(
                j.approved == *p
                    && j.backup == backup
                    && j.completed <= p.candidates.len()
                    && (!j.pending || j.completed < p.candidates.len()),
                "direct reclaim journal differs"
            );
            j
        } else {
            ensure!(
                self.plan_direct_container_reclaim(&p.unit_id, key)? == *p,
                "stale direct reclaim plan; review again"
            );
            DirectReclaimJournal {
                approved: p.clone(),
                backup: backup.clone(),
                completed: 0,
                pending: false,
            }
        };
        let (h, _) = self
            .get_head_at(&p.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory missing")?;
        let resolver = self.unit_resolver(&p.unit_id, key)?;
        let (inventory, _) = self.direct_inventory(&p.unit_id, &h, key, &resolver)?;
        for c in &p.candidates {
            ensure!(
                inventory
                    .binary_search_by(|v| v.source.id.cmp(&c.source.id))
                    .ok()
                    .is_some_and(|i| inventory[i] == *c),
                "direct reclaim origin inventory changed"
            );
        }
        self.verify_all_bundles(&p.unit_id, &map)?;
        // Maintenance is fail-closed if a different already-mapped legacy
        // target in the same unit is corrupt, even with an independent
        // backup and intact direct duplicate proof.
        for container in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|r| r.container_id == container.id)
                .cloned()
                .collect();
            self.verify_completed_batch(
                &p.unit_id,
                &CompletedBatch {
                    container: container.clone(),
                    records,
                },
                key,
            )?;
        }
        for c in &p.candidates {
            let local = direct_backup_source(p, c, key, backup_dir)?;
            ensure!(
                local == self.verified_direct_target(&p.unit_id, &map, c, key)?,
                "backup and target original bytes differ"
            );
        }
        for c in &p.candidates[..j.completed] {
            ensure!(
                !self.direct_source_head(&p.unit_id, &c.source)?,
                "completed direct source reappeared; stop"
            );
        }
        self.probe_conditional_delete()?;
        if !resumed {
            save_direct_state(journal, key, &associated, &j)?;
        }
        let unit = p.unit_id.as_str();
        while j.completed < p.candidates.len() {
            let c = &p.candidates[j.completed];
            let dir_path = ["units", unit, DIR_HEAD];
            let dir_token = self.lock_pointer(&dir_path)?;
            let outcome = (|| -> Result<()> {
                let current = self.direct_reclaim_map(p, key)?;
                let local = direct_backup_source(p, c, key, backup_dir)?;
                ensure!(
                    local == self.verified_direct_target(unit, &current, c, key)?,
                    "fresh direct target/backup mismatch"
                );
                if !self.direct_source_head(unit, &c.source)? {
                    ensure!(
                        j.pending,
                        "direct source missing without durable pending intent"
                    );
                    return Ok(());
                }
                let path = container_path(unit, &c.source.id);
                let source_token = self.lock_pointer(&path)?;
                let result = (|| -> Result<()> {
                    let original = self.direct_source_bytes(unit, c, key)?;
                    ensure!(
                        original == local,
                        "direct original not exact independent backup"
                    );
                    self.direct_reclaim_map(p, key)?;
                    j.pending = true;
                    save_direct_state(journal, key, &associated, &j)?;
                    let started = std::time::Instant::now();
                    self.refresh_reclaim_lock(&dir_path, &dir_token)?;
                    self.refresh_reclaim_lock(&path, &source_token)?;
                    ensure!(
                        started.elapsed() < Duration::from_secs(20),
                        "direct reclaim lease refresh slow"
                    );
                    let response = self
                        .request(Method::DELETE, &path)?
                        .header(IF_MATCH, c.source.etag.as_str())
                        .header("If", format!("({source_token})"))
                        .send();
                    if let Ok(ref r) = response {
                        ensure!(
                            r.status().is_success(),
                            "conditional direct source DELETE refused {}",
                            r.status()
                        );
                    }
                    ensure!(
                        !self.direct_source_head(unit, &c.source)?,
                        "direct DELETE unconfirmed; resume pending journal"
                    );
                    Ok(())
                })();
                if result.is_err() {
                    let _ = self.unlock_pointer(&path, &source_token);
                }
                result
            })();
            let release = self.unlock_pointer(&dir_path, &dir_token);
            outcome?;
            release?;
            j.completed += 1;
            j.pending = false;
            save_direct_state(journal, key, &associated, &j)?;
        }
        Ok(DirectContainerReclaimReport {
            unit_id: unit.into(),
            directory_plan_id: p.backup_plan.directory_plan_id.clone(),
            storage_generation: p.backup_plan.storage_generation.clone(),
            deleted_objects: j.completed,
            reclaimed_ciphertext_bytes: p.candidate_wire_bytes,
            backup,
            resumed,
        })
    }
}

// Explicit recovery for a completely lost *local* direct consolidation
// journal. It can authorize exactly one format-envelope change, never a
// logical publication, replacement map, unlock of another client, or DELETE.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectGateCatalogRef {
    pub catalog_id: Option<String>,
    pub catalog_manifest_sha256: Option<String>,
    pub etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectGateRepairPlan {
    pub unit_id: String,
    pub server_sha256: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub storage_etag: String,
    pub parent_storage_generation: String,
    pub parent_storage_sha256: String,
    pub catalog_head: Option<DirectGateCatalogRef>,
    pub map_pages: usize,
    pub mapped_direct_sources: usize,
    pub verified_direct_sources: usize,
    pub verified_legacy_originals: usize,
    pub absent_legacy_originals: usize,
    pub verified_revisions: usize,
    pub verified_objects: usize,
    pub verified_ciphertext_bytes: u64,
    pub history_inventory_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DirectGateRepairReport {
    pub unit_id: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub directory_format_version: u32,
    pub verified_revisions: usize,
    pub verified_objects: usize,
    pub verified_direct_sources: usize,
    pub deleted_objects: usize,
    pub already_completed: bool,
}

impl DavClient {
    fn gate_catalog_ref(&self, key: &dyn WireKey) -> Result<Option<DirectGateCatalogRef>> {
        self.get_pointer(
            crate::catalog::CATALOG_POINTER,
            key,
            crate::catalog::CATALOG_CONTEXT,
        )?
        .map(|(head, etag)| {
            strong_tag(&etag)?;
            Ok(DirectGateCatalogRef {
                catalog_id: head.plan_id,
                catalog_manifest_sha256: head.manifest_sha256,
                etag,
            })
        })
        .transpose()
    }

    /// Authenticate both storage generations, exact independent committed
    /// unit and catalog histories, every payload, original direct sources
    /// and every mapped target. No filesystem staging and no HTTP writes.
    ///
    /// allow_completed is only for an idempotent exact reviewed retry:
    /// caller must compare everything except the intentionally changed
    /// directory envelope ETag. It is not a generic gate4 repair mode.
    fn prove_direct_gate_repair(
        &self,
        unit: &str,
        key: &dyn WireKey,
        allow_completed: bool,
    ) -> Result<(DirectGateRepairPlan, u32)> {
        validate_unit(unit)?;
        let (dir, dir_tag) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            dir.format_version == 3 || (allow_completed && dir.format_version == 4),
            "gate-only repair requires incomplete gate3/root3 (or exact already-completed retry)"
        );
        let (storage, storage_tag) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let dir_id = dir
            .plan_id
            .clone()
            .context("directory logical plan missing")?;
        let dir_hash = dir
            .manifest_sha256
            .clone()
            .context("directory manifest digest missing")?;
        let storage_id = storage
            .plan_id
            .clone()
            .context("storage generation missing")?;
        let storage_hash = storage
            .manifest_sha256
            .clone()
            .context("storage digest missing")?;
        strong_tag(&dir_tag)?;
        strong_tag(&storage_tag)?;
        let catalog = self.gate_catalog_ref(key)?;
        let resolver = self.unit_resolver(unit, key)?.require_full_containers();
        let map = resolver.map.as_ref().context("storage map missing")?;
        ensure!(
            map.format_version == 3
                && map.generation == storage_id
                && resolver.map_sha256.as_deref() == Some(storage_hash.as_str()),
            "exact authenticated direct root3 required"
        );
        ensure!(
            map.based_on_directory_plan == dir_id && map.based_on_directory_sha256 == dir_hash,
            "root3 was published for a different logical directory revision"
        );
        ensure!(
            !map.direct_moves.is_empty() && !map.bundles.is_empty(),
            "root3 contains no real direct consolidation"
        );
        let parent_id = map
            .parent_generation
            .clone()
            .context("root3 missing exact predecessor")?;
        let parent_hash = map
            .parent_sha256
            .clone()
            .context("root3 missing predecessor digest")?;
        let parent = self.read_storage_map(
            unit,
            &Head {
                format_version: 1,
                plan_id: Some(parent_id.clone()),
                manifest_sha256: Some(parent_hash.clone()),
            },
            key,
        )?;
        // Only the initial transition root2 -> root3 can be completed this
        // way. No variant of gate-only repair can bless a rewritten legacy
        // map or a subsequent generation, including an arbitrary new root.
        ensure!(
            parent.format_version == 2
                && parent.bundles.is_empty()
                && parent.direct_moves.is_empty()
                && parent.containers == map.containers
                && parent.records == map.records,
            "root3 is not an exact preserved root2 plus direct copies"
        );

        let (inventory, history_count) = self.direct_inventory_with_parent_pin(
            unit,
            &dir,
            key,
            &resolver,
            Some((
                &parent.based_on_directory_plan,
                &parent.based_on_directory_sha256,
            )),
        )?;
        // Before gate4 direct reclaim is not permitted: every authentic
        // origin container (mapped or unmapped) must still exist in exact
        // whole original form. Missing legacy old copies are different:
        // root2 already allowed explicit verified legacy duplicate reclaim.
        for c in &inventory {
            self.direct_source_bytes(unit, c, key)?;
        }
        self.verify_all_bundles(unit, map)?;
        for container in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|r| r.container_id == container.id)
                .cloned()
                .collect();
            self.verify_completed_batch(
                unit,
                &CompletedBatch {
                    container: container.clone(),
                    records,
                },
                key,
            )?;
        }
        let mut legacy_present = 0usize;
        let mut legacy_absent = 0usize;
        for record in &map.records {
            match self.source_metadata(unit, &record.object)? {
                None => legacy_absent += 1,
                Some((tag, length)) => {
                    ensure!(
                        tag == record.source_etag && length == record.wire_bytes,
                        "existing legacy original validator differs"
                    );
                    let original = self.original_ciphertext(
                        unit,
                        &CompactionCandidate {
                            object: record.object.clone(),
                            source_etag: tag,
                            wire_bytes: length,
                        },
                        key,
                    )?;
                    ensure!(
                        sha(&original) == record.ciphertext_sha256,
                        "existing legacy original ciphertext differs"
                    );
                    legacy_present += 1;
                }
            }
        }
        // Reuse complete history walk, but no backup output: authenticate
        // every immutable file's full plaintext digest and exact ciphertext
        // identity remotely, including unchanged original media. The walk's
        // canonical inventory SHA is a stable reviewed proof, not a local DB.
        let history_plan = UnitReclaimPlan {
            unit_id: unit.into(),
            server_sha256: sha(self.base.as_str().as_bytes()),
            directory_plan_id: dir_id.clone(),
            directory_manifest_sha256: dir_hash.clone(),
            directory_etag: dir_tag.clone(),
            storage_generation: storage_id.clone(),
            storage_map_sha256: storage_hash.clone(),
            storage_etag: storage_tag.clone(),
            candidates: vec![],
            candidate_wire_bytes: 0,
        };
        let (proof, _) = walk_reclaim_history(
            &history_plan,
            key,
            |id, max| {
                let r = resolver
                    .get(id, max)?
                    .context("history exact object missing during gate proof")?;
                if let CompactionObjectId::Chunk { original_etag, .. } = id {
                    ensure!(
                        &r.original_etag == original_etag,
                        "history original validator differs"
                    );
                }
                Ok(r.bytes)
            },
            None,
        )?;
        ensure!(
            proof.verified_revisions == history_count,
            "history scan count changed"
        );
        ensure!(
            self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .is_some_and(|(h, t)| h == dir && t == dir_tag)
                && self
                    .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    .is_some_and(|(h, t)| h == storage && t == storage_tag)
                && self.gate_catalog_ref(key)? == catalog,
            "head/catalog changed during gate proof"
        );
        Ok((
            DirectGateRepairPlan {
                unit_id: unit.into(),
                server_sha256: history_plan.server_sha256,
                directory_plan_id: dir_id,
                directory_manifest_sha256: dir_hash,
                directory_etag: dir_tag,
                storage_generation: storage_id,
                storage_map_sha256: storage_hash,
                storage_etag: storage_tag,
                parent_storage_generation: parent_id,
                parent_storage_sha256: parent_hash,
                catalog_head: catalog,
                map_pages: map.page_count(),
                mapped_direct_sources: map.direct_moves.len(),
                verified_direct_sources: inventory.len(),
                verified_legacy_originals: legacy_present,
                absent_legacy_originals: legacy_absent,
                verified_revisions: proof.verified_revisions,
                verified_objects: proof.verified_objects,
                verified_ciphertext_bytes: proof.verified_ciphertext_bytes,
                history_inventory_sha256: proof.inventory_sha256,
            },
            dir.format_version,
        ))
    }

    pub fn plan_direct_gate_repair(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<DirectGateRepairPlan> {
        self.ensure_wire_key(key)?;
        self.prove_direct_gate_repair(unit, key, false)
            .map(|(p, _)| p)
    }

    /// Explicitly finish a lost-journal root3 -> gate4 transition. The
    /// administrator attests all old/out-of-protocol readers/writers were
    /// independently isolated. Reprove exact reviewed roots under a fresh
    /// exclusive directory lock; refresh lease, CAS only DIRHEAD envelope.
    pub fn execute_direct_gate_repair(
        &self,
        p: &DirectGateRepairPlan,
        key: &dyn WireKey,
        old_clients_isolated: bool,
    ) -> Result<DirectGateRepairReport> {
        self.ensure_wire_key(key)?;
        ensure!(
            old_clients_isolated,
            "explicit old-client isolation attestation required"
        );
        validate_unit(&p.unit_id)?;
        ensure!(
            p.server_sha256 == sha(self.base.as_str().as_bytes()),
            "gate repair server differs"
        );
        validate_plan(&p.directory_plan_id)?;
        validate_sha(&p.directory_manifest_sha256)?;
        validate_plan(&p.storage_generation)?;
        validate_sha(&p.storage_map_sha256)?;
        validate_plan(&p.parent_storage_generation)?;
        validate_sha(&p.parent_storage_sha256)?;
        validate_sha(&p.history_inventory_sha256)?;
        strong_tag(&p.directory_etag)?;
        strong_tag(&p.storage_etag)?;
        let unit = p.unit_id.as_str();
        // Cheap exact pointer preflight before the disposable capabilities
        // probe or acquiring a real lock. No write on an unrelated revision.
        let check = |allow_completed: bool| -> Result<(Head, String)> {
            let (h, t) = self
                .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .context("directory HEAD missing")?;
            let (s, st) = self
                .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .context("storage HEAD missing")?;
            ensure!(
                h.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                    && h.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str())
                    && ((h.format_version == 3 && t == p.directory_etag)
                        || (allow_completed && h.format_version == 4 && t != p.directory_etag))
                    && s.plan_id.as_deref() == Some(p.storage_generation.as_str())
                    && s.manifest_sha256.as_deref() == Some(p.storage_map_sha256.as_str())
                    && st == p.storage_etag
                    && self.gate_catalog_ref(key)? == p.catalog_head,
                "gate repair approval stale: directory/storage/catalog changed"
            );
            Ok((h, t))
        };
        let (initial, _) = check(true)?;
        if initial.format_version != 4 {
            self.probe_webdav_write_capabilities()?;
        }
        let path = ["units", unit, DIR_HEAD];
        let token = self.lock_pointer(&path)?;
        let result = (|| -> Result<DirectGateRepairReport> {
            check(true)?;
            let (mut proved, version) = self.prove_direct_gate_repair(unit, key, true)?;
            let already_completed = version == 4;
            if already_completed {
                // Exact logical root still current, only reviewed old ETag
                // was replaced by the authorized gate envelope. Never accept
                // an unrelated map/revision or changed proof as an ACK.
                ensure!(
                    proved.directory_etag != p.directory_etag,
                    "gate changed without new strong ETag"
                );
                proved.directory_etag = p.directory_etag.clone();
            }
            ensure!(proved == *p, "reviewed gate-only proof changed");
            let (current, current_tag) = check(true)?;
            if !already_completed {
                ensure!(
                    current.format_version == 3,
                    "directory gate advanced during repair; review again"
                );
                let started = std::time::Instant::now();
                self.refresh_reclaim_lock(&path, &token)?;
                let (again, tag) = check(false)?;
                ensure!(
                    again == current
                        && tag == current_tag
                        && started.elapsed() < Duration::from_secs(20),
                    "gate repair lease/pointers changed before CAS"
                );
                let gate = Head {
                    format_version: 4,
                    plan_id: current.plan_id.clone(),
                    manifest_sha256: current.manifest_sha256.clone(),
                };
                let encoded = seal(key, &aad(unit, DIR_CONTEXT), &serde_json::to_vec(&gate)?)?;
                let response = self
                    .request(Method::PUT, &path)?
                    .header(IF_MATCH, tag.as_str())
                    .header("If", format!("({token})"))
                    .body(encoded)
                    .send();
                if let Ok(ref r) = response {
                    ensure!(
                        r.status().is_success(),
                        "gate-only CAS refused {}",
                        r.status()
                    );
                }
                let (confirmed, _) = check(true)?;
                ensure!(
                    confirmed == gate,
                    "gate-only publication unconfirmed; retry exact reviewed plan"
                );
            }
            let (final_head, final_tag) = check(true)?;
            ensure!(final_head.format_version == 4, "gate repair not confirmed");
            Ok(DirectGateRepairReport {
                unit_id: unit.into(),
                directory_plan_id: p.directory_plan_id.clone(),
                directory_manifest_sha256: p.directory_manifest_sha256.clone(),
                directory_etag: final_tag,
                storage_generation: p.storage_generation.clone(),
                storage_map_sha256: p.storage_map_sha256.clone(),
                directory_format_version: 4,
                verified_revisions: p.verified_revisions,
                verified_objects: p.verified_objects,
                verified_direct_sources: p.verified_direct_sources,
                deleted_objects: 0,
                already_completed,
            })
        })();
        let release = self.unlock_pointer(&path, &token);
        let report = result?;
        release?;
        Ok(report)
    }
}

// One reviewed copy-only transaction for both classes of source objects on
// an already gated root3/gate4 unit. No gate migration, no source deletion.
// Both target classes retain their independent authenticated namespaces;
// only the immutable root/page publication is combined.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CombinedMaintenancePlan {
    pub unit_id: String,
    pub direct: DirectConsolidationPlan,
    pub legacy: UnitCompactionPlan,
    pub catalog_head: Option<DirectGateCatalogRef>,
    pub estimated_new_pages: usize,
    pub estimated_copy_files: usize,
    pub estimated_reclaimable_files: usize,
    pub estimated_net_files_after_separate_reclaims: i64,
    /// One intermediate root plus pages avoided if the same two target
    /// classes were first published as direct-only, then legacy-only.
    /// This prediction may change after an actual 413 split.
    pub estimated_fixed_files_avoided_vs_two_publications: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CombinedMaintenanceReport {
    pub unit_id: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub directory_format_version: u32,
    pub storage_map_format_version: u32,
    pub map_pages: usize,
    pub relocated_direct_sources: usize,
    pub relocated_legacy_objects: usize,
    pub new_bundles: usize,
    pub new_legacy_containers: usize,
    pub duplicated_ciphertext_bytes: u64,
    pub map_ciphertext_bytes: u64,
    pub copy_files: usize,
    pub projected_reclaimable_files: usize,
    pub projected_net_files_after_separate_reclaims: i64,
    pub projected_fixed_files_avoided_vs_two_publications: usize,
    pub total_mapped_direct_sources: usize,
    pub total_mapped_legacy_objects: usize,
    pub deleted_objects: usize,
    pub resumed: bool,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CombinedJournal {
    approved: CombinedMaintenancePlan,
    direct: DirectJournal,
    legacy: CompactionJournal,
}
fn combined_aad(p: &CombinedMaintenancePlan) -> Result<String> {
    Ok(aad(
        &p.unit_id,
        &format!("COMBINED-MAINTENANCE-V1/{}", sha(&serde_json::to_vec(p)?)),
    ))
}
fn validate_combined_plan(p: &CombinedMaintenancePlan) -> Result<()> {
    validate_direct_plan(&p.direct)?;
    let d = &p.direct;
    let l = &p.legacy;
    ensure!(
        p.unit_id == d.unit_id
            && p.unit_id == l.unit_id
            && l.paged_map
            && d.directory_plan_id == l.directory_plan_id
            && d.directory_manifest_sha256 == l.directory_manifest_sha256
            && d.directory_etag == l.directory_etag
            && l.storage_generation.as_deref() == Some(d.storage_generation.as_str())
            && l.storage_map_sha256.as_deref() == Some(d.storage_map_sha256.as_str())
            && l.target_container_bytes == d.target_container_bytes
            && l.historical_manifests == d.historical_manifests,
        "combined classes must share exact directory/storage baseline"
    );
    ensure!(
        l.candidates.len() <= MAX_RECORDS,
        "legacy combined plan exceeds bound"
    );
    let mut ids = BTreeSet::new();
    let mut bytes = 0u64;
    for c in &l.candidates {
        c.object.validate()?;
        strong_tag(&c.source_etag)?;
        ensure!(
            c.object.direct_record().is_none()
                && ids.insert(&c.object)
                && c.wire_bytes >= ENVELOPE_OVERHEAD as u64
                && c.wire_bytes <= l.target_container_bytes as u64,
            "invalid/duplicate legacy combined candidate"
        );
        bytes = bytes
            .checked_add(c.wire_bytes)
            .context("combined legacy size overflow")?;
    }
    ensure!(
        bytes == l.candidate_wire_bytes
            && group_candidates(&l.candidates, l.target_container_bytes).len()
                == l.estimated_new_containers,
        "combined legacy inventory changed"
    );
    let projected = d.candidates.len() + l.candidates.len();
    ensure!(
        p.estimated_reclaimable_files == projected
            && p.estimated_copy_files
                == d.estimated_bundles + l.estimated_new_containers + p.estimated_new_pages + 1
            && p.estimated_net_files_after_separate_reclaims
                == p.estimated_copy_files as i64 - projected as i64,
        "combined estimates inconsistent"
    );
    Ok(())
}
fn validate_combined_journal(
    j: &CombinedJournal,
    p: &CombinedMaintenancePlan,
    server: &str,
) -> Result<()> {
    ensure!(
        j.approved == *p
            && j.direct.generation == j.legacy.candidate_generation
            && j.legacy.storage_baseline_etag.as_deref() == Some(p.direct.storage_etag.as_str()),
        "combined journal baseline differs"
    );
    validate_direct_journal(&j.direct, &p.direct)?;
    validate_journal(&j.legacy, &p.legacy, server)?;
    let mut ids = BTreeSet::new();
    for b in j.direct.batches.iter().chain(j.legacy.batches.iter()) {
        ensure!(ids.insert(&b.id), "combined target UUID collision");
    }
    Ok(())
}
impl DavClient {
    /// Capture one complete exact gate4/root3 snapshot and compare the two
    /// independently authenticated candidate inventories against it.
    pub fn plan_combined_maintenance(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_container_bytes: usize,
    ) -> Result<CombinedMaintenancePlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let (dir, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            matches!(dir.format_version, 4 | 5),
            "combined maintenance requires an already complete gate4/root3; no format migration"
        );
        let (storage, st) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let catalog_head = self.gate_catalog_ref(key)?;
        let map = self.read_storage_map(unit, &storage, key)?;
        ensure!(
            matches!(map.format_version, 3 | 4) && dir.format_version == map.format_version + 1,
            "combined maintenance requires current root3"
        );
        let direct = self.plan_direct_container_consolidation(unit, key, target_container_bytes)?;
        let legacy = self.plan_unit_compaction(unit, key, target_container_bytes)?;
        ensure!(
            dir.plan_id.as_deref() == Some(direct.directory_plan_id.as_str())
                && dir.manifest_sha256.as_deref()
                    == Some(direct.directory_manifest_sha256.as_str())
                && dt == direct.directory_etag
                && storage.plan_id.as_deref() == Some(direct.storage_generation.as_str())
                && storage.manifest_sha256.as_deref() == Some(direct.storage_map_sha256.as_str())
                && st == direct.storage_etag,
            "combined baseline changed while inventorying"
        );
        ensure!(
            self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .is_some_and(|(h, t)| h == dir && t == dt)
                && self
                    .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    .is_some_and(|(h, t)| h == storage && t == st)
                && self.gate_catalog_ref(key)? == catalog_head,
            "combined preview baseline changed"
        );
        ensure!(
            map.records.len() + legacy.candidates.len() <= MAX_RECORDS
                && map.containers.len() + legacy.estimated_new_containers <= MAX_RECORDS
                && map.direct_moves.len() + direct.candidates.len() <= MAX_RECORDS
                && map.bundles.len() + direct.estimated_bundles <= MAX_RECORDS,
            "combined map exceeds bounded count"
        );
        let direct_pages = (map.bundles.len() + direct.estimated_bundles).div_ceil(256)
            + (map.direct_moves.len() + direct.candidates.len()).div_ceil(256);
        let estimated_new_pages = direct_pages
            + (map.records.len() + legacy.candidates.len()).div_ceil(256)
            + (map.containers.len() + legacy.estimated_new_containers).div_ceil(256);
        let estimated_fixed_files_avoided_vs_two_publications =
            1 + direct_pages + map.records.len().div_ceil(256) + map.containers.len().div_ceil(256);
        let estimated_copy_files =
            1 + estimated_new_pages + direct.estimated_bundles + legacy.estimated_new_containers;
        let estimated_reclaimable_files = direct.candidates.len() + legacy.candidates.len();
        let p = CombinedMaintenancePlan {
            unit_id: unit.into(),
            direct,
            legacy,
            catalog_head,
            estimated_new_pages,
            estimated_copy_files,
            estimated_reclaimable_files,
            estimated_net_files_after_separate_reclaims: estimated_copy_files as i64
                - estimated_reclaimable_files as i64,
            estimated_fixed_files_avoided_vs_two_publications,
        };
        validate_combined_plan(&p)?;
        Ok(p)
    }

    /// One copy-only publication; never writes DIRHEAD, deletes originals,
    /// or turns a successful copy into approved reclamation.
    pub fn execute_combined_maintenance(
        &self,
        p: &CombinedMaintenancePlan,
        key: &dyn WireKey,
        journal: &Path,
    ) -> Result<CombinedMaintenanceReport> {
        self.ensure_wire_key(key)?;
        validate_combined_plan(p)?;
        ensure!(
            !p.direct.candidates.is_empty() && !p.legacy.candidates.is_empty(),
            "both classes must be nonempty; use a single-class plan instead"
        );
        ensure!(
            p.direct.server_sha256 == sha(self.base.as_str().as_bytes()),
            "wrong combined server"
        );
        let unit = p.unit_id.as_str();
        let _local_lock = lock_local_journal(journal)?;
        let associated = combined_aad(p)?;
        let resumed = journal.exists();
        let mut j = if resumed {
            serde_json::from_slice::<CombinedJournal>(&unseal(
                key,
                &associated,
                &read_regular(journal, MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
            )?)?
        } else {
            ensure!(
                self.plan_combined_maintenance(unit, key, p.direct.target_container_bytes)? == *p,
                "combined approved preview stale"
            );
            let generation = Uuid::new_v4().to_string();
            let make_batches = |groups: Vec<Vec<usize>>| {
                groups
                    .into_iter()
                    .map(|indices| Batch {
                        id: Uuid::new_v4().to_string(),
                        indices,
                    })
                    .collect()
            };
            let j = CombinedJournal {
                approved: p.clone(),
                direct: DirectJournal {
                    approved: p.direct.clone(),
                    generation: generation.clone(),
                    batches: make_batches(direct_groups(
                        &p.direct.candidates,
                        p.direct.target_container_bytes,
                    )),
                    completed: vec![],
                },
                legacy: CompactionJournal {
                    format_version: 1,
                    server: self.base.to_string(),
                    approved: p.legacy.clone(),
                    candidate_generation: generation,
                    storage_baseline_etag: Some(p.direct.storage_etag.clone()),
                    batches: make_batches(group_candidates(
                        &p.legacy.candidates,
                        p.legacy.target_container_bytes,
                    )),
                    completed: vec![],
                },
            };
            save_direct_state(journal, key, &associated, &j)?;
            j
        };
        validate_combined_journal(&j, p, self.base.as_str())?;
        let exact_dir = |h: &Head, t: &str| {
            matches!(h.format_version, 4 | 5)
                && h.plan_id.as_deref() == Some(p.direct.directory_plan_id.as_str())
                && h.manifest_sha256.as_deref() == Some(p.direct.directory_manifest_sha256.as_str())
                && t == p.direct.directory_etag
        };
        let exact_storage = |h: &Head, t: &str| {
            h.plan_id.as_deref() == Some(p.direct.storage_generation.as_str())
                && h.manifest_sha256.as_deref() == Some(p.direct.storage_map_sha256.as_str())
                && t == p.direct.storage_etag
        };
        let (dir, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        ensure!(
            exact_dir(&dir, &dt) && self.gate_catalog_ref(key)? == p.catalog_head,
            "combined directory/catalog approval stale"
        );
        let (storage, st) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let published = storage.plan_id.as_deref() == Some(j.direct.generation.as_str());
        if !published {
            ensure!(
                exact_storage(&storage, &st),
                "combined storage approval stale"
            );
        }
        let resolver = self.unit_resolver(unit, key)?;
        let map = resolver.map.as_ref().context("combined map missing")?;
        ensure!(
            matches!(map.format_version, 3 | 4)
                && storage.plan_id.as_deref() == Some(map.generation.as_str())
                && storage.manifest_sha256 == resolver.map_sha256,
            "combined current authenticated root3 changed"
        );
        let (inventory, _) = self.direct_inventory(unit, &dir, key, &resolver)?;
        for c in &p.direct.candidates {
            ensure!(
                inventory
                    .binary_search_by(|v| v.source.id.cmp(&c.source.id))
                    .ok()
                    .is_some_and(|i| inventory[i] == *c),
                "combined direct origin proof changed"
            );
        }
        self.prepare_storage(unit)?;
        self.mkcol(&["units", unit, "storage", "v4"])?;
        self.mkcol(&["units", unit, "storage", "v4", "direct-bundles"])?;
        for (n, done) in j.direct.completed.iter().enumerate() {
            self.verify_completed_bundle(&p.direct, &j.direct.batches[n], done, key)?;
        }
        for done in &j.legacy.completed {
            self.verify_completed_batch(unit, done, key)?;
        }
        if published {
            ensure!(
                j.direct.completed.len() == j.direct.batches.len()
                    && j.legacy.completed.len() == j.legacy.batches.len(),
                "published combined candidate incomplete"
            );
        }
        // Independent targets, exact durable IDs; a 413 in either class
        // may split only that class's record/source boundaries.
        while j.direct.completed.len() < j.direct.batches.len() {
            let i = j.direct.completed.len();
            let b = j.direct.batches[i].clone();
            match self.upload_bundle_batch(&p.direct, &b, key) {
                Ok(done) => j.direct.completed.push(done),
                Err(PartFailure::TooLarge) if b.indices.len() > 1 => {
                    let mid = b.indices.len() / 2;
                    j.direct.batches.splice(
                        i..i + 1,
                        [
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: b.indices[..mid].to_vec(),
                            },
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: b.indices[mid..].to_vec(),
                            },
                        ],
                    );
                }
                Err(PartFailure::TooLarge) => {
                    bail!("413 indivisible direct source; originals retained")
                }
                Err(PartFailure::Collision) => bail!("combined immutable bundle collision"),
                Err(PartFailure::Other(e)) => return Err(e),
            }
            save_direct_state(journal, key, &associated, &j)?;
        }
        while j.legacy.completed.len() < j.legacy.batches.len() {
            let i = j.legacy.completed.len();
            let b = j.legacy.batches[i].clone();
            match self.upload_compaction_batch(&j.legacy, &b, key) {
                Ok(done) => {
                    self.verify_completed_batch(unit, &done, key)?;
                    j.legacy.completed.push(done);
                }
                Err(PartFailure::TooLarge) if b.indices.len() > 1 => {
                    let mid = b.indices.len() / 2;
                    j.legacy.batches.splice(
                        i..i + 1,
                        [
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: b.indices[..mid].to_vec(),
                            },
                            Batch {
                                id: Uuid::new_v4().to_string(),
                                indices: b.indices[mid..].to_vec(),
                            },
                        ],
                    );
                }
                Err(PartFailure::TooLarge) => {
                    bail!("413 indivisible legacy source; originals retained")
                }
                Err(PartFailure::Collision) => bail!("combined immutable legacy collision"),
                Err(PartFailure::Other(e)) => return Err(e),
            }
            save_direct_state(journal, key, &associated, &j)?;
        }
        validate_combined_journal(&j, p, self.base.as_str())?;
        // Legacy helper preserves the complete exact prior root3, including
        // all prior direct moves. Append only verified new direct mappings.
        let mut map = self.build_map(&j.legacy, key)?;
        ensure!(
            matches!(map.format_version, 3 | 4) && map.generation == j.direct.generation,
            "combined map would downgrade/diverge"
        );
        let old_bundle_count = map.bundles.len();
        let old_move_count = map.direct_moves.len();
        let old_legacy_containers = map.containers.len() - j.legacy.completed.len();
        let old_legacy_records = map.records.len() - p.legacy.candidates.len();
        for done in &j.direct.completed {
            map.bundles.push(done.bundle.clone());
            map.direct_moves.extend(done.moves.clone());
        }
        map.bundles.sort_by(|a, b| a.id.cmp(&b.id));
        map.direct_moves
            .sort_by(|a, b| a.source.id.cmp(&b.source.id));
        map.validate(unit, &map.generation)?;
        self.verify_all_bundles(unit, &map)?;
        for container in &map.containers {
            let records = map
                .records
                .iter()
                .filter(|r| r.container_id == container.id)
                .cloned()
                .collect();
            self.verify_completed_batch(
                unit,
                &CompletedBatch {
                    container: container.clone(),
                    records,
                },
                key,
            )?;
        }
        let (plain, pages) = encode_paged_map(&map)?;
        let next = Head {
            format_version: 1,
            plan_id: Some(map.generation.clone()),
            manifest_sha256: Some(sha(&plain)),
        };
        if published {
            ensure!(
                storage == next && self.read_storage_map(unit, &storage, key)? == map,
                "published combined map differs from exact journal"
            );
        } else {
            self.mkcol(&["units", unit, "storage", "v3", "pages"])?;
            self.mkcol(&["units", unit, "storage", "v3", "pages", &map.generation])?;
            for (i, body) in pages.iter().enumerate() {
                let name = format!("{i:08}.enc");
                self.put_immutable(
                    &page_path(unit, &map.generation, &name),
                    &page_aad(unit, &map.generation, i),
                    body,
                    key,
                )
                .map_err(|_| anyhow!("combined immutable page PUT failed; originals retained"))?;
            }
            self.put_immutable(
                &map_path(unit, &map.generation),
                &map_aad(unit, &map.generation),
                &plain,
                key,
            )
            .map_err(|_| anyhow!("combined immutable root PUT failed; originals retained"))?;
            ensure!(
                self.read_storage_map(unit, &next, key)? == map,
                "combined map readback differs"
            );
        }
        // Only one publication. Already gate4, so DIRHEAD remains EXACTLY
        // untouched. Holding the same directory lock protects the baseline
        // and nesting STORAGEHEAD lock follows existing protocol order.
        let dir_path = ["units", unit, DIR_HEAD];
        let token = self.lock_pointer(&dir_path)?;
        let result = (|| -> Result<()> {
            let (h, dt) = self
                .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .context("directory HEAD missing")?;
            ensure!(
                exact_dir(&h, &dt) && self.gate_catalog_ref(key)? == p.catalog_head,
                "combined directory/catalog changed before publication"
            );
            let (s, st) = self
                .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .context("storage HEAD missing")?;
            if s != next {
                ensure!(
                    exact_storage(&s, &st),
                    "combined storage baseline changed before CAS"
                );
                let started = std::time::Instant::now();
                self.refresh_reclaim_lock(&dir_path, &token)?;
                let (again, dt2) = self
                    .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                    .context("directory HEAD missing")?;
                let (same, st2) = self
                    .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    .context("storage HEAD missing")?;
                ensure!(
                    exact_dir(&again, &dt2)
                        && exact_storage(&same, &st2)
                        && self.gate_catalog_ref(key)? == p.catalog_head
                        && started.elapsed() < Duration::from_secs(20),
                    "combined approval/lease changed immediately before CAS"
                );
                self.publish_at(unit, &st2, &next, key, STORAGE_HEAD, STORAGE_CONTEXT)?;
            }
            ensure!(
                self.get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    .is_some_and(|(h, _)| h == next)
                    && self
                        .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                        .is_some_and(|(h, t)| exact_dir(&h, &t))
                    && self.gate_catalog_ref(key)? == p.catalog_head,
                "combined publication unconfirmed/heads advanced"
            );
            Ok(())
        })();
        let release = self.unlock_pointer(&dir_path, &token);
        result?;
        release?;
        let map_ciphertext_bytes = std::iter::once(plain.len())
            .chain(pages.iter().map(Vec::len))
            .map(|l| (l + ENVELOPE_OVERHEAD) as u64)
            .sum();
        let copy_files = 1 + pages.len() + j.direct.completed.len() + j.legacy.completed.len();
        let projected_reclaimable_files = p.direct.candidates.len() + p.legacy.candidates.len();
        let projected_fixed_files_avoided_vs_two_publications = 1
            + (old_bundle_count + j.direct.completed.len()).div_ceil(256)
            + (old_move_count + p.direct.candidates.len()).div_ceil(256)
            + old_legacy_containers.div_ceil(256)
            + old_legacy_records.div_ceil(256);
        Ok(CombinedMaintenanceReport {
            unit_id: unit.into(),
            directory_plan_id: p.direct.directory_plan_id.clone(),
            directory_manifest_sha256: p.direct.directory_manifest_sha256.clone(),
            directory_etag: p.direct.directory_etag.clone(),
            storage_generation: map.generation.clone(),
            storage_map_sha256: next.manifest_sha256.unwrap(),
            directory_format_version: map.format_version + 1,
            storage_map_format_version: map.format_version,
            map_pages: pages.len(),
            relocated_direct_sources: p.direct.candidates.len(),
            relocated_legacy_objects: p.legacy.candidates.len(),
            new_bundles: j.direct.completed.len(),
            new_legacy_containers: j.legacy.completed.len(),
            duplicated_ciphertext_bytes: p.direct.candidate_wire_bytes
                + p.legacy.candidate_wire_bytes,
            map_ciphertext_bytes,
            copy_files,
            projected_reclaimable_files,
            projected_net_files_after_separate_reclaims: copy_files as i64
                - projected_reclaimable_files as i64,
            projected_fixed_files_avoided_vs_two_publications,
            total_mapped_direct_sources: map.direct_moves.len(),
            total_mapped_legacy_objects: map.records.len(),
            deleted_objects: 0,
            resumed,
        })
    }
}

#[path = "retention.rs"]
mod retention;
pub use retention::{
    read_ancestry_reclaim_backup_plan, restore_ancestry_reclaim_backup,
    verify_ancestry_reclaim_backup, AncestryArchivePack, AncestryArchivePlan,
    AncestryArchiveReport, AncestryArchiveSource, AncestryObjectKey, AncestryReclaimBackup,
    AncestryReclaimPlan, AncestryReclaimReport, CompactabilityReview, LiveAncestryActivationPlan,
    LiveAncestryActivationReport, LiveAncestryRetention, RetentionCatalogPin, RetentionGeneration,
    RetentionPage, RetentionTarget, UnitCompactability, UnitRetentionProof,
    DEFAULT_ANCESTRY_ARCHIVE_BYTES,
};
