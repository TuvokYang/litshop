//! Versioned immutable COPY-ONLY staging archive for old encrypted map roots
//! and pages. It does not publish a live storage pointer or change any gate.
//! Normal clients do not consult this namespace. Explicit inspection uses
//! the exact archived ciphertext and existing authenticated parent links.
use super::*;

const ARCHIVE_FORMAT: u32 = 1;
const ARCHIVE_MAX_OBJECTS: usize = 20_000;
const ARCHIVE_INDEX_MAX: usize = 16 * 1024 * 1024;
pub const DEFAULT_ANCESTRY_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct AncestryObjectKey {
    pub generation: String,
    pub page: Option<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AncestryArchiveSource {
    pub object: AncestryObjectKey,
    pub plaintext_sha256: String,
    pub ciphertext_sha256: String,
    pub ciphertext_bytes: u64,
    pub source_etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AncestryArchivePlan {
    pub archive_format_version: u32,
    pub archive_id: String,
    pub baseline: UnitRetentionProof,
    /// Whole encrypted physical pack ceiling, including outer AEAD envelope.
    pub target_pack_bytes: usize,
    /// Canonical newest-to-oldest historical generation order; root before pages.
    pub sources: Vec<AncestryArchiveSource>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AncestryArchivePack {
    pub first_source: usize,
    pub end_source: usize,
    pub plaintext_sha256: String,
    pub ciphertext_sha256: String,
    pub ciphertext_bytes: u64,
    pub etag: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct AncestryArchiveIndex {
    format_version: u32,
    plan: AncestryArchivePlan,
    packs: Vec<AncestryArchivePack>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AncestryArchiveReport {
    pub archive_format_version: u32,
    pub archive_id: String,
    pub unit_id: String,
    pub reviewed_plan_sha256: String,
    pub index_plaintext_sha256: String,
    pub archive_old_sources: usize,
    pub archive_old_source_ciphertext_bytes: u64,
    pub archive_pack_files: usize,
    pub archive_index_files: usize,
    pub archive_known_ciphertext_bytes: u64,
    pub verified_history_generations: usize,
    pub verified_revisions: usize,
    pub verified_logical_objects: usize,
    pub verified_logical_inventory_sha256: String,
    /// This refers only to the AVAILABLE current catalog, not a missing catalog.
    pub current_catalog_verified: bool,
    /// Staging only: no publication, format transition or deletion authority.
    pub live_published: bool,
    pub deleted_objects: usize,
    pub unknown_unpublished_objects_not_classified: bool,
}
fn archive_root<'a>(unit: &'a str, archive: &'a str) -> [&'a str; 6] {
    ["units", unit, "storage", "ancestry-staging", "v1", archive]
}
fn index_path<'a>(unit: &'a str, archive: &'a str) -> [&'a str; 7] {
    [
        "units",
        unit,
        "storage",
        "ancestry-staging",
        "v1",
        archive,
        "index.enc",
    ]
}
fn pack_path<'a>(unit: &'a str, archive: &'a str, name: &'a str) -> [&'a str; 8] {
    [
        "units",
        unit,
        "storage",
        "ancestry-staging",
        "v1",
        archive,
        "packs",
        name,
    ]
}
fn archive_aad(unit: &str, archive: &str, object: &str) -> String {
    aad(unit, &format!("ANCESTRY-STAGING-V1/{archive}/{object}"))
}
fn pack_name(first: usize, end: usize) -> String {
    format!("{first:08}-{end:08}.enc")
}
fn validate_archive_plan(p: &AncestryArchivePlan) -> Result<()> {
    ensure!(
        p.archive_format_version == ARCHIVE_FORMAT,
        "unsupported ancestry staging version"
    );
    validate_plan(&p.archive_id)?;
    validate_unit(&p.baseline.unit_id)?;
    validate_sha(&p.baseline.server_sha256)?;
    ensure!(
        p.baseline.directory_format_version == 4
            && p.baseline
                .generations
                .first()
                .is_some_and(|g| g.format_version == 3
                    && g.generation == p.baseline.storage_generation
                    && g.plaintext_sha256 == p.baseline.storage_map_sha256),
        "archive staging requires complete gate4/root3"
    );
    ensure!(
        p.target_pack_bytes > ENVELOPE_OVERHEAD && p.target_pack_bytes <= MAX_CONTAINER_BYTES,
        "invalid archive pack ceiling"
    );
    ensure!(
        p.baseline.generations.len() > 1
            && p.baseline.generations.len() <= MAX_HISTORY
            && !p.sources.is_empty()
            && p.sources.len() <= ARCHIVE_MAX_OBJECTS,
        "invalid archive history source count"
    );
    let mut expected = Vec::new();
    let mut seen = BTreeSet::new();
    for g in &p.baseline.generations {
        validate_plan(&g.generation)?;
        validate_sha(&g.plaintext_sha256)?;
        ensure!(seen.insert(&g.generation), "duplicate archive generation");
    }
    for g in p.baseline.generations.iter().skip(1) {
        expected.push((
            AncestryObjectKey {
                generation: g.generation.clone(),
                page: None,
            },
            g.plaintext_sha256.clone(),
            g.root_ciphertext_bytes,
        ));
        for page in &g.pages {
            expected.push((
                AncestryObjectKey {
                    generation: g.generation.clone(),
                    page: Some(page.index),
                },
                page.plaintext_sha256.clone(),
                page.ciphertext_bytes,
            ));
        }
        ensure!(
            expected.len() <= ARCHIVE_MAX_OBJECTS,
            "archive source count exceeds bound"
        );
    }
    ensure!(
        expected.len() == p.sources.len(),
        "archive source coverage is incomplete"
    );
    for ((object, hash, bytes), s) in expected.iter().zip(&p.sources) {
        ensure!(
            &s.object == object && &s.plaintext_sha256 == hash && s.ciphertext_bytes == *bytes,
            "archive source does not exactly cover reviewed old root/page"
        );
        validate_sha(&s.plaintext_sha256)?;
        validate_sha(&s.ciphertext_sha256)?;
        strong_tag(&s.source_etag)?;
        ensure!(
            s.ciphertext_bytes >= ENVELOPE_OVERHEAD as u64
                && s.ciphertext_bytes
                    <= ((if s.object.page.is_some() {
                        PAGE_BYTES
                    } else {
                        MAX_MAP_BYTES
                    }) + ENVELOPE_OVERHEAD) as u64
                && s.ciphertext_bytes + ENVELOPE_OVERHEAD as u64 <= p.target_pack_bytes as u64,
            "individual archive source exceeds reviewed physical pack cap"
        );
    }
    ensure!(
        serde_json::to_vec(p)?.len() <= ARCHIVE_INDEX_MAX / 2,
        "archive reviewed plan exceeds bound"
    );
    Ok(())
}
fn validate_archive_index(i: &AncestryArchiveIndex) -> Result<()> {
    ensure!(
        i.format_version == ARCHIVE_FORMAT,
        "unsupported archive index format"
    );
    validate_archive_plan(&i.plan)?;
    let mut offset = 0usize;
    for p in &i.packs {
        ensure!(
            p.first_source == offset
                && p.end_source > offset
                && p.end_source <= i.plan.sources.len(),
            "archive pack source coverage invalid"
        );
        let bytes = i.plan.sources[p.first_source..p.end_source]
            .iter()
            .map(|s| s.ciphertext_bytes)
            .sum::<u64>();
        ensure!(
            p.ciphertext_bytes == bytes + ENVELOPE_OVERHEAD as u64
                && p.ciphertext_bytes <= i.plan.target_pack_bytes as u64,
            "archive pack length mismatch"
        );
        validate_sha(&p.plaintext_sha256)?;
        validate_sha(&p.ciphertext_sha256)?;
        strong_tag(&p.etag)?;
        offset = p.end_source;
    }
    ensure!(
        offset == i.plan.sources.len() && i.packs.len() <= ARCHIVE_MAX_OBJECTS,
        "archive packs incomplete"
    );
    Ok(())
}
fn verify_source_bytes(
    unit: &str,
    s: &AncestryArchiveSource,
    key: &dyn WireKey,
    bytes: &[u8],
) -> Result<()> {
    ensure!(
        bytes.len() as u64 == s.ciphertext_bytes && sha(bytes) == s.ciphertext_sha256,
        "exact archived source ciphertext differs"
    );
    let associated = if let Some(page) = s.object.page {
        page_aad(unit, &s.object.generation, page)
    } else {
        map_aad(unit, &s.object.generation)
    };
    let decoded = unseal(key, &associated, bytes)?;
    ensure!(
        sha(&decoded) == s.plaintext_sha256,
        "archived old root/page plaintext digest mismatch"
    );
    Ok(())
}
fn validate_pack_plain(
    index: &AncestryArchiveIndex,
    pack: &AncestryArchivePack,
    key: &dyn WireKey,
    plain: &[u8],
) -> Result<()> {
    ensure!(
        sha(plain) == pack.plaintext_sha256
            && plain.len() + ENVELOPE_OVERHEAD == pack.ciphertext_bytes as usize,
        "archive pack plaintext mismatch"
    );
    let mut pos = 0usize;
    for s in &index.plan.sources[pack.first_source..pack.end_source] {
        let end = pos
            .checked_add(s.ciphertext_bytes as usize)
            .context("archive range overflow")?;
        verify_source_bytes(
            &index.plan.baseline.unit_id,
            s,
            key,
            plain.get(pos..end).context("archive pack slice absent")?,
        )?;
        pos = end;
    }
    ensure!(pos == plain.len(), "archive pack has trailing bytes");
    Ok(())
}

impl DavClient {
    fn tagged_ancestry_source(
        &self,
        unit: &str,
        object: &AncestryObjectKey,
        max: usize,
    ) -> Result<(Vec<u8>, String)> {
        if let Some(page) = object.page {
            let name = format!("{page:08}.enc");
            self.get_tagged(&page_path(unit, &object.generation, &name), max)?
                .context("old map page missing")
        } else {
            self.get_tagged(&map_path(unit, &object.generation), max)?
                .context("old map root missing")
        }
    }
    pub fn plan_ancestry_archive(
        &self,
        unit: &str,
        key: &dyn WireKey,
        target_pack_bytes: usize,
    ) -> Result<AncestryArchivePlan> {
        self.ensure_wire_key(key)?;
        let baseline = self.inspect_unit_retention(unit, key)?;
        ensure!(
            baseline.directory_format_version == 4 && baseline.generations.len() > 1,
            "ancestry staging requires complete gate4/root3 and old maps"
        );
        ensure!(
            target_pack_bytes > ENVELOPE_OVERHEAD && target_pack_bytes <= MAX_CONTAINER_BYTES,
            "invalid archive pack cap"
        );
        let mut sources = Vec::new();
        for g in baseline.generations.iter().skip(1) {
            let list = std::iter::once((None, &g.plaintext_sha256, g.root_ciphertext_bytes)).chain(
                g.pages
                    .iter()
                    .map(|p| (Some(p.index), &p.plaintext_sha256, p.ciphertext_bytes)),
            );
            for (page, hash, len) in list {
                ensure!(
                    sources.len() < ARCHIVE_MAX_OBJECTS,
                    "archive old source limit exceeded"
                );
                let object = AncestryObjectKey {
                    generation: g.generation.clone(),
                    page,
                };
                let (bytes, tag) = self.tagged_ancestry_source(unit, &object, len as usize)?;
                let source = AncestryArchiveSource {
                    object,
                    plaintext_sha256: hash.clone(),
                    ciphertext_sha256: sha(&bytes),
                    ciphertext_bytes: len,
                    source_etag: tag,
                };
                verify_source_bytes(unit, &source, key, &bytes)?;
                sources.push(source);
            }
        }
        let p = AncestryArchivePlan {
            archive_format_version: ARCHIVE_FORMAT,
            archive_id: Uuid::new_v4().to_string(),
            baseline,
            target_pack_bytes,
            sources,
        };
        validate_archive_plan(&p)?;
        self.check_archive_heads(&p, key, false)?;
        Ok(p)
    }
    fn check_archive_heads(
        &self,
        p: &AncestryArchivePlan,
        key: &dyn WireKey,
        allow_absent_catalog: bool,
    ) -> Result<()> {
        let b = &p.baseline;
        ensure!(
            b.server_sha256 == sha(self.base.as_str().as_bytes()),
            "archive belongs to another server"
        );
        let (d, dt) = self
            .get_head_at(&b.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("directory HEAD absent")?;
        let (s, st) = self
            .get_head_at(&b.unit_id, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("storage HEAD absent")?;
        let catalog = self.gate_catalog_ref(key)?;
        ensure!(
            d.format_version == b.directory_format_version
                && d.plan_id.as_deref() == Some(b.directory_plan_id.as_str())
                && d.manifest_sha256.as_deref() == Some(b.directory_manifest_sha256.as_str())
                && dt == b.directory_etag
                && s.plan_id.as_deref() == Some(b.storage_generation.as_str())
                && s.manifest_sha256.as_deref() == Some(b.storage_map_sha256.as_str())
                && st == b.storage_etag
                && (catalog == b.catalog_head || (allow_absent_catalog && catalog.is_none())),
            "archive reviewed heads changed; stage/verify exact baseline refused"
        );
        Ok(())
    }
    fn read_ancestry_index(
        &self,
        unit: &str,
        archive: &str,
        key: &dyn WireKey,
    ) -> Result<Option<(AncestryArchiveIndex, Vec<u8>, usize, String, String)>> {
        validate_unit(unit)?;
        validate_plan(archive)?;
        let Some((wire, tag)) = self.get_tagged(
            &index_path(unit, archive),
            ARCHIVE_INDEX_MAX + ENVELOPE_OVERHEAD,
        )?
        else {
            return Ok(None);
        };
        let plain = unseal(key, &archive_aad(unit, archive, "index"), &wire)?;
        let idx: AncestryArchiveIndex = serde_json::from_slice(&plain)?;
        validate_archive_index(&idx)?;
        ensure!(
            idx.plan.baseline.unit_id == unit && idx.plan.archive_id == archive,
            "archive index identity mismatch"
        );
        Ok(Some((idx, plain, wire.len(), sha(&wire), tag)))
    }
    fn read_ancestry_pack(
        &self,
        index: &AncestryArchiveIndex,
        p: &AncestryArchivePack,
        key: &dyn WireKey,
    ) -> Result<Vec<u8>> {
        let unit = &index.plan.baseline.unit_id;
        let archive = &index.plan.archive_id;
        let name = pack_name(p.first_source, p.end_source);
        let (wire, tag) = self
            .get_tagged(
                &pack_path(unit, archive, &name),
                p.ciphertext_bytes as usize,
            )?
            .context("archive pack missing")?;
        ensure!(
            tag == p.etag
                && wire.len() as u64 == p.ciphertext_bytes
                && sha(&wire) == p.ciphertext_sha256,
            "archive pack ciphertext/validator differs"
        );
        let plain = unseal_owned(key, &archive_aad(unit, archive, &name), wire)?;
        validate_pack_plain(index, p, key, &plain)?;
        Ok(plain)
    }
    // A stable reviewed UUID and deterministic pack ranges are a resumable
    // immutable transaction identity. On 413 split only between complete old
    // ciphertext objects. Never replace an existing immutable candidate.
    fn stage_ancestry_range(
        &self,
        p: &AncestryArchivePlan,
        key: &dyn WireKey,
        first: usize,
        end: usize,
        out: &mut Vec<AncestryArchivePack>,
    ) -> Result<()> {
        let unit = &p.baseline.unit_id;
        let archive = &p.archive_id;
        let expected = p.sources[first..end].iter().try_fold(0usize, |n, s| {
            n.checked_add(s.ciphertext_bytes as usize)
                .context("archive batch overflow")
        })?;
        ensure!(
            expected + ENVELOPE_OVERHEAD <= p.target_pack_bytes,
            "archive pack exceeds cap"
        );
        let mut data = Vec::new();
        data.try_reserve_exact(expected)
            .context("allocate bounded ancestry pack")?;
        for s in &p.sources[first..end] {
            let (bytes, tag) =
                self.tagged_ancestry_source(unit, &s.object, s.ciphertext_bytes as usize)?;
            ensure!(
                tag == s.source_etag,
                "reviewed original root/page ETag changed"
            );
            verify_source_bytes(unit, s, key, &bytes)?;
            data.extend_from_slice(&bytes);
        }
        ensure!(
            data.len() + ENVELOPE_OVERHEAD <= p.target_pack_bytes,
            "archive pack exceeds cap"
        );
        let name = pack_name(first, end);
        match self.put_immutable(
            &pack_path(unit, archive, &name),
            &archive_aad(unit, archive, &name),
            &data,
            key,
        ) {
            Ok(()) => {}
            Err(PartFailure::TooLarge) if end - first > 1 => {
                let mid = first + (end - first) / 2;
                drop(data);
                self.stage_ancestry_range(p, key, first, mid, out)?;
                self.stage_ancestry_range(p, key, mid, end, out)?;
                return Ok(());
            }
            Err(PartFailure::TooLarge) => {
                bail!("single root/page archive pack rejected by provider; original retained")
            }
            Err(PartFailure::Collision) => {
                bail!("immutable archive pack collision; originals retained")
            }
            Err(PartFailure::Other(e)) => return Err(e),
        }
        let plaintext_sha256 = sha(&data);
        let len = data.len();
        drop(data);
        let (wire, tag) = self
            .get_tagged(&pack_path(unit, archive, &name), len + ENVELOPE_OVERHEAD)?
            .context("archive pack missing after upload")?;
        let ciphertext_sha256 = sha(&wire);
        let ciphertext_bytes = wire.len() as u64;
        let plain = unseal_owned(key, &archive_aad(unit, archive, &name), wire)?;
        ensure!(
            plain.len() == len && sha(&plain) == plaintext_sha256,
            "archive pack readback differs"
        );
        out.push(AncestryArchivePack {
            first_source: first,
            end_source: end,
            plaintext_sha256,
            ciphertext_sha256,
            ciphertext_bytes,
            etag: tag,
        });
        Ok(())
    }
    pub fn stage_ancestry_archive(
        &self,
        p: &AncestryArchivePlan,
        key: &dyn WireKey,
    ) -> Result<AncestryArchiveReport> {
        self.ensure_wire_key(key)?;
        validate_archive_plan(p)?;
        self.check_archive_heads(p, key, false)?;
        let unit = &p.baseline.unit_id;
        let archive = &p.archive_id;
        if let Some((old, _, _, _, _)) = self.read_ancestry_index(unit, archive, key)? {
            ensure!(
                old.plan == *p,
                "archive candidate already staged with another reviewed plan"
            );
            return self.verify_ancestry_archive(unit, archive, key);
        }
        ensure!(
            self.inspect_unit_retention(unit, key)? == p.baseline,
            "reviewed retention proof changed"
        );
        // Capability probe tests immutable conditional creates before touching
        // candidate paths. Does not touch authoritatively published objects.
        self.probe_webdav_write_capabilities()?;
        for path in [
            &["units", unit, "storage", "ancestry-staging"][..],
            &["units", unit, "storage", "ancestry-staging", "v1"][..],
            &archive_root(unit, archive)[..],
            &[
                "units",
                unit,
                "storage",
                "ancestry-staging",
                "v1",
                archive,
                "packs",
            ][..],
        ] {
            self.mkcol(path)?;
        }
        let mut packs = Vec::new();
        let mut first = 0usize;
        while first < p.sources.len() {
            let mut end = first;
            let mut size = ENVELOPE_OVERHEAD;
            while end < p.sources.len()
                && size + p.sources[end].ciphertext_bytes as usize <= p.target_pack_bytes
            {
                size += p.sources[end].ciphertext_bytes as usize;
                end += 1;
            }
            ensure!(end > first, "archive source cannot fit target cap");
            self.stage_ancestry_range(p, key, first, end, &mut packs)?;
            first = end;
        }
        let index = AncestryArchiveIndex {
            format_version: ARCHIVE_FORMAT,
            plan: p.clone(),
            packs,
        };
        validate_archive_index(&index)?;
        // Explicit candidate proof solely through copied historical bytes
        // before writing an immutable index. No authoritative publication.
        let verified = self.verify_ancestry_index_contents(&index, key, false)?;
        ensure!(
            verified == p.baseline,
            "staged ancestry proof differs from exact reviewed original history"
        );
        self.check_archive_heads(p, key, false)?;
        let plain = serde_json::to_vec(&index)?;
        ensure!(
            plain.len() <= ARCHIVE_INDEX_MAX,
            "archive index exceeds bound"
        );
        self.put_immutable(
            &index_path(unit, archive),
            &archive_aad(unit, archive, "index"),
            &plain,
            key,
        )
        .map_err(|e| anyhow!("immutable staged index write failed: {e:?}"))?;
        self.verify_ancestry_archive(unit, archive, key)
    }
    fn verify_ancestry_index_contents(
        &self,
        index: &AncestryArchiveIndex,
        key: &dyn WireKey,
        allow_absent_catalog: bool,
    ) -> Result<UnitRetentionProof> {
        validate_archive_index(index)?;
        self.check_archive_heads(&index.plan, key, allow_absent_catalog)?;
        // Verify all pack bytes and all slots independently. Do not fall back
        // to old source paths; ordinary current map remains on original path.
        let mut locators = BTreeMap::new();
        for (pack_idx, pack) in index.packs.iter().enumerate() {
            self.read_ancestry_pack(index, pack, key)?;
            let mut offset = 0usize;
            for source in &index.plan.sources[pack.first_source..pack.end_source] {
                ensure!(
                    locators
                        .insert(
                            source.object.clone(),
                            (pack_idx, offset, source.ciphertext_bytes as usize)
                        )
                        .is_none(),
                    "duplicate archive locator"
                );
                offset += source.ciphertext_bytes as usize;
            }
        }
        let current = &index.plan.baseline.storage_generation;
        let unit = &index.plan.baseline.unit_id;
        // Single-pack cache keeps peak bytes bounded; exact archive reads
        // need not issue many tiny Range requests.
        let mut cache: Option<(usize, Vec<u8>)> = None;
        let proof =
            self.inspect_unit_retention_using(unit, key, &mut |generation, page, max| {
                if generation == current {
                    return self.read_map_ciphertext(unit, generation, page, max);
                }
                let object = AncestryObjectKey {
                    generation: generation.into(),
                    page,
                };
                let (idx, start, len) = *locators
                    .get(&object)
                    .context("historical object absent from authenticated staged archive")?;
                ensure!(
                    len <= max,
                    "archived source exceeds historical loader bound"
                );
                if cache.as_ref().is_none_or(|c| c.0 != idx) {
                    cache = Some((idx, self.read_ancestry_pack(index, &index.packs[idx], key)?));
                }
                Ok(cache
                    .as_ref()
                    .unwrap()
                    .1
                    .get(start..start + len)
                    .context("archive locator beyond pack")?
                    .to_vec())
            })?;
        let mut expected = index.plan.baseline.clone();
        if allow_absent_catalog && proof.catalog_head.is_none() {
            expected.catalog_head = None;
            expected.catalog_pins.clear();
        }
        ensure!(
            proof == expected,
            "archived complete independent history differs from reviewed baseline"
        );
        self.check_archive_heads(&index.plan, key, allow_absent_catalog)?;
        Ok(proof)
    }
    pub fn verify_ancestry_archive(
        &self,
        unit: &str,
        archive: &str,
        key: &dyn WireKey,
    ) -> Result<AncestryArchiveReport> {
        self.ensure_wire_key(key)?;
        let (index, plain, index_bytes, _, _) = self
            .read_ancestry_index(unit, archive, key)?
            .context("immutable staged archive index missing/incomplete")?;
        let proof = self.verify_ancestry_index_contents(&index, key, true)?;
        Ok(AncestryArchiveReport {
            archive_format_version: ARCHIVE_FORMAT,
            archive_id: archive.into(),
            unit_id: unit.into(),
            reviewed_plan_sha256: sha(&serde_json::to_vec(&index.plan)?),
            index_plaintext_sha256: sha(&plain),
            archive_old_sources: index.plan.sources.len(),
            archive_old_source_ciphertext_bytes: index
                .plan
                .sources
                .iter()
                .map(|s| s.ciphertext_bytes)
                .sum(),
            archive_pack_files: index.packs.len(),
            archive_index_files: 1,
            archive_known_ciphertext_bytes: index_bytes as u64
                + index.packs.iter().map(|p| p.ciphertext_bytes).sum::<u64>(),
            verified_history_generations: proof.generations.len(),
            verified_revisions: proof.verified_revisions,
            verified_logical_objects: proof.verified_logical_objects,
            verified_logical_inventory_sha256: proof.verified_logical_inventory_sha256,
            current_catalog_verified: proof
                .catalog_head
                .as_ref()
                .is_some_and(|h| h.catalog_id.is_some()),
            live_published: false,
            deleted_objects: 0,
            unknown_unpublished_objects_not_classified: true,
        })
    }
}

impl DavClient {
    fn read_index_and_reference(
        &self,
        unit: &str,
        archive: &str,
        key: &dyn WireKey,
    ) -> Result<(AncestryArchiveIndex, LiveAncestryArchiveRef)> {
        let (idx, plain, wire_len, wire_hash, tag) = self
            .read_ancestry_index(unit, archive, key)?
            .context("authenticated live ancestry index missing")?;
        let link = LiveAncestryArchiveRef {
            archive_id: archive.into(),
            index_plaintext_sha256: sha(&plain),
            index_ciphertext_sha256: wire_hash,
            index_wire_bytes: wire_len as u64,
            index_etag: tag,
            archived_baseline_generation: idx.plan.baseline.storage_generation.clone(),
            archived_baseline_map_sha256: idx.plan.baseline.storage_map_sha256.clone(),
        };
        link.validate()?;
        Ok((idx, link))
    }
    fn read_live_index(
        &self,
        unit: &str,
        link: &LiveAncestryArchiveRef,
        key: &dyn WireKey,
    ) -> Result<AncestryArchiveIndex> {
        link.validate()?;
        let (idx, actual) = self.read_index_and_reference(unit, &link.archive_id, key)?;
        ensure!(
            &actual == link,
            "live root4 index validator or exact digest differs"
        );
        Ok(idx)
    }
    // Ordinary gate5 readers authenticate every linked pack and all original
    // inner ciphertexts. No fallback to original paths for corrupted packs.
    // This deliberately prioritizes correctness over unmeasured large-archive
    // latency; a later authenticated validation receipt may optimize reads.
    pub(in crate::relocation) fn verify_live_archive_dependency(
        &self,
        map: &StorageMap,
        key: &dyn WireKey,
    ) -> Result<()> {
        let Some(link) = &map.live_ancestry else {
            return Ok(());
        };
        let idx = self.read_live_index(&map.unit_id, link, key)?;
        for pack in &idx.packs {
            self.read_ancestry_pack(&idx, pack, key)?;
        }
        Ok(())
    }
    pub(super) fn inspect_live_ancestry_retention(
        &self,
        unit: &str,
        key: &dyn WireKey,
        allow_partial: bool,
    ) -> Result<UnitRetentionProof> {
        let (head, _) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("live storage HEAD absent")?;
        let map = self.read_storage_map_using(unit, &head, key, &mut |g, p, m| {
            self.read_map_ciphertext(unit, g, p, m)
        })?;
        let link = map
            .live_ancestry
            .as_ref()
            .context("live root4 ancestry link missing")?;
        let idx = self.read_live_index(unit, link, key)?;
        let archived = &idx.plan.baseline.generations;
        let archived_generations = archived
            .iter()
            .skip(1)
            .map(|g| g.generation.as_str())
            .collect::<BTreeSet<_>>();
        let mut locators = BTreeMap::new();
        let mut spool = VerifiedSpool::default();
        let mut packed_slots = BTreeMap::new();
        for (pack_idx, pack) in idx.packs.iter().enumerate() {
            // This is inner source ciphertext after the complete outer pack
            // strong ETag, wire SHA, AEAD, plaintext digest and every inner
            // source digest/AAD have been authenticated. No plaintext map
            // contents or archive decryption keys enter temporary storage.
            let inner = self.read_ancestry_pack(&idx, pack, key)?;
            if let Some(slot) = spool.append(&inner) {
                packed_slots.insert(pack_idx, slot);
            }
            let mut offset = 0;
            for (source_idx, src) in idx
                .plan
                .sources
                .iter()
                .enumerate()
                .take(pack.end_source)
                .skip(pack.first_source)
            {
                ensure!(
                    locators
                        .insert(
                            src.object.clone(),
                            (pack_idx, offset, src.ciphertext_bytes as usize, source_idx)
                        )
                        .is_none(),
                    "duplicate live archive source locator"
                );
                offset += src.ciphertext_bytes as usize;
            }
        }
        let mut cache: Option<(usize, Vec<u8>)> = None;
        let mut proof = self.inspect_unit_retention_with_gate(
            unit,
            key,
            &mut |g, p, max| {
                if !archived_generations.contains(g) {
                    return self.read_map_ciphertext(unit, g, p, max);
                }
                let object = AncestryObjectKey {
                    generation: g.into(),
                    page: p,
                };
                let (pack, start, len, source_idx) = *locators
                    .get(&object)
                    .context("historical map/page missing in exact live archive")?;
                ensure!(len <= max, "archived original exceeds historical map bound");
                if let Some(slot) = packed_slots.get(&pack).copied() {
                    return spool.read_checked(
                        slot,
                        start as u64,
                        len,
                        &idx.plan.sources[source_idx].ciphertext_sha256,
                    );
                }
                if cache.as_ref().is_none_or(|c| c.0 != pack) {
                    cache = Some((pack, self.read_ancestry_pack(&idx, &idx.packs[pack], key)?));
                }
                Ok(cache
                    .as_ref()
                    .unwrap()
                    .1
                    .get(start..start + len)
                    .context("live archive slice outside pack")?
                    .to_vec())
            },
            allow_partial,
        )?;
        // Exact old suffix includes the unarchived root3 baseline and every
        // root/page ancestor. A link to an unrelated archive cannot pass.
        ensure!(
            proof.generations.len() > archived.len()
                && proof.generations[proof.generations.len() - archived.len()..] == archived[..],
            "live archive does not cover exact committed old ancestry suffix"
        );
        ensure!(
            proof.storage_generation == map.generation
                && proof.storage_map_sha256
                    == head
                        .manifest_sha256
                        .clone()
                        .context("missing root4 digest")?,
            "storage head changed during live ancestry proof"
        );
        let mut present = 0;
        let mut present_bytes = 0u64;
        for source in &idx.plan.sources {
            let object = &source.object;
            let original = if let Some(p) = object.page {
                let name = format!("{p:08}.enc");
                self.get_tagged(
                    &page_path(unit, &object.generation, &name),
                    source.ciphertext_bytes as usize,
                )?
            } else {
                self.get_tagged(
                    &map_path(unit, &object.generation),
                    source.ciphertext_bytes as usize,
                )?
            };
            if let Some((bytes, tag)) = original {
                ensure!(
                    tag == source.source_etag,
                    "remaining original ancestry validator differs"
                );
                verify_source_bytes(unit, source, key, &bytes)?;
                present += 1;
                present_bytes += source.ciphertext_bytes;
            }
        }
        // Full pack/index authentication above is mandatory; recheck
        // their exact strong validators/lengths before the final head guard.
        self.check_retained_physical_head(
            &index_path(unit, &link.archive_id),
            link.index_wire_bytes,
            &link.index_etag,
        )?;
        for pack in &idx.packs {
            let name = pack_name(pack.first_source, pack.end_source);
            self.check_retained_physical_head(
                &pack_path(unit, &link.archive_id, &name),
                pack.ciphertext_bytes,
                &pack.etag,
            )?;
        }
        let source_bytes = idx
            .plan
            .sources
            .iter()
            .map(|v| v.ciphertext_bytes)
            .sum::<u64>();
        let archive_files = idx.packs.len() + 1;
        let archive_bytes =
            link.index_wire_bytes + idx.packs.iter().map(|v| v.ciphertext_bytes).sum::<u64>();
        // Low-level proof counts each logical old root/page as an object.
        // Replace archived paths with physically verified archive objects
        // and remaining original copies to keep the reported scope truthful.
        proof.retained_map_and_target_files = proof
            .retained_map_and_target_files
            .checked_sub(idx.plan.sources.len())
            .context("live ancestry count mismatch")?
            + present
            + archive_files;
        proof.retained_map_and_target_ciphertext_bytes = proof
            .retained_map_and_target_ciphertext_bytes
            .checked_sub(source_bytes)
            .context("live ancestry bytes mismatch")?
            + present_bytes
            + archive_bytes;
        proof.live_archive = Some(LiveAncestryRetention {
            archive: link.clone(),
            archived_source_objects: idx.plan.sources.len(),
            archived_source_ciphertext_bytes: source_bytes,
            exact_originals_present: present,
            exact_originals_missing: idx.plan.sources.len() - present,
            archive_physical_files: archive_files,
            archive_physical_ciphertext_bytes: archive_bytes,
        });
        ensure!(
            self.get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
                .is_some_and(|(h, t)| h == head && t == proof.storage_etag)
                && self
                    .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                    .is_some_and(|(h, t)| h.format_version == proof.directory_format_version
                        && h.plan_id.as_deref() == Some(proof.directory_plan_id.as_str())
                        && h.manifest_sha256.as_deref()
                            == Some(proof.directory_manifest_sha256.as_str())
                        && t == proof.directory_etag)
                && self.gate_catalog_ref(key)? == proof.catalog_head,
            "live heads advanced after physical proof"
        );
        Ok(proof)
    }
}

/// Durable reviewed root4 publication identity. Save this JSON before
/// execution. A fresh partial-gate repair independently reconstructs the
/// same immutable candidate without needing a local migration journal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LiveAncestryActivationPlan {
    pub activation_format_version: u32,
    pub unit_id: String,
    pub server_sha256: String,
    pub archive: LiveAncestryArchiveRef,
    pub directory_plan_id: String,
    pub directory_manifest_sha256: String,
    pub directory_etag: String,
    pub catalog_head: Option<DirectGateCatalogRef>,
    pub predecessor_storage_generation: String,
    pub predecessor_storage_sha256: String,
    pub predecessor_storage_etag: String,
    pub candidate_generation: String,
    pub candidate_map_sha256: String,
    pub repair_storage_etag: Option<String>,
    pub verified_revisions: usize,
    pub verified_logical_inventory_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveAncestryActivationReport {
    pub unit_id: String,
    pub archive: LiveAncestryArchiveRef,
    pub directory_format_version: u32,
    pub storage_map_format_version: u32,
    pub directory_etag: String,
    pub storage_generation: String,
    pub storage_map_sha256: String,
    pub storage_etag: String,
    pub root_and_page_files: usize,
    pub root_and_page_ciphertext_bytes: u64,
    pub verified_history_generations: usize,
    pub verified_revisions: usize,
    pub verified_logical_objects: usize,
    pub verified_logical_inventory_sha256: String,
    pub exact_archived_originals_retained: usize,
    pub resumed: bool,
    pub already_completed: bool,
    pub live_published: bool,
    pub deleted_objects: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivationState {
    Unpublished,
    Partial,
    Complete,
}

impl DavClient {
    fn verify_ancestry_originals(
        &self,
        idx: &AncestryArchiveIndex,
        key: &dyn WireKey,
    ) -> Result<()> {
        let unit = &idx.plan.baseline.unit_id;
        for src in &idx.plan.sources {
            let (bytes, tag) =
                self.tagged_ancestry_source(unit, &src.object, src.ciphertext_bytes as usize)?;
            ensure!(
                tag == src.source_etag,
                "activation original ancestry validator changed"
            );
            verify_source_bytes(unit, src, key, &bytes)?;
        }
        Ok(())
    }
    fn build_live_activation_map(
        &self,
        idx: &AncestryArchiveIndex,
        link: &LiveAncestryArchiveRef,
        generation: &str,
        key: &dyn WireKey,
    ) -> Result<StorageMap> {
        validate_plan(generation)?;
        let b = &idx.plan.baseline;
        let mut map = self.read_storage_map(
            &b.unit_id,
            &Head {
                format_version: 1,
                plan_id: Some(b.storage_generation.clone()),
                manifest_sha256: Some(b.storage_map_sha256.clone()),
            },
            key,
        )?;
        ensure!(
            map.format_version == 3
                && map.generation == link.archived_baseline_generation
                && b.storage_map_sha256 == link.archived_baseline_map_sha256,
            "activation predecessor not exact root3"
        );
        map.format_version = 4;
        map.parent_generation = Some(b.storage_generation.clone());
        map.parent_sha256 = Some(b.storage_map_sha256.clone());
        map.generation = generation.into();
        map.based_on_directory_plan = b.directory_plan_id.clone();
        map.based_on_directory_sha256 = b.directory_manifest_sha256.clone();
        map.live_ancestry = Some(link.clone());
        map.validate(&b.unit_id, generation)?;
        Ok(map)
    }
    fn activation_plan_for_index(
        &self,
        idx: &AncestryArchiveIndex,
        link: LiveAncestryArchiveRef,
        generation: String,
        catalog: Option<DirectGateCatalogRef>,
        repair_etag: Option<String>,
        key: &dyn WireKey,
    ) -> Result<LiveAncestryActivationPlan> {
        let b = &idx.plan.baseline;
        let map = self.build_live_activation_map(idx, &link, &generation, key)?;
        let (root, _) = encode_paged_map(&map)?;
        Ok(LiveAncestryActivationPlan {
            activation_format_version: 1,
            unit_id: b.unit_id.clone(),
            server_sha256: sha(self.base.as_str().as_bytes()),
            archive: link,
            directory_plan_id: b.directory_plan_id.clone(),
            directory_manifest_sha256: b.directory_manifest_sha256.clone(),
            directory_etag: b.directory_etag.clone(),
            catalog_head: catalog,
            predecessor_storage_generation: b.storage_generation.clone(),
            predecessor_storage_sha256: b.storage_map_sha256.clone(),
            predecessor_storage_etag: b.storage_etag.clone(),
            candidate_generation: generation,
            candidate_map_sha256: sha(&root),
            repair_storage_etag: repair_etag,
            verified_revisions: b.verified_revisions,
            verified_logical_inventory_sha256: b.verified_logical_inventory_sha256.clone(),
        })
    }
    fn activation_expected(
        &self,
        p: &LiveAncestryActivationPlan,
        key: &dyn WireKey,
    ) -> Result<(AncestryArchiveIndex, StorageMap, Vec<u8>, Vec<Vec<u8>>)> {
        ensure!(
            p.activation_format_version == 1
                && p.server_sha256 == sha(self.base.as_str().as_bytes()),
            "unsupported or foreign activation plan"
        );
        validate_unit(&p.unit_id)?;
        p.archive.validate()?;
        if let Some(t) = &p.repair_storage_etag {
            strong_tag(t)?;
        }
        let idx = self.read_live_index(&p.unit_id, &p.archive, key)?;
        let expected = self.activation_plan_for_index(
            &idx,
            p.archive.clone(),
            p.candidate_generation.clone(),
            p.catalog_head.clone(),
            p.repair_storage_etag.clone(),
            key,
        )?;
        ensure!(
            &expected == p,
            "activation reviewed plan modified or invalid"
        );
        if p.repair_storage_etag.is_none() {
            ensure!(
                p.catalog_head == idx.plan.baseline.catalog_head
                    && p.server_sha256 == idx.plan.baseline.server_sha256,
                "activation must review staged exact server/Catalog baseline"
            );
        }
        let candidate =
            self.build_live_activation_map(&idx, &p.archive, &p.candidate_generation, key)?;
        let (root, pages) = encode_paged_map(&candidate)?;
        Ok((idx, candidate, root, pages))
    }
    fn current_activation_state(
        &self,
        p: &LiveAncestryActivationPlan,
        key: &dyn WireKey,
    ) -> Result<(ActivationState, Head, String, Head, String)> {
        let (d, dt) = self
            .get_head_at(&p.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
            .context("activation directory HEAD missing")?;
        let (s, st) = self
            .get_head_at(&p.unit_id, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("activation storage HEAD missing")?;
        strong_tag(&dt)?;
        strong_tag(&st)?;
        ensure!(
            d.plan_id.as_deref() == Some(p.directory_plan_id.as_str())
                && d.manifest_sha256.as_deref() == Some(p.directory_manifest_sha256.as_str())
                && self.gate_catalog_ref(key)? == p.catalog_head,
            "activation directory or Catalog review stale"
        );
        let matches_prior = s.plan_id.as_deref() == Some(p.predecessor_storage_generation.as_str())
            && s.manifest_sha256.as_deref() == Some(p.predecessor_storage_sha256.as_str());
        let matches_candidate = s.plan_id.as_deref() == Some(p.candidate_generation.as_str())
            && s.manifest_sha256.as_deref() == Some(p.candidate_map_sha256.as_str());
        let state = if matches_prior
            && d.format_version == 4
            && dt == p.directory_etag
            && st == p.predecessor_storage_etag
            && p.repair_storage_etag.is_none()
        {
            ActivationState::Unpublished
        } else if matches_candidate && p.repair_storage_etag.as_ref().is_none_or(|t| t == &st) {
            if d.format_version == 4 && dt == p.directory_etag {
                ActivationState::Partial
            } else if d.format_version == 5 && dt != p.directory_etag {
                ActivationState::Complete
            } else {
                bail!("activation candidate directory gate/validator differs")
            }
        } else {
            bail!("activation storage reviewed pointer changed")
        };
        Ok((state, d, dt, s, st))
    }
    fn check_activation_proof(
        &self,
        p: &LiveAncestryActivationPlan,
        idx: &AncestryArchiveIndex,
        state: ActivationState,
        key: &dyn WireKey,
    ) -> Result<UnitRetentionProof> {
        let proof = if state == ActivationState::Unpublished {
            self.verify_ancestry_index_contents(idx, key, false)?
        } else {
            self.inspect_live_ancestry_retention(
                &p.unit_id,
                key,
                state == ActivationState::Partial,
            )?
        };
        let b = &idx.plan.baseline;
        ensure!(
            proof.directory_plan_id == p.directory_plan_id
                && proof.directory_manifest_sha256 == p.directory_manifest_sha256
                && proof.verified_revisions == b.verified_revisions
                && proof.verified_logical_inventory_sha256 == b.verified_logical_inventory_sha256
                && proof.catalog_head == p.catalog_head,
            "activation exact unit/history/Catalog proof differs"
        );
        // A fresh gate-only repair can review an advanced Catalog chain
        // only if every stage-time committed catalog ancestor/pin remains
        // authenticated in its ancestry. An absent previously known Catalog
        // cannot authorize a migration, although ordinary recovery is allowed.
        ensure!(
            b.catalog_pins
                .iter()
                .all(|old| proof.catalog_pins.contains(old)),
            "activation lost prior committed Catalog pin history"
        );
        self.verify_ancestry_originals(idx, key)?;
        if let Some(live) = &proof.live_archive {
            ensure!(
                live.exact_originals_missing == 0,
                "activation original ancestry copies must still exist"
            );
        }
        ensure!(
            self.current_activation_state(p, key)?.0 == state,
            "activation heads changed during full proof"
        );
        Ok(proof)
    }
    pub fn plan_live_ancestry_activation(
        &self,
        unit: &str,
        archive_id: &str,
        key: &dyn WireKey,
    ) -> Result<LiveAncestryActivationPlan> {
        self.ensure_wire_key(key)?;
        let (idx, link) = self.read_index_and_reference(unit, archive_id, key)?;
        ensure!(
            idx.plan.baseline.server_sha256 == sha(self.base.as_str().as_bytes()),
            "staged plan belongs to a different server"
        );
        let p = self.activation_plan_for_index(
            &idx,
            link,
            Uuid::new_v4().to_string(),
            idx.plan.baseline.catalog_head.clone(),
            None,
            key,
        )?;
        ensure!(
            self.current_activation_state(&p, key)?.0 == ActivationState::Unpublished,
            "live activation requires exact staged gate4/root3"
        );
        self.check_activation_proof(&p, &idx, ActivationState::Unpublished, key)?;
        Ok(p)
    }
    /// Fresh repair after root4 publication and loss of the original reviewed
    /// JSON. Authenticated immutable archive index + exact root3 parent +
    /// deterministic root4 candidate + all originals prove only the missing
    /// directory gate can be advanced.
    pub fn plan_live_ancestry_gate_repair(
        &self,
        unit: &str,
        key: &dyn WireKey,
    ) -> Result<LiveAncestryActivationPlan> {
        self.ensure_wire_key(key)?;
        validate_unit(unit)?;
        let (head, tag) = self
            .get_head_at(unit, key, STORAGE_HEAD, STORAGE_CONTEXT)?
            .context("repair storage HEAD missing")?;
        let map = self.read_storage_map(unit, &head, key)?;
        let link = map
            .live_ancestry
            .clone()
            .context("repair requires root4 live ancestry")?;
        let idx = self.read_live_index(unit, &link, key)?;
        let p = self.activation_plan_for_index(
            &idx,
            link,
            map.generation.clone(),
            self.gate_catalog_ref(key)?,
            Some(tag),
            key,
        )?;
        let (_, exact, _, _) = self.activation_expected(&p, key)?;
        ensure!(
            map == exact
                && head.manifest_sha256.as_deref() == Some(p.candidate_map_sha256.as_str())
                && self.current_activation_state(&p, key)?.0 == ActivationState::Partial,
            "repair requires exact incomplete root4/gate4; no generic gate rewrite"
        );
        self.check_activation_proof(&p, &idx, ActivationState::Partial, key)?;
        Ok(p)
    }
    pub fn execute_live_ancestry_activation(
        &self,
        p: &LiveAncestryActivationPlan,
        key: &dyn WireKey,
        old_clients_isolated: bool,
    ) -> Result<LiveAncestryActivationReport> {
        self.ensure_wire_key(key)?;
        ensure!(
            old_clients_isolated,
            "review old-client isolation before publishing root4/gate5"
        );
        let (idx, candidate, root, pages) = self.activation_expected(p, key)?;
        let unit = &p.unit_id;
        let initial = self.current_activation_state(p, key)?.0;
        self.check_activation_proof(p, &idx, initial, key)?;
        let next = Head {
            format_version: 1,
            plan_id: Some(p.candidate_generation.clone()),
            manifest_sha256: Some(p.candidate_map_sha256.clone()),
        };
        if initial == ActivationState::Unpublished {
            self.probe_webdav_write_capabilities()?;
            self.mkcol(&[
                "units",
                unit,
                "storage",
                "v3",
                "pages",
                &candidate.generation,
            ])?;
            for (i, body) in pages.iter().enumerate() {
                let name = format!("{i:08}.enc");
                self.put_immutable(
                    &page_path(unit, &candidate.generation, &name),
                    &page_aad(unit, &candidate.generation, i),
                    body,
                    key,
                )
                .map_err(|e| anyhow!("activation immutable page failed: {e:?}"))?;
            }
            self.put_immutable(
                &map_path(unit, &candidate.generation),
                &map_aad(unit, &candidate.generation),
                &root,
                key,
            )
            .map_err(|e| anyhow!("activation immutable root failed: {e:?}"))?;
        }
        ensure!(
            self.read_storage_map(unit, &next, key)? == candidate,
            "activation root4 candidate readback differs"
        );
        if initial != ActivationState::Complete {
            self.probe_webdav_write_capabilities()?;
            let dir_path = ["units", unit, DIR_HEAD];
            let token = self.lock_pointer(&dir_path)?;
            let result = (|| -> Result<()> {
                self.refresh_reclaim_lock(&dir_path, &token)?;
                let (state, _, _, _, st) = self.current_activation_state(p, key)?;
                ensure!(
                    state == initial,
                    "activation state advanced before conditional publication"
                );
                if state == ActivationState::Unpublished {
                    self.publish_at(unit, &st, &next, key, STORAGE_HEAD, STORAGE_CONTEXT)?;
                }
                // The newly published root4 remains immutable if this fails.
                // A restarted current client can prove only the missing gate.
                self.refresh_reclaim_lock(&dir_path, &token)?;
                let (state, dir, dt, stored, _) = self.current_activation_state(p, key)?;
                ensure!(
                    state == ActivationState::Partial && stored == next,
                    "root4 publication not exact before gate5"
                );
                // Revalidate archive bytes after publication before allowing
                // gate5, then refresh the lease and recheck all mutable heads.
                self.verify_live_archive_dependency(&candidate, key)?;
                self.refresh_reclaim_lock(&dir_path, &token)?;
                let (state2, dir2, dt2, stored2, _) = self.current_activation_state(p, key)?;
                ensure!(
                    state2 == ActivationState::Partial
                        && dir2 == dir
                        && dt2 == dt
                        && stored2 == next,
                    "gate5 baseline changed during archive verification"
                );
                let gate = Head {
                    format_version: 5,
                    plan_id: dir.plan_id,
                    manifest_sha256: dir.manifest_sha256,
                };
                let encoded = seal(key, &aad(unit, DIR_CONTEXT), &serde_json::to_vec(&gate)?)?;
                let response = self
                    .request(Method::PUT, &dir_path)?
                    .header(IF_MATCH, dt.as_str())
                    .header("If", format!("({token})"))
                    .body(encoded)
                    .send();
                if let Ok(ref r) = response {
                    ensure!(
                        r.status().is_success(),
                        "gate5 conditional publication failed: {}",
                        r.status()
                    );
                }
                ensure!(
                    self.get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
                        .is_some_and(|(h, _)| h == gate),
                    "gate5 publication unconfirmed; exact root4 retained"
                );
                Ok(())
            })();
            let release = self.unlock_pointer(&dir_path, &token);
            result?;
            release?;
        }
        let (state, _, dt, _, st) = self.current_activation_state(p, key)?;
        ensure!(
            state == ActivationState::Complete,
            "gate5 publication not confirmed"
        );
        let proof = self.check_activation_proof(p, &idx, state, key)?;
        let archived = proof
            .live_archive
            .as_ref()
            .context("live archive physical proof absent")?;
        Ok(LiveAncestryActivationReport {
            unit_id: unit.clone(),
            archive: p.archive.clone(),
            directory_format_version: 5,
            storage_map_format_version: 4,
            directory_etag: dt,
            storage_generation: candidate.generation.clone(),
            storage_map_sha256: p.candidate_map_sha256.clone(),
            storage_etag: st,
            root_and_page_files: 1 + pages.len(),
            root_and_page_ciphertext_bytes: (root.len() + ENVELOPE_OVERHEAD) as u64
                + pages
                    .iter()
                    .map(|v| (v.len() + ENVELOPE_OVERHEAD) as u64)
                    .sum::<u64>(),
            verified_history_generations: proof.generations.len(),
            verified_revisions: proof.verified_revisions,
            verified_logical_objects: proof.verified_logical_objects,
            verified_logical_inventory_sha256: proof.verified_logical_inventory_sha256,
            exact_archived_originals_retained: archived.exact_originals_present,
            resumed: initial != ActivationState::Unpublished,
            already_completed: initial == ActivationState::Complete,
            live_published: true,
            deleted_objects: 0,
        })
    }
}

#[path = "ancestry_reclaim.rs"]
mod ancestry_reclaim;
pub use ancestry_reclaim::{
    read_ancestry_reclaim_backup_plan, restore_ancestry_reclaim_backup,
    verify_ancestry_reclaim_backup, AncestryReclaimBackup, AncestryReclaimPlan,
    AncestryReclaimReport,
};
