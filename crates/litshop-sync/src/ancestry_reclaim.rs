//! Exact old ancestry ORIGINAL duplicate reclaim, gate5 only.
//! Unlike legacy/direct target maintenance, never selects any current map,
//! archive object, target, payload, history object, or unknown listing item.
use super::*;
const RECLAIM_FORMAT: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AncestryReclaimPlan {
    pub format_version: u32,
    pub review_id: String,
    pub baseline: UnitRetentionProof,
    pub candidates: Vec<AncestryArchiveSource>,
    pub candidate_ciphertext_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AncestryReclaimBackup {
    pub backup_format_version: u32,
    pub review_id: String,
    pub unit_id: String,
    pub plan_sha256: String,
    pub logical_backup: UnitReclaimBackup,
    pub verified_map_generations: usize,
    pub verified_map_objects: usize,
    pub verified_catalog_generations: usize,
    pub verified_archive_sources: usize,
    pub verified_archive_packs: usize,
    pub verified_targets: usize,
    pub physical_evidence_files: usize,
    pub physical_evidence_ciphertext_bytes: u64,
    pub physical_evidence_inventory_sha256: String,
    pub candidate_ciphertext_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AncestryReclaimReport {
    pub unit_id: String,
    pub review_id: String,
    pub storage_generation: String,
    pub deleted_objects: usize,
    pub reclaimed_ciphertext_bytes: u64,
    pub retained_ledger_files: usize,
    pub retained_ledger_ciphertext_bytes: u64,
    pub backup: AncestryReclaimBackup,
    pub resumed: bool,
    pub recovered_missing_local_journal: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct AncestryReclaimLedger {
    version: u32,
    review_id: String,
    plan_sha256: String,
    backup_sha256: String,
    completed: usize,
    pending: bool,
}
fn plan_digest(p: &AncestryReclaimPlan) -> Result<String> {
    Ok(sha(&serde_json::to_vec(p)?))
}
fn backup_digest(b: &AncestryReclaimBackup) -> Result<String> {
    Ok(sha(&serde_json::to_vec(b)?))
}
fn sealed_plan_aad(unit: &str) -> String {
    aad(unit, "ANCESTRY-RECLAIM-BACKUP-PLAN-V1")
}
fn receipt_aad(p: &AncestryReclaimPlan) -> Result<String> {
    Ok(aad(
        &p.baseline.unit_id,
        &format!("ANCESTRY-RECLAIM-BACKUP-RECEIPT-V1/{}", plan_digest(p)?),
    ))
}
fn progress_aad(p: &AncestryReclaimPlan) -> Result<String> {
    Ok(aad(
        &p.baseline.unit_id,
        &format!(
            "ANCESTRY-RECLAIM-PROGRESS-V1/{}/{}",
            p.review_id,
            plan_digest(p)?
        ),
    ))
}
fn live_link(p: &AncestryReclaimPlan) -> Result<&LiveAncestryArchiveRef> {
    Ok(&p
        .baseline
        .live_archive
        .as_ref()
        .context("review lacks live archive proof")?
        .archive)
}
fn ledger_path<'a>(p: &'a AncestryReclaimPlan) -> Result<[&'a str; 6]> {
    Ok([
        "units",
        &p.baseline.unit_id,
        "storage",
        "ancestry-reclaim",
        "v1",
        &live_link(p)?.archive_id,
    ])
}
fn validate_review(p: &AncestryReclaimPlan) -> Result<()> {
    ensure!(
        p.format_version == RECLAIM_FORMAT,
        "unsupported ancestry reclaim review"
    );
    validate_plan(&p.review_id)?;
    validate_unit(&p.baseline.unit_id)?;
    live_link(p)?.validate()?;
    let live = p.baseline.live_archive.as_ref().unwrap();
    ensure!(
        p.baseline.directory_format_version == 5
            && p.baseline
                .generations
                .first()
                .is_some_and(|g| g.format_version == 4
                    && g.generation == p.baseline.storage_generation
                    && g.plaintext_sha256 == p.baseline.storage_map_sha256),
        "ancestry reclaim requires complete gate5/root4"
    );
    ensure!(
        p.baseline.proven_reclaimable_target_files == 0 && p.baseline.deleted_objects == 0,
        "invalid retained target proof"
    );
    ensure!(
        !p.candidates.is_empty()
            && p.candidates.len() <= ARCHIVE_MAX_OBJECTS
            && live.exact_originals_missing == 0
            && live.exact_originals_present == p.candidates.len()
            && live.archived_source_objects == p.candidates.len(),
        "fresh review requires every exact archive original present"
    );
    ensure!(
        p.baseline.generations.len() <= MAX_HISTORY,
        "review history exceeds bound"
    );
    let mut seen = BTreeSet::new();
    let mut sum = 0u64;
    for src in &p.candidates {
        validate_plan(&src.object.generation)?;
        validate_sha(&src.plaintext_sha256)?;
        validate_sha(&src.ciphertext_sha256)?;
        strong_tag(&src.source_etag)?;
        ensure!(
            seen.insert(src.object.clone()),
            "duplicate archived original reviewed"
        );
        ensure!(
            src.ciphertext_bytes >= ENVELOPE_OVERHEAD as u64
                && src.ciphertext_bytes <= MAX_MAP_BYTES as u64 + ENVELOPE_OVERHEAD as u64,
            "invalid reviewed archived original length"
        );
        sum = sum
            .checked_add(src.ciphertext_bytes)
            .context("candidate size overflow")?;
    }
    ensure!(
        sum == p.candidate_ciphertext_bytes && sum == live.archived_source_ciphertext_bytes,
        "reviewed old source bytes differ"
    );
    validate_reclaim_plan(&logical_plan(p))?;
    ensure!(
        serde_json::to_vec(p)?.len() <= MAX_JOURNAL_BYTES,
        "ancestry review exceeds bound"
    );
    Ok(())
}
fn logical_plan(p: &AncestryReclaimPlan) -> UnitReclaimPlan {
    let b = &p.baseline;
    UnitReclaimPlan {
        unit_id: b.unit_id.clone(),
        server_sha256: b.server_sha256.clone(),
        directory_plan_id: b.directory_plan_id.clone(),
        directory_manifest_sha256: b.directory_manifest_sha256.clone(),
        directory_etag: b.directory_etag.clone(),
        storage_generation: b.storage_generation.clone(),
        storage_map_sha256: b.storage_map_sha256.clone(),
        storage_etag: b.storage_etag.clone(),
        candidate_wire_bytes: 0,
        candidates: Vec::new(),
    }
}
fn map_backup_name(g: &str, page: Option<usize>) -> Result<String> {
    Ok(format!(
        "maps/{}.enc",
        sha(&serde_json::to_vec(&AncestryObjectKey {
            generation: g.into(),
            page
        })?)
    ))
}
fn target_backup_name(kind: &str, id: &str) -> Result<String> {
    validate_plan(id)?;
    ensure!(
        matches!(kind, "legacy_container" | "direct_bundle"),
        "unknown backup target kind"
    );
    Ok(format!("targets/{kind}-{id}.enc"))
}
fn pack_backup_name(p: &AncestryArchivePack) -> String {
    format!("archive/{}", pack_name(p.first_source, p.end_source))
}
fn cat_backup_name(id: &str) -> Result<String> {
    validate_plan(id)?;
    Ok(format!("catalog/{id}.enc"))
}
fn write_backup_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    valid_relative(name)?;
    persist_reclaim_bytes(&dir.join(name), bytes, false)
}
struct PhysicalInventory<'a> {
    dir: &'a Path,
    objects: BTreeMap<String, (u64, String)>,
}
impl<'a> PhysicalInventory<'a> {
    fn read(&mut self, name: &str, max: usize) -> Result<Vec<u8>> {
        valid_relative(name)?;
        let b = read_regular(&self.dir.join(name), max)?;
        let desc = (b.len() as u64, sha(&b));
        if let Some(old) = self.objects.insert(name.into(), desc.clone()) {
            ensure!(
                old == desc,
                "backup physical evidence changed during verification"
            );
        }
        ensure!(
            self.objects.len() <= MAX_RECORDS * 20,
            "physical backup evidence inventory exceeds bound"
        );
        Ok(b)
    }
}
fn check_backup_head(bytes: &[u8], key: &dyn WireKey, aad: &str, expected: &Head) -> Result<()> {
    let h: Head = serde_json::from_slice(&unseal(key, aad, bytes)?)?;
    h.validate()?;
    ensure!(&h == expected, "backup exact authenticated HEAD differs");
    Ok(())
}
fn expected_dir(p: &AncestryReclaimPlan) -> Head {
    Head {
        format_version: 5,
        plan_id: Some(p.baseline.directory_plan_id.clone()),
        manifest_sha256: Some(p.baseline.directory_manifest_sha256.clone()),
    }
}
fn expected_storage(p: &AncestryReclaimPlan) -> Head {
    Head {
        format_version: 1,
        plan_id: Some(p.baseline.storage_generation.clone()),
        manifest_sha256: Some(p.baseline.storage_map_sha256.clone()),
    }
}
fn expected_catalog(c: &DirectGateCatalogRef) -> Head {
    Head {
        format_version: 1,
        plan_id: c.catalog_id.clone(),
        manifest_sha256: c.catalog_manifest_sha256.clone(),
    }
}

