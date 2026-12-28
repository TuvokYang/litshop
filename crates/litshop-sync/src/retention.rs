//! Read-only retention proof. No deletion surface, no inferred orphan list.
//! Current storage maps are cumulative: historical roots/pages and every
//! mapped target remain pinned by authenticated parent links or live records.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetentionGeneration {
    pub generation: String,
    pub plaintext_sha256: String,
    pub parent_generation: Option<String>,
    pub parent_sha256: Option<String>,
    pub format_version: u32,
    pub based_on_directory_plan: String,
    pub based_on_directory_sha256: String,
    pub root_ciphertext_bytes: u64,
    pub pages: Vec<RetentionPage>,
    pub legacy_targets: usize,
    pub direct_bundle_targets: usize,
    pub logical_records: usize,
    pub direct_moves: usize,
    /// Always retained for authenticated full ancestry.
    pub disposition: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetentionPage {
    pub index: usize,
    pub plaintext_sha256: String,
    pub ciphertext_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetentionTarget {
    pub kind: String,
    pub descriptor: DirectContainerDescriptor,
    pub generation_references: usize,
    pub historical_generation_references: usize,
    pub current_reference_count: usize,
    pub disposition: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetentionCatalogPin {
    pub catalog_id: String,
    pub catalog_manifest_sha256: String,
    pub entries: Vec<CatalogEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitRetentionProof {
    pub unit_id: String,
    pub server_sha256: String,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub directory_format_version: u32,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub storage_etag: String,
    pub catalog_head: Option<DirectGateCatalogRef>,
    pub generations: Vec<RetentionGeneration>,
    pub targets: Vec<RetentionTarget>,
    pub catalog_pins: Vec<RetentionCatalogPin>,
    pub verified_revisions: usize,
    pub verified_logical_objects: usize,
    pub verified_logical_ciphertext_bytes: u64,
    pub verified_logical_inventory_sha256: String,
    /// Known authenticated map roots/pages and mapped physical targets only.
    /// Does not include heads, remaining originals, catalog files, orphan
    /// candidates, directory entries, or provider overhead.
    pub retained_map_and_target_files: usize,
    pub retained_map_and_target_ciphertext_bytes: u64,
    pub proven_reclaimable_target_files: usize,
    pub unknown_unpublished_objects_not_classified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_archive: Option<LiveAncestryRetention>,
    pub deleted_objects: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveAncestryRetention {
    pub archive: LiveAncestryArchiveRef,
    pub archived_source_objects: usize,
    pub archived_source_ciphertext_bytes: u64,
    pub exact_originals_present: usize,
    pub exact_originals_missing: usize,
    pub archive_physical_files: usize,
    pub archive_physical_ciphertext_bytes: u64,
}

fn assert_preserved<T: PartialEq>(
    old: &[T],
    new: &[T],
    name: &str,
    lookup: impl Fn(&T, &[T]) -> bool,
) -> Result<()> {
    ensure!(
        old.len() <= new.len() && old.iter().all(|v| lookup(v, new)),
        "historical {} not exactly preserved by cumulative child map",
        name
    );
    Ok(())
}

impl DavClient {
    pub fn inspect_unit_retention(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<UnitRetentionProof> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let (h, tag) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        let map = self.read_storage_map_using(unit, &h, key, &mut |generation, page, max| {
            self.read_map_ciphertext(unit, generation, page, max)
        })?;
        let proof = if map.format_version == 4 {
            self.inspect_live_ancestry_retention(unit, key, false)?
        } else {
            self.inspect_unit_retention_using(unit, key, &mut |generation, page, max| {
                self.read_map_ciphertext(unit, generation, page, max)
            })?
        };
        // The preliminary format dispatch probe is part of this inspection,
        // not permission to silently absorb a concurrent STORAGEHEAD change.
        ensure!(
            h.plan_id.as_deref() == Some(proof.storage_generation.as_str())
                && h.manifest_sha256.as_deref() == Some(proof.storage_map_sha256.as_str())
                && tag == proof.storage_etag,
            "storage changed during retention format dispatch; inspect again"
        );
        Ok(proof)
    }

    pub(super) fn inspect_unit_retention_using<F>(
        &self,
        unit: &str,
        key: &dyn WireKey,
        load: &mut F,
    ) -> Result<UnitRetentionProof>
    where
        F: FnMut(&str, Option<usize>, usize) -> Result<Vec<u8>>,
    {
        self.inspect_unit_retention_with_gate(unit, key, load, false)
    }
    fn inspect_unit_retention_with_gate<F>(
        &self,
        unit: &str,
        key: &dyn WireKey,
        load: &mut F,
        allow_partial_live: bool,
    ) -> Result<UnitRetentionProof>
    where
        F: FnMut(&str, Option<usize>, usize) -> Result<Vec<u8>>,
    {
        validate_unit(unit)?;
        let (dir, dt) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD missing")?;
        let (head, st) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD missing")?;
        strong_tag(&dt)?;
        strong_tag(&st)?;
        let catalog = self.gate_catalog_ref(key)?;
        let current = self.read_storage_map_using(unit, &head, key, load)?;
        ensure!(
            dir.format_version == current.format_version + 1
                || (allow_partial_live && current.format_version == 4 && dir.format_version == 4),
            "directory gate and storage map differ; maintenance incomplete"
        );
        let dir_plan = dir.plan_id.clone().context("directory plan missing")?;
        let dir_hash = dir
            .manifest_sha256
            .clone()
            .context("directory digest missing")?;
        let storage_hash = head
            .manifest_sha256
            .clone()
            .context("storage digest missing")?;
        let resolver = UnitResolver {
            client: self,
            unit,
            map: Some(current.clone()),
            map_sha256: Some(storage_hash.clone()),
            cache: Mutex::new(Cache {
                spool: Some(VerifiedSpool::default()),
                ..Cache::default()
            }),
            full_container_only: true,
        };
        // Every direct slot belongs to a complete committed origin with exact
        // descriptor/AAD; mapped origins may already have been reclaimed.
        self.direct_inventory(unit, &dir, key, &resolver)?;
        // Independent directory ancestry and exact catalog binding.
        let mut directory_history = BTreeMap::new();
        let mut logical_ids = BTreeSet::new();
        let mut cursor = dir.clone();
        loop {
            let m = self.read_dir_manifest_resolved(unit, &cursor, key, &resolver)?;
            let h = cursor
                .manifest_sha256
                .clone()
                .context("directory digest missing")?;
            ensure!(
                directory_history.len() < MAX_HISTORY
                    && directory_history
                        .insert(
                            m.plan_id.clone(),
                            (h.clone(), m.tree_sha256.clone(), m.transport.clone())
                        )
                        .is_none(),
                "directory history cycle/limit"
            );
            logical_ids.insert(CompactionObjectId::manifest(&m.plan_id, &h));
            for f in &m.files {
                for c in &f.chunks {
                    logical_ids.insert(CompactionObjectId::chunk(f, c));
                    ensure!(
                        logical_ids.len() <= MAX_RECORDS * 20,
                        "retention logical inventory exceeds bound"
                    );
                }
            }
            match (&m.parent_plan_id, &m.parent_manifest_sha256) {
                (None, None) => break,
                (Some(p), Some(s)) => {
                    cursor = Head {
                        format_version: 1,
                        plan_id: Some(p.clone()),
                        manifest_sha256: Some(s.clone()),
                    }
                }
                _ => bail!("directory history parent incomplete"),
            }
        }
        let catalog_pins = self
            .collect_direct_catalog_pins(unit, &directory_history, key)?
            .into_iter()
            .map(
                |(catalog_id, catalog_manifest_sha256, entries)| RetentionCatalogPin {
                    catalog_id,
                    catalog_manifest_sha256,
                    entries,
                },
            )
            .collect::<Vec<_>>();
        // Verify exact current full containers, even if some records would
        // also survive via original paths. A damaged target is not healthy.
        let mut records_by_container = BTreeMap::<&str, Vec<Record>>::new();
        for r in &current.records {
            records_by_container
                .entry(&r.container_id)
                .or_default()
                .push(r.clone());
        }
        for c in &current.containers {
            let records = records_by_container
                .remove(c.id.as_str())
                .context("current target records absent")?;
            resolver.verify_retained_batch(
                &CompletedBatch {
                    container: c.clone(),
                    records,
                },
                key,
            )?;
        }
        for bundle in &current.bundles {
            resolver.verify_retained_bundle(bundle)?;
        }
        let mut targets = BTreeMap::<(String, String), RetentionTarget>::new();
        let mut generations = Vec::new();
        let mut seen = BTreeSet::new();
        let mut next_head = head.clone();
        let mut next = current.clone();
        let mut work = 0usize;
        let mut pinned_bytes = 0u64;
        let mut pinned_files = 0usize;
        loop {
            let generation = next.generation.clone();
            ensure!(
                seen.len() < MAX_HISTORY && seen.insert(generation.clone()),
                "storage parent cycle/limit"
            );
            let digest = next_head
                .manifest_sha256
                .clone()
                .context("storage digest missing")?;
            ensure!(
                directory_history
                    .get(&next.based_on_directory_plan)
                    .is_some_and(|v| v.0 == next.based_on_directory_sha256),
                "storage baseline not in exact committed directory history"
            );
            ensure!(
                next.records.iter().all(|r| logical_ids.contains(&r.object)),
                "mapped legacy object outside committed directory history"
            );
            work = work
                .checked_add(
                    next.records.len()
                        + next.direct_moves.len()
                        + next.containers.len()
                        + next.bundles.len(),
                )
                .context("retention work overflow")?;
            ensure!(
                work <= 2_000_000,
                "storage ancestry exceeds bounded retention descriptor work; no reclamation proof"
            );
            let cipher = load(&generation, None, MAX_MAP_BYTES + ENVELOPE_OVERHEAD)?;
            ensure!(
                cipher.len() <= MAX_MAP_BYTES + ENVELOPE_OVERHEAD,
                "map loader root bound exceeded"
            );
            let plain = unseal(key, &map_aad(unit, &generation), &cipher)?;
            ensure!(
                sha(&plain) == digest,
                "storage map root changed during inspection"
            );
            let pages = if next.format_version >= 2 {
                let root: PagedRoot = serde_json::from_slice(&plain)?;
                root.pages
                    .into_iter()
                    .map(|p| RetentionPage {
                        index: p.index,
                        plaintext_sha256: p.sha256,
                        ciphertext_bytes: (p.bytes + ENVELOPE_OVERHEAD) as u64,
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            pinned_files += 1 + pages.len();
            pinned_bytes = pinned_bytes
                .checked_add(
                    cipher.len() as u64 + pages.iter().map(|p| p.ciphertext_bytes).sum::<u64>(),
                )
                .context("retained bytes overflow")?;
            let mut legacy_counts = BTreeMap::<&str, usize>::new();
            let mut direct_counts = BTreeMap::<&str, usize>::new();
            for r in &next.records {
                *legacy_counts.entry(&r.container_id).or_default() += 1;
            }
            for r in &next.direct_moves {
                *direct_counts.entry(&r.bundle_id).or_default() += 1;
            }
            for (kind, containers, counts) in [
                ("legacy_container", &next.containers, &legacy_counts),
                ("direct_bundle", &next.bundles, &direct_counts),
            ] {
                for c in containers {
                    let refs = *counts
                        .get(c.id.as_str())
                        .context("historical target refs absent")?;
                    let key = (kind.to_owned(), c.id.clone());
                    let entry = targets.entry(key).or_insert_with(|| RetentionTarget {
                        kind: kind.into(),
                        descriptor: c.clone(),
                        generation_references: 0,
                        historical_generation_references: 0,
                        current_reference_count: if generations.is_empty() { refs } else { 0 },
                        disposition: "retained_current_and_history".into(),
                    });
                    ensure!(
                        entry.descriptor == *c && entry.current_reference_count > 0,
                        "historical target missing/conflicting in current map"
                    );
                    entry.generation_references += 1;
                    if !generations.is_empty() {
                        entry.historical_generation_references += 1;
                    }
                }
            }
            generations.push(RetentionGeneration {
                generation,
                plaintext_sha256: digest,
                parent_generation: next.parent_generation.clone(),
                parent_sha256: next.parent_sha256.clone(),
                format_version: next.format_version,
                based_on_directory_plan: next.based_on_directory_plan.clone(),
                based_on_directory_sha256: next.based_on_directory_sha256.clone(),
                root_ciphertext_bytes: cipher.len() as u64,
                pages,
                legacy_targets: next.containers.len(),
                direct_bundle_targets: next.bundles.len(),
                logical_records: next.records.len(),
                direct_moves: next.direct_moves.len(),
                disposition: "retained_authenticated_ancestry".into(),
            });
            match (&next.parent_generation, &next.parent_sha256) {
                (None, None) => break,
                (Some(p), Some(s)) => {
                    next_head = Head {
                        format_version: 1,
                        plan_id: Some(p.clone()),
                        manifest_sha256: Some(s.clone()),
                    };
                    let parent = self.read_storage_map_using(unit, &next_head, key, load)?;
                    ensure!(
                        parent.format_version <= next.format_version,
                        "storage format downgraded"
                    );
                    if let Some(link) = &next.live_ancestry {
                        if parent.format_version == 4 {
                            ensure!(
                                parent.live_ancestry.as_ref() == Some(link),
                                "root4 ancestry reference changed"
                            );
                        } else {
                            ensure!(
                                parent.format_version == 3
                                    && link.archived_baseline_generation == parent.generation
                                    && link.archived_baseline_map_sha256 == *s,
                                "root4 activation does not preserve exact root3 predecessor"
                            );
                        }
                    }
                    assert_preserved(&parent.records, &next.records, "records", |r, a| {
                        a.binary_search_by(|x| x.object.cmp(&r.object))
                            .ok()
                            .is_some_and(|i| a[i] == *r)
                    })?;
                    assert_preserved(
                        &parent.containers,
                        &next.containers,
                        "containers",
                        |r, a| {
                            a.binary_search_by(|x| x.id.cmp(&r.id))
                                .ok()
                                .is_some_and(|i| a[i] == *r)
                        },
                    )?;
                    assert_preserved(&parent.bundles, &next.bundles, "bundles", |r, a| {
                        a.binary_search_by(|x| x.id.cmp(&r.id))
                            .ok()
                            .is_some_and(|i| a[i] == *r)
                    })?;
                    assert_preserved(
                        &parent.direct_moves,
                        &next.direct_moves,
                        "direct moves",
                        |r, a| {
                            a.binary_search_by(|x| x.source.id.cmp(&r.source.id))
                                .ok()
                                .is_some_and(|i| a[i] == *r)
                        },
                    )?;
                    next = parent;
                }
                _ => bail!("storage parent incomplete"),
            }
        }
        // Complete exact independent payload proof, not just manifest/target IDs.
        let p = UnitReclaimPlan {
            unit_id: unit.into(),
            server_sha256: sha(self.base.as_str().as_bytes()),
            directory_plan_id: dir_plan.clone(),
            directory_manifest_sha256: dir_hash.clone(),
            directory_etag: dt.clone(),
            storage_generation: current.generation.clone(),
            storage_map_sha256: storage_hash.clone(),
            storage_etag: st.clone(),
            candidate_wire_bytes: 0,
            candidates: Vec::new(),
        };
        let (verified, _) = walk_reclaim_history(
            &p,
            key,
            |id, max| {
                let resolved = resolver
                    .get(id, max)?
                    .context("history object unavailable")?;
                if let CompactionObjectId::Chunk { original_etag, .. } = id {
                    ensure!(
                        &resolved.original_etag == original_etag,
                        "history source validator differs"
                    );
                }
                Ok(resolved.bytes)
            },
            None,
        )?;
        ensure!(
            verified.verified_revisions == directory_history.len()
                && verified.verified_objects == logical_ids.len(),
            "full history proof differs from inventory"
        );
        // Immutable targets fully authenticated previously in this same
        // proof must still advertise their exact strong validator and size.
        // This HEAD is not a replacement for the earlier whole SHA checks.
        resolver.verify_retention_freshness()?;
        // Read-only optimistic snapshot: a concurrent publish invalidates
        // result. This is not an authorization token for later deletion.
        ensure!(
            self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)? == Some((dir.clone(), dt.clone()))
                && self.get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    == Some((head, st.clone()))
                && self.gate_catalog_ref(key)? == catalog,
            "retention heads changed; inspect again"
        );
        let targets = targets.into_values().collect::<Vec<_>>();
        pinned_files += targets.len();
        pinned_bytes = pinned_bytes
            .checked_add(targets.iter().map(|v| v.descriptor.wire_bytes).sum::<u64>())
            .context("retention target bytes overflow")?;
        Ok(UnitRetentionProof {
            unit_id: unit.into(),
            server_sha256: p.server_sha256,
            directory_plan_id: dir_plan,
            directory_manifest_sha256: dir_hash,
            directory_etag: dt,
            directory_format_version: dir.format_version,
            storage_generation: current.generation,
            storage_map_sha256: storage_hash,
            storage_etag: st,
            catalog_head: catalog,
            generations,
            targets,
            catalog_pins,
            verified_revisions: verified.verified_revisions,
            verified_logical_objects: verified.verified_objects,
            verified_logical_ciphertext_bytes: verified.verified_ciphertext_bytes,
            verified_logical_inventory_sha256: verified.inventory_sha256,
            retained_map_and_target_files: pinned_files,
            retained_map_and_target_ciphertext_bytes: pinned_bytes,
            proven_reclaimable_target_files: 0,
            unknown_unpublished_objects_not_classified: true,
            live_archive: None,
            deleted_objects: 0,
        })
    }
}

#[path = "ancestry_archive.rs"]
mod ancestry_archive;
pub use ancestry_archive::{
    read_ancestry_reclaim_backup_plan, restore_ancestry_reclaim_backup,
    verify_ancestry_reclaim_backup, AncestryArchivePack, AncestryArchivePlan,
    AncestryArchiveReport, AncestryArchiveSource, AncestryObjectKey, AncestryReclaimBackup,
    AncestryReclaimPlan, AncestryReclaimReport, LiveAncestryActivationPlan,
    LiveAncestryActivationReport, DEFAULT_ANCESTRY_ARCHIVE_BYTES,
};

/// Exact authenticated subset of a unit's physical storage namespace.
/// Not a provider listing, whole-unit footprint, or orphan/GC inventory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitCompactability {
    pub proof: UnitRetentionProof,
    pub logical_map_objects: usize,
    pub logical_map_ciphertext_bytes: u64,
    pub live_unarchived_map_objects: usize,
    pub live_unarchived_map_ciphertext_bytes: u64,
    pub pinned_target_objects: usize,
    pub pinned_target_ciphertext_bytes: u64,
    pub archive_objects: usize,
    pub archive_ciphertext_bytes: u64,
    pub exact_archived_originals_present: usize,
    pub exact_archived_original_ciphertext_bytes_present: u64,
    pub exact_archived_originals_missing: usize,
    pub known_physical_objects: usize,
    pub known_physical_ciphertext_bytes: u64,
    pub review: CompactabilityReview,
    pub additional_pinned_target_deletion_eligible: bool,
    pub unknown_objects_not_classified: bool,
    pub deleted_objects: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompactabilityReview {
    /// Copy-only staged archive review, not activation or deletion approval.
    StageArchive {
        plan: AncestryArchivePlan,
        /// Greedy pack count at requested cap, before adaptive provider 413.
        planned_pack_objects_before_413: usize,
        planned_index_objects: usize,
    },
    /// Existing duplicate-only gate5 reclaim review. Execution still
    /// requires exact independent backup, explicit review and isolation.
    ReclaimArchivedOriginals { plan: AncestryReclaimPlan },
    /// Never infer eligibility from counts or from absent objects alone.
    Blocked { reason: String },
}
impl DavClient {
    pub fn inspect_unit_compactability(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_pack_bytes: usize,
    ) -> Result<UnitCompactability> {
        self.ensure_wire_key(key)?;
        ensure!(
            target_pack_bytes > ENVELOPE_OVERHEAD && target_pack_bytes <= MAX_CONTAINER_BYTES,
            "invalid archive pack cap"
        );
        let proof = self.inspect_unit_retention(unit, key)?;
        let (logical_map_objects, logical_map_ciphertext_bytes) = proof
            .generations
            .iter()
            .try_fold((0usize, 0u64), |(count, bytes), g| -> Result<_> {
                let count = count
                    .checked_add(1 + g.pages.len())
                    .context("map count overflow")?;
                let bytes = g.pages.iter().try_fold(
                    bytes
                        .checked_add(g.root_ciphertext_bytes)
                        .context("map bytes overflow")?,
                    |b, p| {
                        b.checked_add(p.ciphertext_bytes)
                            .context("map bytes overflow")
                    },
                )?;
                Ok((count, bytes))
            })?;
        let pinned_target_objects = proof.targets.len();
        let pinned_target_ciphertext_bytes = proof.targets.iter().try_fold(0u64, |n, t| {
            n.checked_add(t.descriptor.wire_bytes)
                .context("target bytes overflow")
        })?;
        let (archived, archived_bytes, archive_objects, archive_ciphertext_bytes, present, missing) =
            if let Some(a) = &proof.live_archive {
                ensure!(
                    a.exact_originals_present
                        .checked_add(a.exact_originals_missing)
                        == Some(a.archived_source_objects),
                    "archive count not closed"
                );
                (
                    a.archived_source_objects,
                    a.archived_source_ciphertext_bytes,
                    a.archive_physical_files,
                    a.archive_physical_ciphertext_bytes,
                    a.exact_originals_present,
                    a.exact_originals_missing,
                )
            } else {
                (0, 0, 0, 0, 0, 0)
            };
        let live_unarchived_map_objects = logical_map_objects
            .checked_sub(archived)
            .context("archive count overflow")?;
        let live_unarchived_map_ciphertext_bytes = logical_map_ciphertext_bytes
            .checked_sub(archived_bytes)
            .context("archive bytes overflow")?;
        let count = live_unarchived_map_objects
            .checked_add(pinned_target_objects)
            .and_then(|n| n.checked_add(archive_objects))
            .and_then(|n| n.checked_add(present))
            .context("physical count overflow")?;
        ensure!(
            count == proof.retained_map_and_target_files,
            "physical proof count mismatch"
        );
        let excluded = live_unarchived_map_ciphertext_bytes
            .checked_add(pinned_target_ciphertext_bytes)
            .and_then(|n| n.checked_add(archive_ciphertext_bytes))
            .context("physical bytes overflow")?;
        let present_bytes = proof
            .retained_map_and_target_ciphertext_bytes
            .checked_sub(excluded)
            .context("physical proof bytes mismatch")?;
        ensure!(
            present_bytes <= archived_bytes
                && (present != 0 || present_bytes == 0)
                && (missing != 0 || present_bytes == archived_bytes),
            "archived original byte inventory differs"
        );

        let review = if proof.directory_format_version == 4 && proof.generations.len() > 1 {
            let fits = proof.generations.iter().skip(1).all(|g| {
                std::iter::once(g.root_ciphertext_bytes)
                    .chain(g.pages.iter().map(|p| p.ciphertext_bytes))
                    .all(|n| {
                        n.checked_add(ENVELOPE_OVERHEAD as u64)
                            .is_some_and(|x| x <= target_pack_bytes as u64)
                    })
            });
            if !fits {
                CompactabilityReview::Blocked { reason: "one exact old root/page cannot fit requested pack ceiling; choose larger supported cap".into() }
            } else {
                let plan = self.plan_ancestry_archive(unit, key, target_pack_bytes)?;
                ensure!(
                    plan.baseline == proof,
                    "retention proof changed during archive review"
                );
                let limit = (target_pack_bytes - ENVELOPE_OVERHEAD) as u64;
                let mut packs = 0usize;
                let mut fill = 0u64;
                for s in &plan.sources {
                    if packs == 0
                        || fill
                            .checked_add(s.ciphertext_bytes)
                            .is_none_or(|n| n > limit)
                    {
                        packs += 1;
                        fill = 0;
                    }
                    fill += s.ciphertext_bytes;
                }
                CompactabilityReview::StageArchive {
                    plan,
                    planned_pack_objects_before_413: packs,
                    planned_index_objects: 1,
                }
            }
        } else if let Some(a) = &proof.live_archive {
            // Presence of any ledger is a blocker, not authorization; exact
            // prior encrypted backup/review must be recovered and replayed.
            let ledger = [
                "units",
                unit,
                "storage",
                "ancestry-reclaim",
                "v1",
                &a.archive.archive_id,
            ];
            if missing > 0
                || self
                    .get_optional(&ledger, MAX_JOURNAL_BYTES + ENVELOPE_OVERHEAD)?
                    .is_some()
            {
                CompactabilityReview::Blocked { reason: "originals partly/all absent or prior ledger exists; no fresh review; recover exact prior approved plan and backup".into() }
            } else {
                let plan = self.plan_ancestry_reclaim(unit, key)?;
                ensure!(
                    plan.baseline == proof
                        && plan.candidates.len() == present
                        && plan.candidate_ciphertext_bytes == present_bytes,
                    "retention proof changed during duplicate review"
                );
                CompactabilityReview::ReclaimArchivedOriginals { plan }
            }
        } else {
            CompactabilityReview::Blocked { reason:"no eligible complete gate4 ancestry archive or gate5 duplicate review; all current authenticated targets/history stay pinned".into() }
        };
        // Read-only snapshot guard even when a fresh review is unavailable.
        ensure!(
            self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                .is_some_and(|(h, t)| h.plan_id.as_deref()
                    == Some(proof.directory_plan_id.as_str())
                    && h.manifest_sha256.as_deref()
                        == Some(proof.directory_manifest_sha256.as_str())
                    && h.format_version == proof.directory_format_version
                    && t == proof.directory_etag)
                && self
                    .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                    .is_some_and(|(h, t)| h.plan_id.as_deref()
                        == Some(proof.storage_generation.as_str())
                        && h.manifest_sha256.as_deref() == Some(proof.storage_map_sha256.as_str())
                        && t == proof.storage_etag)
                && self.gate_catalog_ref(key)? == proof.catalog_head,
            "compactability heads changed; inspect again"
        );
        Ok(UnitCompactability {
            logical_map_objects,
            logical_map_ciphertext_bytes,
            live_unarchived_map_objects,
            live_unarchived_map_ciphertext_bytes,
            pinned_target_objects,
            pinned_target_ciphertext_bytes,
            archive_objects,
            archive_ciphertext_bytes,
            exact_archived_originals_present: present,
            exact_archived_original_ciphertext_bytes_present: present_bytes,
            exact_archived_originals_missing: missing,
            known_physical_objects: count,
            known_physical_ciphertext_bytes: proof.retained_map_and_target_ciphertext_bytes,
            review,
            proof,
            additional_pinned_target_deletion_eligible: false,
            unknown_objects_not_classified: true,
            deleted_objects: 0,
        })
    }
}