#[derive(Default)]
struct OfflineHistory {
    refs: BTreeMap<String, (String, String, Option<UnitTransportDescriptor>)>,
    ids: BTreeSet<CompactionObjectId>,
    origins: BTreeMap<String, OriginInventory>,
}
impl OfflineHistory {
    fn add_manifest(
        &mut self,
        id: &CompactionObjectId,
        unit: &str,
        key: &dyn WireKey,
        wire: &[u8],
    ) -> Result<()> {
        let CompactionObjectId::Manifest {
            plan_id,
            manifest_sha256,
        } = id
        else {
            return Ok(());
        };
        let plain = unseal(key, &revision_aad(unit, plan_id), wire)?;
        ensure!(
            sha(&plain) == *manifest_sha256,
            "backup manifest digest differs"
        );
        let m: DirectoryManifest = serde_json::from_slice(&plain)?;
        validate_manifest(&m, unit, plan_id)?;
        ensure!(
            self.refs
                .insert(
                    plan_id.clone(),
                    (
                        manifest_sha256.clone(),
                        m.tree_sha256.clone(),
                        m.transport.clone()
                    )
                )
                .is_none(),
            "duplicate backup manifest"
        );
        self.ids.insert(id.clone());
        let mut origin_slots = BTreeSet::new();
        for f in &m.files {
            for c in &f.chunks {
                let logical = CompactionObjectId::chunk(f, c);
                self.ids.insert(logical.clone());
                ensure!(
                    self.ids.len() <= MAX_RECORDS * 20,
                    "offline logical inventory bound"
                );
                if let Some((_, desc)) = logical.direct_record() {
                    let entry = self
                        .origins
                        .entry(desc.id.clone())
                        .or_insert(OriginInventory {
                            descriptor: desc.clone(),
                            referenced: BTreeSet::new(),
                            origin: None,
                        });
                    ensure!(
                        entry.descriptor == desc,
                        "offline direct source descriptor conflicts"
                    );
                    entry.referenced.insert(logical.clone());
                    if desc.id == *plan_id {
                        origin_slots.insert(logical);
                    }
                }
            }
        }
        if !origin_slots.is_empty() {
            let entry = self
                .origins
                .get_mut(plan_id)
                .context("offline origin missing")?;
            ensure!(
                entry
                    .origin
                    .replace((manifest_sha256.clone(), origin_slots))
                    .is_none(),
                "offline direct origin repeated"
            );
        }
        Ok(())
    }
    fn direct_candidates(&self) -> Result<BTreeMap<String, DirectContainerCandidate>> {
        let mut all = BTreeMap::new();
        let mut count = 0usize;
        for (id, entry) in &self.origins {
            let (hash, origin) = entry
                .origin
                .as_ref()
                .context("offline direct source has no committed origin")?;
            ensure!(
                &entry.referenced == origin,
                "offline direct refs outside exact origin"
            );
            count += origin.len();
            ensure!(count <= MAX_RECORDS, "offline direct origin bound");
            let mut slots = origin.iter().cloned().collect::<Vec<_>>();
            slots.sort_by_key(|v| v.direct_record().map(|r| r.0.position).unwrap_or(u64::MAX));
            let c = DirectContainerCandidate {
                source: entry.descriptor.clone(),
                origin_manifest_sha256: hash.clone(),
                slots,
            };
            validate_candidate(&c)?;
            all.insert(id.clone(), c);
        }
        Ok(all)
    }
}
fn offline_direct_source(
    dir: &Path,
    unit: &str,
    c: &DirectContainerCandidate,
    key: &dyn WireKey,
) -> Result<Vec<u8>> {
    let mut wire = Vec::new();
    wire.try_reserve_exact(c.source.wire_bytes as usize)
        .context("allocate bounded direct origin proof")?;
    for slot in &c.slots {
        let (r, _) = slot
            .direct_record()
            .context("offline direct slot missing")?;
        let b = read_regular(&backup_object_path(dir, slot)?, r.wire_bytes as usize)?;
        ensure!(
            b.len() as u64 == r.wire_bytes,
            "offline direct slot size differs"
        );
        wire.extend_from_slice(&b);
    }
    verify_candidate_bytes(unit, c, &wire, key)?;
    Ok(wire)
}
fn offline_verify_archive(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    files: &mut PhysicalInventory<'_>,
) -> Result<AncestryArchiveIndex> {
    let unit = &p.baseline.unit_id;
    let link = live_link(p)?;
    let wire = files.read("archive/index.enc", link.index_wire_bytes as usize)?;
    ensure!(
        wire.len() as u64 == link.index_wire_bytes && sha(&wire) == link.index_ciphertext_sha256,
        "offline live archive index wire differs"
    );
    let plain = unseal(key, &archive_aad(unit, &link.archive_id, "index"), &wire)?;
    ensure!(
        sha(&plain) == link.index_plaintext_sha256,
        "offline live archive index digest differs"
    );
    let idx: AncestryArchiveIndex = serde_json::from_slice(&plain)?;
    validate_archive_index(&idx)?;
    ensure!(
        idx.plan.baseline.unit_id == *unit
            && idx.plan.archive_id == link.archive_id
            && idx.plan.baseline.storage_generation == link.archived_baseline_generation
            && idx.plan.baseline.storage_map_sha256 == link.archived_baseline_map_sha256
            && idx.plan.sources == p.candidates,
        "backup archive exact reviewed source coverage differs"
    );
    for pack in &idx.packs {
        let wire = files.read(&pack_backup_name(pack), pack.ciphertext_bytes as usize)?;
        ensure!(
            wire.len() as u64 == pack.ciphertext_bytes && sha(&wire) == pack.ciphertext_sha256,
            "offline archive pack wire differs"
        );
        let plain = unseal_owned(
            key,
            &archive_aad(
                unit,
                &link.archive_id,
                &pack_name(pack.first_source, pack.end_source),
            ),
            wire,
        )?;
        validate_pack_plain(&idx, pack, key, &plain)?;
        let mut offset = 0usize;
        for src in &idx.plan.sources[pack.first_source..pack.end_source] {
            let end = offset + src.ciphertext_bytes as usize;
            let archived = plain
                .get(offset..end)
                .context("offline archive original slice missing")?;
            let old = files.read(
                &map_backup_name(&src.object.generation, src.object.page)?,
                src.ciphertext_bytes as usize,
            )?;
            ensure!(
                old == archived,
                "offline archived old root/page does not equal exact saved old ciphertext"
            );
            offset = end;
        }
        ensure!(
            offset == plain.len(),
            "offline archive source coverage incomplete"
        );
    }
    Ok(idx)
}
fn offline_verify_catalog(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    history: &OfflineHistory,
    files: &mut PhysicalInventory<'_>,
) -> Result<usize> {
    use crate::catalog::{
        revision_aad as cat_aad, validate_catalog, CATALOG_CONTEXT, MAX_CATALOG_BYTES,
    };
    let Some(c) = &p.baseline.catalog_head else {
        ensure!(
            p.baseline.catalog_pins.is_empty(),
            "backup absent Catalog has pins"
        );
        return Ok(0);
    };
    let mut h = expected_catalog(c);
    check_backup_head(
        &files.read("catalog/CATALOGHEAD.enc", 64 * 1024)?,
        key,
        CATALOG_CONTEXT,
        &h,
    )?;
    let mut seen = BTreeSet::new();
    for pin in &p.baseline.catalog_pins {
        ensure!(
            h.plan_id.as_deref() == Some(pin.catalog_id.as_str())
                && h.manifest_sha256.as_deref() == Some(pin.catalog_manifest_sha256.as_str())
                && seen.insert(pin.catalog_id.clone())
                && seen.len() <= MAX_HISTORY,
            "offline Catalog ancestry differs"
        );
        let wire = files.read(
            &cat_backup_name(&pin.catalog_id)?,
            MAX_CATALOG_BYTES + ENVELOPE_OVERHEAD,
        )?;
        let plain = unseal(key, &cat_aad(&pin.catalog_id), &wire)?;
        ensure!(
            sha(&plain) == pin.catalog_manifest_sha256,
            "offline Catalog exact digest differs"
        );
        let c: LibraryCatalog = serde_json::from_slice(&plain)?;
        validate_catalog(&c, &pin.catalog_id)?;
        let entries = c
            .entries
            .iter()
            .chain(c.organization_control.iter())
            .filter(|e| e.unit_id == p.baseline.unit_id)
            .cloned()
            .collect::<Vec<_>>();
        ensure!(entries == pin.entries, "offline Catalog unit pins differ");
        for e in entries {
            ensure!(
                history.refs.get(&e.plan_id)
                    == Some(&(e.manifest_sha256, e.tree_sha256, e.transport)),
                "offline Catalog pin not exact committed native revision"
            );
        }
        h = Head {
            format_version: 1,
            plan_id: c.parent_catalog_id,
            manifest_sha256: c.parent_manifest_sha256,
        };
        h.validate()?;
    }
    ensure!(
        h.plan_id.is_none() && h.manifest_sha256.is_none(),
        "offline Catalog ancestry incomplete"
    );
    Ok(seen.len())
}
fn offline_verify_map_chain(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    history: &OfflineHistory,
    archive: &AncestryArchiveIndex,
    files: &mut PhysicalInventory<'_>,
) -> Result<(StorageMap, usize)> {
    let unit = &p.baseline.unit_id;
    check_backup_head(
        &files.read("DIRHEAD.enc", 64 * 1024)?,
        key,
        &aad(unit, DIR_CONTEXT),
        &expected_dir(p),
    )?;
    check_backup_head(
        &files.read("STORAGEHEAD.enc", 64 * 1024)?,
        key,
        &aad(unit, STORAGE_CONTEXT),
        &expected_storage(p),
    )?;
    let mut h = expected_storage(p);
    let mut newer: Option<StorageMap> = None;
    let mut current = None;
    let mut count = 0;
    let mut seen = BTreeSet::new();
    let suffix = &archive.plan.baseline.generations;
    ensure!(
        p.baseline.generations.len() > suffix.len()
            && p.baseline.generations[p.baseline.generations.len() - suffix.len()..] == suffix[..],
        "offline live archive not exact old ancestry suffix"
    );
    for g in &p.baseline.generations {
        ensure!(
            h.plan_id.as_deref() == Some(g.generation.as_str())
                && h.manifest_sha256.as_deref() == Some(g.plaintext_sha256.as_str())
                && seen.insert(g.generation.clone()),
            "offline map chain differs"
        );
        let root = files.read(
            &map_backup_name(&g.generation, None)?,
            MAX_MAP_BYTES + ENVELOPE_OVERHEAD,
        )?;
        ensure!(
            root.len() as u64 == g.root_ciphertext_bytes,
            "offline root wire length differs"
        );
        let plain = unseal(key, &map_aad(unit, &g.generation), &root)?;
        ensure!(
            sha(&plain) == g.plaintext_sha256,
            "offline exact map root digest differs"
        );
        if g.format_version >= 2 {
            let parsed: PagedRoot = serde_json::from_slice(&plain)?;
            let pages = parsed
                .pages
                .iter()
                .map(|v| RetentionPage {
                    index: v.index,
                    plaintext_sha256: v.sha256.clone(),
                    ciphertext_bytes: (v.bytes + ENVELOPE_OVERHEAD) as u64,
                })
                .collect::<Vec<_>>();
            ensure!(pages == g.pages, "offline exact map page proof differs");
        } else {
            ensure!(g.pages.is_empty(), "legacy map unexpected pages");
        }
        let map = DavClient::decode_storage_map_using(unit, &h, key, &mut |gen, page, max| {
            files.read(&map_backup_name(gen, page)?, max)
        })?;
        ensure!(
            map.format_version == g.format_version
                && map.parent_generation == g.parent_generation
                && map.parent_sha256 == g.parent_sha256
                && map.based_on_directory_plan == g.based_on_directory_plan
                && map.based_on_directory_sha256 == g.based_on_directory_sha256
                && map.records.len() == g.logical_records
                && map.containers.len() == g.legacy_targets
                && map.bundles.len() == g.direct_bundle_targets
                && map.direct_moves.len() == g.direct_moves,
            "offline map proof fields differ"
        );
        ensure!(
            history
                .refs
                .get(&map.based_on_directory_plan)
                .is_some_and(|v| v.0 == map.based_on_directory_sha256)
                && map.records.iter().all(|r| history.ids.contains(&r.object)),
            "offline map references uncommitted history"
        );
        if let Some(child) = newer.as_ref() {
            ensure!(
                map.format_version <= child.format_version,
                "offline map downgraded"
            );
            if let Some(link) = &child.live_ancestry {
                if map.format_version == 4 {
                    ensure!(
                        map.live_ancestry.as_ref() == Some(link),
                        "offline archive link changed"
                    );
                } else {
                    ensure!(
                        map.format_version == 3
                            && link.archived_baseline_generation == map.generation
                            && link.archived_baseline_map_sha256 == g.plaintext_sha256,
                        "offline root4 parent wrong"
                    );
                }
            }
            assert_preserved(&map.records, &child.records, "records", |r, a| {
                a.binary_search_by(|x| x.object.cmp(&r.object))
                    .ok()
                    .is_some_and(|i| a[i] == *r)
            })?;
            assert_preserved(&map.containers, &child.containers, "containers", |r, a| {
                a.binary_search_by(|x| x.id.cmp(&r.id))
                    .ok()
                    .is_some_and(|i| a[i] == *r)
            })?;
            assert_preserved(&map.bundles, &child.bundles, "bundles", |r, a| {
                a.binary_search_by(|x| x.id.cmp(&r.id))
                    .ok()
                    .is_some_and(|i| a[i] == *r)
            })?;
            assert_preserved(
                &map.direct_moves,
                &child.direct_moves,
                "direct moves",
                |r, a| {
                    a.binary_search_by(|x| x.source.id.cmp(&r.source.id))
                        .ok()
                        .is_some_and(|i| a[i] == *r)
                },
            )?;
        } else {
            ensure!(
                map.format_version == 4 && map.live_ancestry.as_ref() == Some(live_link(p)?),
                "offline current map has wrong archive binding"
            );
            current = Some(map.clone());
        }
        count += 1 + g.pages.len();
        h = Head {
            format_version: 1,
            plan_id: map.parent_generation.clone(),
            manifest_sha256: map.parent_sha256.clone(),
        };
        h.validate()?;
        newer = Some(map);
    }
    ensure!(
        h.plan_id.is_none() && h.manifest_sha256.is_none(),
        "offline complete map ancestry missing"
    );
    Ok((current.context("offline current map absent")?, count))
}
fn offline_verify_targets(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    map: &StorageMap,
    history: &OfflineHistory,
    files: &mut PhysicalInventory<'_>,
) -> Result<usize> {
    let unit = &p.baseline.unit_id;
    let dir = files.dir;
    let origins = history.direct_candidates()?;
    // Verify every original direct origin independently from per-chunk
    // ciphertext backup, including unmapped direct originals.
    for c in origins.values() {
        offline_direct_source(dir, unit, c, key)?;
    }
    ensure!(
        map.containers.len() + map.bundles.len() == p.baseline.targets.len(),
        "offline target count differs"
    );
    for c in &map.containers {
        ensure!(
            p.baseline
                .targets
                .iter()
                .any(|t| t.kind == "legacy_container" && t.descriptor == *c),
            "offline legacy target not reviewed"
        );
        let wire = files.read(
            &target_backup_name("legacy_container", &c.id)?,
            c.wire_bytes as usize,
        )?;
        ensure!(
            wire.len() as u64 == c.wire_bytes && sha(&wire) == c.ciphertext_sha256,
            "offline legacy target digest differs"
        );
        for r in map.records.iter().filter(|r| r.container_id == c.id) {
            let a = r.position as usize;
            let data = wire
                .get(a..a + r.wire_bytes as usize)
                .context("offline record outside container")?;
            ensure!(
                sha(data) == r.ciphertext_sha256
                    && read_regular(&backup_object_path(dir, &r.object)?, r.wire_bytes as usize)?
                        == data,
                "offline legacy target differs from exact logical ciphertext"
            );
            r.object.verify_ciphertext(unit, data, key)?;
        }
    }
    for c in &map.bundles {
        ensure!(
            p.baseline
                .targets
                .iter()
                .any(|t| t.kind == "direct_bundle" && t.descriptor == *c),
            "offline direct bundle not reviewed"
        );
        let wire = files.read(
            &target_backup_name("direct_bundle", &c.id)?,
            c.wire_bytes as usize,
        )?;
        ensure!(
            wire.len() as u64 == c.wire_bytes && sha(&wire) == c.ciphertext_sha256,
            "offline direct bundle digest differs"
        );
        for m in map.direct_moves.iter().filter(|r| r.bundle_id == c.id) {
            let origin = origins
                .get(&m.source.id)
                .context("offline mapped direct source outside history")?;
            ensure!(
                origin.source == m.source
                    && origin.origin_manifest_sha256 == m.origin_manifest_sha256
                    && candidate_coverage(origin)? == m.coverage_sha256,
                "offline direct origin coverage differs"
            );
            let data = offline_direct_source(dir, unit, origin, key)?;
            let a = m.position as usize;
            ensure!(
                wire.get(a..a + data.len()) == Some(data.as_slice()),
                "offline direct bundle slice differs from exact source"
            );
        }
    }
    Ok(map.containers.len() + map.bundles.len())
}
fn calculate_ancestry_backup(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    dir: &Path,
) -> Result<AncestryReclaimBackup> {
    validate_review(p)?;
    let lp = logical_plan(p);
    let mut history = OfflineHistory::default();
    let (logical, _) = walk_reclaim_history(
        &lp,
        key,
        |id, max| {
            let wire = read_regular(&backup_object_path(dir, id)?, max)?;
            history.add_manifest(id, &p.baseline.unit_id, key, &wire)?;
            Ok(wire)
        },
        None,
    )?;
    ensure!(
        logical.verified_revisions == p.baseline.verified_revisions
            && logical.verified_objects == p.baseline.verified_logical_objects
            && logical.inventory_sha256 == p.baseline.verified_logical_inventory_sha256
            && logical.verified_ciphertext_bytes == p.baseline.verified_logical_ciphertext_bytes,
        "offline complete logical history differs"
    );
    let mut files = PhysicalInventory {
        dir,
        objects: BTreeMap::new(),
    };
    let archive = offline_verify_archive(p, key, &mut files)?;
    let (map, map_objects) = offline_verify_map_chain(p, key, &history, &archive, &mut files)?;
    let catalogs = offline_verify_catalog(p, key, &history, &mut files)?;
    let targets = offline_verify_targets(p, key, &map, &history, &mut files)?;
    Ok(AncestryReclaimBackup {
        backup_format_version: RECLAIM_FORMAT,
        review_id: p.review_id.clone(),
        unit_id: p.baseline.unit_id.clone(),
        plan_sha256: plan_digest(p)?,
        logical_backup: logical,
        verified_map_generations: p.baseline.generations.len(),
        verified_map_objects: map_objects,
        verified_catalog_generations: catalogs,
        verified_archive_sources: archive.plan.sources.len(),
        verified_archive_packs: archive.packs.len(),
        verified_targets: targets,
        physical_evidence_files: files.objects.len(),
        physical_evidence_ciphertext_bytes: files.objects.values().map(|v| v.0).sum(),
        physical_evidence_inventory_sha256: sha(&serde_json::to_vec(&files.objects)?),
        candidate_ciphertext_bytes: p.candidate_ciphertext_bytes,
    })
}
pub fn read_ancestry_reclaim_backup_plan(
    key: &dyn WireKey,
    dir: &Path,
) -> Result<AncestryReclaimPlan> {
    real_directory(dir)?;
    let unit = String::from_utf8(read_regular(&dir.join("unit-id.txt"), 256)?)?;
    validate_unit(&unit)?;
    let p: AncestryReclaimPlan = serde_json::from_slice(&unseal(
        key,
        &sealed_plan_aad(&unit),
        &read_regular(&dir.join("plan.enc"), MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?,
    )?)?;
    ensure!(
        p.baseline.unit_id == unit,
        "ancestry backup routing identity differs"
    );
    validate_review(&p)?;
    Ok(p)
}
pub fn verify_ancestry_reclaim_backup(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    dir: &Path,
) -> Result<AncestryReclaimBackup> {
    validate_review(p)?;
    ensure!(
        read_ancestry_reclaim_backup_plan(key, dir)? == *p,
        "ancestry backup reviewed plan differs"
    );
    let receipt: AncestryReclaimBackup = serde_json::from_slice(&unseal(
        key,
        &receipt_aad(p)?,
        &read_regular(&dir.join("receipt.enc"), 1024 * 1024)?,
    )?)?;
    let actual = calculate_ancestry_backup(p, key, dir)?;
    ensure!(
        receipt == actual,
        "independently verified ancestry backup receipt differs"
    );
    Ok(actual)
}
pub fn restore_ancestry_reclaim_backup(
    p: &AncestryReclaimPlan,
    key: &dyn WireKey,
    dir: &Path,
    revision_plan_id: &str,
    dest: &Path,
) -> Result<DirectoryManifest> {
    validate_plan(revision_plan_id)?;
    verify_ancestry_reclaim_backup(p, key, dir)?;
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
        &logical_plan(p),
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
    Ok(m.context("ancestry backup restore revision missing")?)
}

impl DavClient {
    fn check_ancestry_reclaim_heads(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
    ) -> Result<()> {
        let b = &p.baseline;
        ensure!(
            b.server_sha256 == sha(self.base.as_str().as_bytes()),
            "ancestry reclaim plan belongs to another server"
        );
        ensure!(
            self.get_head_at(&b.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
                == Some((expected_dir(p), b.directory_etag.clone()))
                && self.get_head_at(&b.unit_id, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    == Some((expected_storage(p), b.storage_etag.clone()))
                && self.gate_catalog_ref(key)? == b.catalog_head,
            "ancestry reclaim exact reviewed heads changed"
        );
        Ok(())
    }
    fn reviewed_live_archive(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
    ) -> Result<(StorageMap, AncestryArchiveIndex)> {
        self.check_ancestry_reclaim_heads(p, key)?;
        let map = self.read_storage_map(&p.baseline.unit_id, &expected_storage(p), key)?;
        ensure!(
            map.format_version == 4 && map.live_ancestry.as_ref() == Some(live_link(p)?),
            "current root4 live archive differs"
        );
        let idx = self.read_live_index(&p.baseline.unit_id, live_link(p)?, key)?;
        ensure!(
            idx.plan.sources == p.candidates,
            "review does not cover exact current archived originals"
        );
        Ok((map, idx))
    }
    fn reviewed_original_optional(
        &self,
        p: &AncestryReclaimPlan,
        src: &AncestryArchiveSource,
        key: &dyn WireKey,
    ) -> Result<Option<Vec<u8>>> {
        let unit = &p.baseline.unit_id;
        let result = if let Some(index) = src.object.page {
            let name = format!("{index:08}.enc");
            self.get_tagged(
                &page_path(unit, &src.object.generation, &name),
                src.ciphertext_bytes as usize,
            )?
        } else {
            self.get_tagged(
                &map_path(unit, &src.object.generation),
                src.ciphertext_bytes as usize,
            )?
        };
        match result {
            None => Ok(None),
            Some((wire, tag)) => {
                ensure!(
                    tag == src.source_etag,
                    "exact archived original validator differs"
                );
                verify_source_bytes(unit, src, key, &wire)?;
                Ok(Some(wire))
            }
        }
    }
    fn missing_reviewed_originals(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
    ) -> Result<BTreeSet<usize>> {
        let mut missing = BTreeSet::new();
        for (i, src) in p.candidates.iter().enumerate() {
            if self.reviewed_original_optional(p, src, key)?.is_none() {
                missing.insert(i);
            }
        }
        Ok(missing)
    }
    /// Full initial/current proof, allowing only precisely measured
    /// differences in physical original-copy presence. Journal reconciliation
    /// separately authorizes each absence, not this proof itself.
    fn online_reclaim_proof(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
    ) -> Result<BTreeSet<usize>> {
        validate_review(p)?;
        self.reviewed_live_archive(p, key)?;
        let mut actual = self.inspect_unit_retention(&p.baseline.unit_id, key)?;
        let missing = self.missing_reviewed_originals(p, key)?;
        let bytes = missing
            .iter()
            .map(|&i| p.candidates[i].ciphertext_bytes)
            .sum::<u64>();
        let live = actual
            .live_archive
            .as_ref()
            .context("actual live ancestry proof missing")?;
        ensure!(
            live.exact_originals_missing == missing.len()
                && live.exact_originals_present + missing.len() == p.candidates.len()
                && actual
                    .retained_map_and_target_files
                    .checked_add(missing.len())
                    == Some(p.baseline.retained_map_and_target_files)
                && actual
                    .retained_map_and_target_ciphertext_bytes
                    .checked_add(bytes)
                    == Some(p.baseline.retained_map_and_target_ciphertext_bytes),
            "actual physical old-source scope changed"
        );
        actual.retained_map_and_target_files += missing.len();
        actual.retained_map_and_target_ciphertext_bytes += bytes;
        let mut normalized_live = actual.live_archive.clone().unwrap();
        normalized_live.exact_originals_present += missing.len();
        normalized_live.exact_originals_missing = 0;
        actual.live_archive = Some(normalized_live);
        ensure!(
            actual == p.baseline,
            "complete current reviewed retention proof differs"
        );
        self.check_ancestry_reclaim_heads(p, key)?;
        Ok(missing)
    }
    pub fn plan_ancestry_reclaim(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<AncestryReclaimPlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let baseline = self.inspect_unit_retention(unit, key)?;
        let live = baseline
            .live_archive
            .as_ref()
            .context("ancestry reclaim requires completed live archive")?;
        ensure!(baseline.directory_format_version==5&&live.exact_originals_missing==0,"some old originals missing; no fresh deletion review; recover exact prior approved ledger and verified backup");
        let idx = self.read_live_index(unit, &live.archive, key)?;
        let p = AncestryReclaimPlan {
            format_version: RECLAIM_FORMAT,
            review_id: Uuid::new_v4().to_string(),
            candidate_ciphertext_bytes: idx.plan.sources.iter().map(|s| s.ciphertext_bytes).sum(),
            baseline,
            candidates: idx.plan.sources,
        };
        validate_review(&p)?;
        ensure!(self.get_optional(&ledger_path(&p)?,MAX_JOURNAL_BYTES+ENVELOPE_OVERHEAD)?.is_none(),"existing archive reclaim ledger: recover original approved plan from verified backup; do not create another review");
        ensure!(
            self.online_reclaim_proof(&p, key)?.is_empty(),
            "fresh review has unknown original absence"
        );
        Ok(p)
    }
    fn write_tagged_evidence(
        &self,
        dir: &Path,
        name: &str,
        path: &[&str],
        max: usize,
        expected_tag: Option<&str>,
        expected_hash: Option<&str>,
    ) -> Result<()> {
        let (wire, tag) = self
            .get_tagged(path, max)?
            .context("reviewed physical backup evidence missing")?;
        if let Some(t) = expected_tag {
            ensure!(tag == t, "physical evidence validator changed");
        }
        if let Some(h) = expected_hash {
            ensure!(sha(&wire) == h, "physical evidence wire hash changed");
        }
        write_backup_file(dir, name, &wire)
    }
    pub fn create_ancestry_reclaim_backup(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
        dir: &Path,
    ) -> Result<AncestryReclaimBackup> {
        self.ensure_wire_key(key)?;
        validate_review(p)?;
        ensure!(
            self.online_reclaim_proof(p, key)?.is_empty(),
            "backup creation requires exact all-originals-present reviewed snapshot"
        );
        let (_, idx) = self.reviewed_live_archive(p, key)?;
        let unit = &p.baseline.unit_id;
        private_new_directory(dir).context("ancestry backup destination must be absent")?;
        for name in ["objects", "maps", "archive", "targets", "catalog"] {
            private_new_directory(&dir.join(name))?;
        }
        write_backup_file(dir, "unit-id.txt", unit.as_bytes())?;
        if let WireEncoding::Plaintext(token) = key.encoding() {
            write_backup_file(dir, PLAINTEXT_MARKER, &plaintext_marker(token)?)?;
        }
        write_backup_file(
            dir,
            "plan.enc",
            &seal(key, &sealed_plan_aad(unit), &serde_json::to_vec(p)?)?,
        )?;
        let resolver = self.unit_resolver(unit, key)?.require_full_containers();
        let (logical, _) = walk_reclaim_history(
            &logical_plan(p),
            key,
            |id, max| {
                let path = backup_object_path(dir, id)?;
                if path.exists() {
                    return read_regular(&path, max);
                }
                let data = resolver
                    .get(id, max)?
                    .context("history ciphertext missing while backing up")?;
                if let CompactionObjectId::Chunk { original_etag, .. } = id {
                    ensure!(
                        &data.original_etag == original_etag,
                        "history source validator changed"
                    );
                }
                persist_reclaim_bytes(&path, &data.bytes, false)?;
                Ok(data.bytes)
            },
            None,
        )?;
        ensure!(
            logical.inventory_sha256 == p.baseline.verified_logical_inventory_sha256,
            "backup logical inventory differs"
        );
        self.write_tagged_evidence(
            dir,
            "DIRHEAD.enc",
            &["units", unit, DIR_HEAD],
            64 * 1024,
            Some(&p.baseline.directory_etag),
            None,
        )?;
        self.write_tagged_evidence(
            dir,
            "STORAGEHEAD.enc",
            &["units", unit, STORAGE_HEAD],
            64 * 1024,
            Some(&p.baseline.storage_etag),
            None,
        )?;
        if let Some(c) = &p.baseline.catalog_head {
            self.write_tagged_evidence(
                dir,
                "catalog/CATALOGHEAD.enc",
                crate::catalog::CATALOG_POINTER,
                64 * 1024,
                Some(&c.etag),
                None,
            )?;
            for pin in &p.baseline.catalog_pins {
                self.write_tagged_evidence(
                    dir,
                    &cat_backup_name(&pin.catalog_id)?,
                    &["catalog", "commits", &pin.catalog_id],
                    crate::catalog::MAX_CATALOG_BYTES + ENVELOPE_OVERHEAD,
                    None,
                    None,
                )?;
            }
        }
        let link = live_link(p)?;
        self.write_tagged_evidence(
            dir,
            "archive/index.enc",
            &index_path(unit, &link.archive_id),
            link.index_wire_bytes as usize,
            Some(&link.index_etag),
            Some(&link.index_ciphertext_sha256),
        )?;
        for pack in &idx.packs {
            let name = pack_name(pack.first_source, pack.end_source);
            self.write_tagged_evidence(
                dir,
                &pack_backup_name(pack),
                &pack_path(unit, &link.archive_id, &name),
                pack.ciphertext_bytes as usize,
                Some(&pack.etag),
                Some(&pack.ciphertext_sha256),
            )?;
        }
        // All old originals still present at initial backup. Independently
        // verified archive packs reproduce them exactly during offline proof.
        for g in &p.baseline.generations {
            for (page, len) in std::iter::once((None, g.root_ciphertext_bytes))
                .chain(g.pages.iter().map(|v| (Some(v.index), v.ciphertext_bytes)))
            {
                let bytes = self.read_map_ciphertext(unit, &g.generation, page, len as usize)?;
                ensure!(bytes.len() as u64 == len, "backup map wire length differs");
                write_backup_file(dir, &map_backup_name(&g.generation, page)?, &bytes)?;
            }
        }
        for target in &p.baseline.targets {
            let c = &target.descriptor;
            let path = match target.kind.as_str() {
                "legacy_container" => container_path(unit, &c.id),
                "direct_bundle" => bundle_path(unit, &c.id),
                _ => bail!("unknown reviewed target kind"),
            };
            self.write_tagged_evidence(
                dir,
                &target_backup_name(&target.kind, &c.id)?,
                &path,
                c.wire_bytes as usize,
                Some(&c.etag),
                Some(&c.ciphertext_sha256),
            )?;
        }
        // No network in this calculation: every logical payload, old map
        // page, original AAD, archive slot, target and Catalog pin backed.
        let receipt = calculate_ancestry_backup(p, key, dir)?;
        ensure!(
            self.online_reclaim_proof(p, key)?.is_empty(),
            "reviewed originals/heads changed during backup; incomplete backup retained"
        );
        write_backup_file(
            dir,
            "receipt.enc",
            &seal(key, &receipt_aad(p)?, &serde_json::to_vec(&receipt)?)?,
        )?;
        verify_ancestry_reclaim_backup(p, key, dir)
    }
}

fn initial_ledger(
    p: &AncestryReclaimPlan,
    b: &AncestryReclaimBackup,
) -> Result<AncestryReclaimLedger> {
    Ok(AncestryReclaimLedger {
        version: RECLAIM_FORMAT,
        review_id: p.review_id.clone(),
        plan_sha256: plan_digest(p)?,
        backup_sha256: backup_digest(b)?,
        completed: 0,
        pending: false,
    })
}
fn validate_progress(
    p: &AncestryReclaimPlan,
    b: &AncestryReclaimBackup,
    j: &AncestryReclaimLedger,
) -> Result<()> {
    let mut zero = j.clone();
    zero.completed = 0;
    zero.pending = false;
    ensure!(
        zero == initial_ledger(p, b)?
            && j.completed <= p.candidates.len()
            && (!j.pending || j.completed < p.candidates.len()),
        "reclaim ledger not bound to exact plan/backup/progress"
    );
    Ok(())
}
fn progress_rank(j: &AncestryReclaimLedger) -> usize {
    j.completed * 2 + usize::from(j.pending)
}
fn check_missing_progress(
    p: &AncestryReclaimPlan,
    j: &AncestryReclaimLedger,
    missing: &BTreeSet<usize>,
) -> Result<()> {
    ensure!(
        (0..j.completed).all(|i| missing.contains(&i)),
        "completed old ancestry original reappeared; stop"
    );
    ensure!(
        missing
            .iter()
            .all(|&i| i < j.completed || (j.pending && i == j.completed))
            && j.completed <= p.candidates.len(),
        "old ancestry original absent without durable exact DELETE intent; stop"
    );
    Ok(())
}
fn local_progress_save(
    path: &Path,
    p: &AncestryReclaimPlan,
    j: &AncestryReclaimLedger,
    key: &dyn WireKey,
) -> Result<()> {
    persist_reclaim_bytes(
        path,
        &seal(key, &progress_aad(p)?, &serde_json::to_vec(j)?)?,
        true,
    )
}
impl DavClient {
    fn get_ancestry_ledger(
        &self,
        p: &AncestryReclaimPlan,
        b: &AncestryReclaimBackup,
        key: &dyn WireKey,
    ) -> Result<Option<(AncestryReclaimLedger, String, usize)>> {
        let Some((wire, tag)) = self.get_tagged(&ledger_path(p)?, 64 * 1024)? else {
            return Ok(None);
        };
        let j: AncestryReclaimLedger =
            serde_json::from_slice(&unseal(key, &progress_aad(p)?, &wire)?)?;
        validate_progress(p, b, &j)?;
        Ok(Some((j, tag, wire.len())))
    }
    fn create_ancestry_ledger(
        &self,
        p: &AncestryReclaimPlan,
        b: &AncestryReclaimBackup,
        key: &dyn WireKey,
    ) -> Result<AncestryReclaimLedger> {
        let unit = &p.baseline.unit_id;
        let dir = ["units", unit, DIR_HEAD];
        let token = self.lock_pointer(&dir)?;
        let result = (|| -> Result<AncestryReclaimLedger> {
            self.check_ancestry_reclaim_heads(p, key)?;
            ensure!(
                self.get_ancestry_ledger(p, b, key)?.is_none(),
                "reclaim ledger already exists"
            );
            ensure!(
                self.missing_reviewed_originals(p, key)?.is_empty(),
                "original absence without existing authenticated reclaim ledger"
            );
            self.mkcol(&["units", unit, "storage", "ancestry-reclaim"])?;
            self.mkcol(&["units", unit, "storage", "ancestry-reclaim", "v1"])?;
            let j = initial_ledger(p, b)?;
            let encoded = seal(key, &progress_aad(p)?, &serde_json::to_vec(&j)?)?;
            self.refresh_reclaim_lock(&dir, &token)?;
            self.check_ancestry_reclaim_heads(p, key)?;
            let response = self
                .request(Method::PUT, &ledger_path(p)?)?
                .header(IF_NONE_MATCH, "*")
                .body(encoded)
                .send();
            if let Ok(ref r) = response {
                ensure!(
                    r.status().is_success(),
                    "conditional initial reclaim ledger PUT refused {}",
                    r.status()
                );
            }
            let (actual, _, _) = self
                .get_ancestry_ledger(p, b, key)?
                .context("initial reclaim ledger unconfirmed")?;
            ensure!(actual == j, "initial reclaim ledger differs");
            Ok(j)
        })();
        let release = self.unlock_pointer(&dir, &token);
        let j = result?;
        release?;
        Ok(j)
    }
    /// Must be called under current DIRHEAD lock. Dedicated ledger lock and
    /// strong conditional PUT persist only the next exact progress transition.
    /// Remote ledger is authoritative for lost-local-journal recovery.
    fn advance_ancestry_ledger(
        &self,
        p: &AncestryReclaimPlan,
        b: &AncestryReclaimBackup,
        previous: &AncestryReclaimLedger,
        next: &AncestryReclaimLedger,
        key: &dyn WireKey,
    ) -> Result<()> {
        validate_progress(p, b, previous)?;
        validate_progress(p, b, next)?;
        ensure!(
            progress_rank(next) == progress_rank(previous) + 1,
            "reclaim progress transition invalid"
        );
        let path = ledger_path(p)?;
        let token = self.lock_pointer(&path)?;
        let result = (|| -> Result<()> {
            self.check_ancestry_reclaim_heads(p, key)?;
            let (old, tag, _) = self
                .get_ancestry_ledger(p, b, key)?
                .context("durable reclaim ledger missing")?;
            ensure!(
                &old == previous,
                "concurrent reclaim ledger advanced; re-open exact plan/backup"
            );
            let encoded = seal(key, &progress_aad(p)?, &serde_json::to_vec(next)?)?;
            self.refresh_reclaim_lock(&path, &token)?;
            self.check_ancestry_reclaim_heads(p, key)?;
            let response = self
                .request(Method::PUT, &path)?
                .header(IF_MATCH, tag.as_str())
                .header("If", format!("({token})"))
                .body(encoded)
                .send();
            if let Ok(ref r) = response {
                ensure!(
                    r.status().is_success(),
                    "conditional reclaim ledger update refused {}",
                    r.status()
                );
            }
            ensure!(
                self.get_ancestry_ledger(p, b, key)?
                    .is_some_and(|(j, _, _)| j == *next),
                "reclaim ledger update unconfirmed; no new intent assumed"
            );
            Ok(())
        })();
        let release = self.unlock_pointer(&path, &token);
        result?;
        release
    }
    fn verified_archived_original(
        &self,
        p: &AncestryReclaimPlan,
        idx: &AncestryArchiveIndex,
        ordinal: usize,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        ensure!(
            idx.plan.sources == p.candidates,
            "archive exact source inventory changed"
        );
        let pack = idx
            .packs
            .iter()
            .find(|v| v.first_source <= ordinal && ordinal < v.end_source)
            .context("reviewed original not in exact archive pack")?;
        let plain = self.read_ancestry_pack(idx, pack, key)?;
        let start = idx.plan.sources[pack.first_source..ordinal]
            .iter()
            .map(|s| s.ciphertext_bytes as usize)
            .sum::<usize>();
        let source = &p.candidates[ordinal];
        let data = plain
            .get(start..start + source.ciphertext_bytes as usize)
            .context("reviewed archive original outside pack")?;
        verify_source_bytes(&p.baseline.unit_id, source, key, data)?;
        Ok(data.to_vec())
    }
    pub fn execute_ancestry_reclaim(
        &self,
        p: &AncestryReclaimPlan,
        key: &dyn WireKey,
        backup_dir: &Path,
        journal: &Path,
        old_clients_isolated: bool,
    ) -> Result<AncestryReclaimReport> {
        self.ensure_wire_key(key)?;
        ensure!(
            old_clients_isolated,
            "explicit old-client isolation attestation required"
        );
        validate_review(p)?;
        let backup = verify_ancestry_reclaim_backup(p, key, backup_dir)?;
        let parent = journal
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        ensure!(
            !fs::canonicalize(parent)?.starts_with(fs::canonicalize(backup_dir)?),
            "local journal must be outside independently verified backup"
        );
        let _local_lock = lock_local_journal(journal)?;
        let had_local = journal.exists();
        let missing = self.online_reclaim_proof(p, key)?;
        let existing = self.get_ancestry_ledger(p, &backup, key)?;
        let resumed = existing.is_some();
        let recovered_missing_local_journal = resumed && !had_local;
        let mut j = if let Some((j, _, _)) = existing {
            validate_progress(p, &backup, &j)?;
            if had_local {
                let local: AncestryReclaimLedger = serde_json::from_slice(&unseal(
                    key,
                    &progress_aad(p)?,
                    &read_regular(journal, 64 * 1024)?,
                )?)?;
                validate_progress(p, &backup, &local)?;
                ensure!(
                    progress_rank(&local) <= progress_rank(&j),
                    "local progress ahead of remote durable ledger; stop"
                );
            }
            check_missing_progress(p, &j, &missing)?;
            j
        } else {
            ensure!(!had_local&&missing.is_empty(),"missing remote ledger or old originals without exact durable review intent; refuse");
            // Do not create a remote operation marker if provider ignores
            // conditional DELETE or LOCK token. Probe touches only scratch.
            self.probe_conditional_delete()?;
            self.create_ancestry_ledger(p, &backup, key)?
        };
        local_progress_save(journal, p, &j, key)?;
        if j.completed < p.candidates.len() && resumed {
            self.probe_conditional_delete()?;
        }
        let unit = &p.baseline.unit_id;
        while j.completed < p.candidates.len() {
            let ordinal = j.completed;
            let src = &p.candidates[ordinal];
            let dir_path = ["units", unit, DIR_HEAD];
            let dir_token = self.lock_pointer(&dir_path)?;
            // For a present catalog pointer, prevent concurrent catalog CAS
            // during source intent/delete/confirmation. An absent Catalog
            // is never created by locking a missing object; exact absence
            // checked with every reviewed head recheck.
            let catalog_lock = if p.baseline.catalog_head.is_some() {
                match self.lock_pointer(crate::catalog::CATALOG_POINTER) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        let _ = self.unlock_pointer(&dir_path, &dir_token);
                        return Err(e);
                    }
                }
            } else {
                None
            };
            let outcome = (|| -> Result<()> {
                self.check_ancestry_reclaim_heads(p, key)?;
                ensure!(
                    self.get_ancestry_ledger(p, &backup, key)?
                        .is_some_and(|(v, _, _)| v == j),
                    "reclaim ledger changed since local progress"
                );
                // Read authenticated current root4, exact archive index and
                // full packs; verify all mapped target bytes (not HEAD
                // only) while current publication lock protects the plan.
                let (map, idx) = self.reviewed_live_archive(p, key)?;
                self.verify_all_bundles(unit, &map)?;
                for c in &map.containers {
                    let records = map
                        .records
                        .iter()
                        .filter(|r| r.container_id == c.id)
                        .cloned()
                        .collect();
                    self.verify_completed_batch(
                        unit,
                        &CompletedBatch {
                            container: c.clone(),
                            records,
                        },
                        key,
                    )?;
                }
                let backup_source = read_regular(
                    &backup_dir.join(map_backup_name(&src.object.generation, src.object.page)?),
                    src.ciphertext_bytes as usize,
                )?;
                verify_source_bytes(unit, src, key, &backup_source)?;
                ensure!(
                    backup_source == self.verified_archived_original(p, &idx, ordinal, key)?,
                    "current archive and independent offline source backup differ"
                );
                let present = self.reviewed_original_optional(p, src, key)?;
                if present.is_none() {
                    ensure!(
                        j.pending,
                        "old original missing without exact durable DELETE intent"
                    );
                } else {
                    ensure!(
                        present.as_ref() == Some(&backup_source),
                        "original differs from exact offline backup"
                    );
                    let name = src.object.page.map(|i| format!("{i:08}.enc"));
                    let path = if let Some(name) = name.as_deref() {
                        page_path(unit, &src.object.generation, name).to_vec()
                    } else {
                        map_path(unit, &src.object.generation).to_vec()
                    };
                    let source_token = self.lock_pointer(&path)?;
                    let delete_result = (|| -> Result<()> {
                        ensure!(
                            self.reviewed_original_optional(p, src, key)?.as_ref()
                                == Some(&backup_source),
                            "locked original ciphertext changed"
                        );
                        if !j.pending {
                            let mut next = j.clone();
                            next.pending = true;
                            self.advance_ancestry_ledger(p, &backup, &j, &next, key)?;
                            j = next;
                            local_progress_save(journal, p, &j, key)?;
                        }
                        // Refresh leases immediately before irreversible PUT/
                        // DELETE. Recheck reviewed heads and exact old bytes.
                        let started = std::time::Instant::now();
                        self.refresh_reclaim_lock(&dir_path, &dir_token)?;
                        if let Some(t) = &catalog_lock {
                            self.refresh_reclaim_lock(crate::catalog::CATALOG_POINTER, t)?;
                        }
                        self.refresh_reclaim_lock(&path, &source_token)?;
                        self.check_ancestry_reclaim_heads(p, key)?;
                        ensure!(
                            self.get_ancestry_ledger(p, &backup, key)?
                                .is_some_and(|(v, _, _)| v == j),
                            "durable DELETE intent changed"
                        );
                        ensure!(
                            self.reviewed_original_optional(p, src, key)?.as_ref()
                                == Some(&backup_source),
                            "locked source changed immediately before DELETE"
                        );
                        ensure!(
                            started.elapsed() < Duration::from_secs(20),
                            "ancestry deletion fence refresh/verification too slow"
                        );
                        let response = self
                            .request(Method::DELETE, &path)?
                            .header(IF_MATCH, src.source_etag.as_str())
                            .header("If", format!("({source_token})"))
                            .send();
                        if let Ok(ref r) = response {
                            ensure!(
                                r.status().is_success(),
                                "conditional ancestry original DELETE refused {}",
                                r.status()
                            );
                        }
                        ensure!(
                            self.reviewed_original_optional(p, src, key)?.is_none(),
                            "ancestry original DELETE unconfirmed; retain durable pending intent"
                        );
                        Ok(())
                    })();
                    if delete_result.is_err() {
                        let _ = self.unlock_pointer(&path, &source_token);
                    }
                    delete_result?;
                }
                let mut done = j.clone();
                done.completed += 1;
                done.pending = false;
                self.check_ancestry_reclaim_heads(p, key)?;
                self.advance_ancestry_ledger(p, &backup, &j, &done, key)?;
                j = done;
                local_progress_save(journal, p, &j, key)?;
                Ok(())
            })();
            let cat_release = if let Some(t) = &catalog_lock {
                self.unlock_pointer(crate::catalog::CATALOG_POINTER, t)
            } else {
                Ok(())
            };
            let dir_release = self.unlock_pointer(&dir_path, &dir_token);
            outcome?;
            cat_release?;
            dir_release?;
        }
        let missing = self.online_reclaim_proof(p, key)?;
        check_missing_progress(p, &j, &missing)?;
        ensure!(
            missing.len() == p.candidates.len() && !j.pending,
            "ancestry reclaim final source check incomplete"
        );
        let (latest, _, ledger_bytes) = self
            .get_ancestry_ledger(p, &backup, key)?
            .context("completed durable ledger missing")?;
        ensure!(latest == j, "completed ancestry reclaim ledger differs");
        Ok(AncestryReclaimReport {
            unit_id: unit.clone(),
            review_id: p.review_id.clone(),
            storage_generation: p.baseline.storage_generation.clone(),
            deleted_objects: j.completed,
            reclaimed_ciphertext_bytes: p.candidate_ciphertext_bytes,
            retained_ledger_files: 1,
            retained_ledger_ciphertext_bytes: ledger_bytes as u64,
            backup,
            resumed,
            recovered_missing_local_journal,
        })
    }
}
