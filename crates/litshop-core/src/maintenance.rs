//! Metadata editing, duplicate review/merge, verified directory snapshots and safe reader paths.
use super::*;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MetadataPatch {
    pub title: Option<String>,
    pub creators: Option<Vec<String>>,
    pub tags: Option<Vec<String>>,
    pub collections: Option<Vec<String>>,
    // Outer None: do not change; Some(None): clear; Some(Some(value)): set.
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub doi: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub date: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub publication: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub item_type: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub url: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "deserialize_patch_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub abstract_text: Option<Option<String>>,
    pub extra: Option<BTreeMap<String, String>>,
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
    pub add_collections: Vec<String>,
    pub remove_collections: Vec<String>,
    pub add_creators: Vec<String>,
    pub remove_creators: Vec<String>,
}
fn deserialize_patch_value<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataChange {
    pub id: String,
    pub expected_revision: u64,
    pub before_title: String,
    pub after_title: String,
    pub before: Metadata,
    pub after: Metadata,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct BatchMetadataReport {
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
    pub errors: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FacetKind {
    Tag,
    Collection,
    Creator,
}
impl FacetKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tag => "tag",
            Self::Collection => "collection",
            Self::Creator => "creator",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FacetValue {
    pub value: String,
    pub count: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub key: String,
    pub reason: String,
    pub candidates: Vec<ItemSummary>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergePreview {
    pub target: ItemSummary,
    pub sources: Vec<ItemSummary>,
    pub conflicts: BTreeMap<String, Vec<String>>,
    pub attachments: usize,
    pub notes: usize,
    pub annotations: usize,
    pub deltas: usize,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeReport {
    pub target_id: String,
    pub target_revision: u64,
    pub merged_sources: Vec<String>,
    pub already_merged: Vec<String>,
    pub tombstoned: Vec<String>,
    pub errors: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitDirectoryInfo {
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub files: Vec<StoredFile>,
}

fn normalized_list(
    existing: Vec<String>,
    add: &[String],
    remove: &[String],
) -> Result<Vec<String>> {
    let removed = remove
        .iter()
        .map(|x| x.trim().to_lowercase())
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for raw in existing.iter().chain(add.iter()) {
        let value = raw.trim();
        ensure!(
            !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control),
            "invalid metadata list value"
        );
        let key = value.to_lowercase();
        if !removed.contains(&key) && seen.insert(key) {
            result.push(value.to_owned());
        }
    }
    Ok(result)
}
fn edited(m: &UnitManifest, patch: &MetadataPatch) -> Result<(String, Metadata)> {
    let title = patch
        .title
        .as_ref()
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|| m.title.clone());
    ensure!(
        !title.is_empty() && title.len() <= 64 * 1024,
        "invalid title"
    );
    let mut data = m.metadata.clone();
    data.creators = normalized_list(
        patch.creators.clone().unwrap_or(data.creators),
        &patch.add_creators,
        &patch.remove_creators,
    )?;
    data.tags = normalized_list(
        patch.tags.clone().unwrap_or(data.tags),
        &patch.add_tags,
        &patch.remove_tags,
    )?;
    data.collections = normalized_list(
        patch.collections.clone().unwrap_or(data.collections),
        &patch.add_collections,
        &patch.remove_collections,
    )?;
    macro_rules! assign {($($field:ident),*)=>{$(if let Some(v)=&patch.$field{data.$field=v.clone();})*};}
    assign!(doi, date, publication, item_type, url, abstract_text);
    if let Some(extra) = &patch.extra {
        // Internal merge receipts must survive ordinary advanced metadata replacement.
        let receipts = data
            .extra
            .iter()
            .filter(|(k, _)| k.starts_with("lit.merge/"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>();
        ensure!(
            !extra.keys().any(|k| k.starts_with("lit.merge/")),
            "reserved metadata key"
        );
        data.extra = extra.clone();
        data.extra.extend(receipts);
    }
    Ok((title, data))
}
fn summary(m: &UnitManifest) -> ItemSummary {
    ItemSummary {
        id: m.id.clone(),
        title: m.title.clone(),
        revision: m.revision,
    }
}

impl Library {
    pub fn preview_metadata_patch(
        &self,
        id: &str,
        patch: &MetadataPatch,
    ) -> Result<MetadataChange> {
        let m = self.load(id)?;
        ensure!(!m.deleted, "item is deleted");
        let (title, data) = edited(&m, patch)?;
        Ok(MetadataChange {
            id: m.id,
            expected_revision: m.revision,
            before_title: m.title,
            after_title: title,
            before: m.metadata,
            after: data,
        })
    }
    pub fn apply_metadata_patch(&mut self, id: &str, patch: &MetadataPatch) -> Result<bool> {
        let change = self.preview_metadata_patch(id, patch)?;
        self.apply_metadata_change(&change)
    }
    pub fn apply_metadata_change(&mut self, change: &MetadataChange) -> Result<bool> {
        let mut m = self.load(&change.id)?;
        ensure!(
            !m.deleted
                && m.revision == change.expected_revision
                && m.title == change.before_title
                && m.metadata == change.before,
            "metadata preview is stale"
        );
        if m.title == change.after_title && m.metadata == change.after {
            return Ok(false);
        }
        ensure!(!change.after_title.trim().is_empty(), "empty title");
        // Reject tampered preview manipulating reserved receipts.
        let receipt_subset = |d: &Metadata| -> BTreeMap<String, String> {
            d.extra
                .iter()
                .filter(|(k, _)| k.starts_with("lit.merge/"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        ensure!(
            receipt_subset(&change.before) == receipt_subset(&change.after),
            "merge receipt metadata is reserved"
        );
        m.title = change.after_title.clone();
        m.metadata = change.after.clone();
        self.commit(m)?;
        Ok(true)
    }
    pub fn preview_metadata_batch(
        &self,
        ids: &[String],
        patch: &MetadataPatch,
    ) -> Result<Vec<MetadataChange>> {
        let mut unique = BTreeSet::new();
        let mut changes = Vec::new();
        for id in ids {
            if unique.insert(id) {
                changes.push(self.preview_metadata_patch(id, patch)?);
            }
        }
        Ok(changes)
    }
    /// All previews are validated first; units commit independently, and failures are
    /// reported per unit. A completed revision is never erased to roll back a batch.
    pub fn apply_metadata_batch(
        &mut self,
        changes: &[MetadataChange],
    ) -> Result<BatchMetadataReport> {
        let mut ids = BTreeSet::new();
        for change in changes {
            ensure!(ids.insert(&change.id), "duplicate ID in batch");
            let m = self.load(&change.id)?;
            ensure!(
                !m.deleted
                    && m.revision == change.expected_revision
                    && m.title == change.before_title
                    && m.metadata == change.before,
                "stale batch metadata preview for {}",
                change.id
            );
        }
        let mut report = BatchMetadataReport::default();
        for change in changes {
            match self.apply_metadata_change(change) {
                Ok(true) => report.changed.push(change.id.clone()),
                Ok(false) => report.unchanged.push(change.id.clone()),
                Err(e) => {
                    report.errors.insert(change.id.clone(), format!("{e:#}"));
                }
            }
        }
        Ok(report)
    }
    pub fn batch_metadata_patch(
        &mut self,
        ids: &[String],
        patch: &MetadataPatch,
    ) -> Result<BatchMetadataReport> {
        let changes = self.preview_metadata_batch(ids, patch)?;
        self.apply_metadata_batch(&changes)
    }
    pub fn list_facets(&self, kind: FacetKind) -> Result<Vec<FacetValue>> {
        let mut stmt=self.db.prepare("SELECT min(value),count(DISTINCT unit_id) FROM facets WHERE kind=?1 GROUP BY folded ORDER BY folded")?;
        let rows = stmt.query_map([kind.as_str()], |r| {
            Ok(FacetValue {
                value: r.get(0)?,
                count: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    /// Preview a rename of an exact facet value, or hierarchical collection subtree.
    /// A collection path is slash-separated and copied into each self-contained unit.
    pub fn preview_facet_rename(
        &self,
        kind: FacetKind,
        old: &str,
        new: Option<&str>,
        subtree: bool,
    ) -> Result<Vec<MetadataChange>> {
        let old = old.trim();
        ensure!(!old.is_empty(), "empty old facet");
        let old_fold = old.to_lowercase();
        let prefix = format!("{old_fold}/");
        let mut stmt=self.db.prepare("SELECT DISTINCT unit_id FROM facets WHERE kind=?1 AND (folded=?2 OR (?3=1 AND substr(folded,1,length(?4))=?4)) ORDER BY unit_id")?;
        let descendants = subtree && kind == FacetKind::Collection;
        let ids = stmt
            .query_map(params![kind.as_str(), old_fold, descendants, prefix], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut changes = Vec::new();
        for id in ids {
            let m = self.load(&id)?;
            let values = match kind {
                FacetKind::Tag => &m.metadata.tags,
                FacetKind::Collection => &m.metadata.collections,
                FacetKind::Creator => &m.metadata.creators,
            };
            let mut replaced = Vec::new();
            for value in values {
                let folded = value.to_lowercase();
                if folded == old_fold {
                    if let Some(new) = new {
                        replaced.push(new.to_owned());
                    }
                } else if descendants && folded.starts_with(&prefix) {
                    if let Some(new) = new {
                        // Split by path segments rather than lowercased byte length.
                        let skip = old.split('/').count();
                        let suffix = value.split('/').skip(skip).collect::<Vec<_>>().join("/");
                        replaced.push(format!("{}/{}", new.trim_end_matches('/'), suffix));
                    }
                } else {
                    replaced.push(value.clone());
                }
            }
            let mut patch = MetadataPatch::default();
            match kind {
                FacetKind::Tag => patch.tags = Some(replaced),
                FacetKind::Collection => patch.collections = Some(replaced),
                FacetKind::Creator => patch.creators = Some(replaced),
            };
            changes.push(self.preview_metadata_patch(&id, &patch)?);
        }
        Ok(changes)
    }
    /// Candidate review only: DOI exact match, then normalized title exact match.
    /// A title match is lower confidence; this never merges automatically.
    pub fn duplicate_groups(&self) -> Result<Vec<DuplicateGroup>> {
        let mut out = Vec::new();
        for (kind, reason) in [
            ("doi", "normalized DOI match"),
            ("title_key", "normalized title match; review required"),
        ] {
            let mut stmt=self.db.prepare("SELECT folded FROM facets WHERE kind=?1 GROUP BY folded HAVING count(DISTINCT unit_id)>1 ORDER BY folded")?;
            let keys = stmt
                .query_map([kind], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut candidates_stmt=self.db.prepare("SELECT DISTINCT i.id,i.title,i.revision FROM facets f JOIN items i ON i.id=f.unit_id WHERE kind=?1 AND folded=?2 ORDER BY i.title,i.id")?;
            for key in keys {
                let candidates = candidates_stmt
                    .query_map(params![kind, key], |r| {
                        Ok(ItemSummary {
                            id: r.get(0)?,
                            title: r.get(1)?,
                            revision: r.get(2)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                out.push(DuplicateGroup {
                    key,
                    reason: reason.into(),
                    candidates,
                });
            }
        }
        Ok(out)
    }
    pub fn preview_merge(&self, target: &str, sources: &[String]) -> Result<MergePreview> {
        let target = self.load(target)?;
        ensure!(!target.deleted, "merge target is deleted");
        let mut preview = MergePreview {
            target: summary(&target),
            sources: vec![],
            conflicts: BTreeMap::new(),
            attachments: 0,
            notes: 0,
            annotations: 0,
            deltas: 0,
        };
        let mut ids = BTreeSet::new();
        for source in sources {
            ensure!(
                source != &target.id && ids.insert(source),
                "duplicate or target unit in merge"
            );
            let m = self.load(source)?;
            ensure!(!m.deleted, "merge source is deleted");
            preview.sources.push(summary(&m));
            preview.attachments += m.attachments.len();
            preview.notes += m.notes.len();
            preview.annotations += m.annotations.len();
            preview.deltas += m.deltas.len();
            for (k, a, b) in scalar_pairs(&target.metadata, &m.metadata) {
                if let (Some(a), Some(b)) = (a, b) {
                    if a != b {
                        preview
                            .conflicts
                            .entry(k.into())
                            .or_default()
                            .extend([a.clone(), b.clone()]);
                    }
                }
            }
            if target.title != m.title {
                preview
                    .conflicts
                    .entry("title".into())
                    .or_default()
                    .extend([target.title.clone(), m.title.clone()]);
            }
        }
        ensure!(!preview.sources.is_empty(), "no merge sources");
        for values in preview.conflicts.values_mut() {
            values.sort();
            values.dedup();
        }
        Ok(preview)
    }
    /// Preserve every source unit/history, even after tombstoning. Copy and verify all
    /// latest resources into target, remap references, publish target once, then
    /// tombstone sources. Conflicts preserve target values and source provenance.
    pub fn merge_duplicates(&mut self, preview: &MergePreview) -> Result<MergeReport> {
        let mut target = self.load(&preview.target.id)?;
        ensure!(
            !target.deleted && target.revision == preview.target.revision,
            "stale merge target preview"
        );
        let mut source_manifests = Vec::new();
        let mut ids = BTreeSet::new();
        ensure!(!preview.sources.is_empty(), "no merge sources");
        let mut report = MergeReport {
            target_id: target.id.clone(),
            target_revision: target.revision,
            ..Default::default()
        };
        for source in &preview.sources {
            ensure!(
                source.id != target.id && ids.insert(source.id.clone()),
                "duplicate or target in merge list"
            );
            let m = self.load(&source.id)?;
            let key = format!("lit.merge/{}", source.id);
            if target
                .metadata
                .extra
                .get(&key)
                .is_some_and(|v| v == &source.revision.to_string())
            {
                ensure!(
                    m.revision == source.revision
                        || (m.deleted && m.revision == source.revision + 1),
                    "previously merged source changed; review required"
                );
                report.already_merged.push(source.id.clone());
                continue;
            }
            ensure!(
                !m.deleted && m.revision == source.revision,
                "stale merge source preview"
            );
            ensure!(
                !target.metadata.extra.contains_key(&key),
                "source has changed since previous merge"
            );
            self.verify_unit(&m.id)?;
            source_manifests.push(m);
        }
        self.verify_unit(&target.id)?;
        let unit = self.unit_path(&target.id)?;
        for source in &source_manifests {
            let src = self.unit_path(&source.id)?;
            merge_content(&unit, &mut target, &src, source)?;
            merge_metadata(&mut target.metadata, &source.metadata, &source.id)?;
            if target.title != source.title {
                target.metadata.extra.insert(
                    format!("lit.merge-conflict/{}/title", source.id),
                    source.title.clone(),
                );
            }
            target.metadata.extra.insert(
                format!("lit.merge/{}", source.id),
                source.revision.to_string(),
            );
            report.merged_sources.push(source.id.clone());
        }
        if !source_manifests.is_empty() {
            self.commit(target)?;
            self.verify_unit(&report.target_id)?; // Never hide sources before verifying published target.
        }
        report.target_revision = self.load(&report.target_id)?.revision;
        // Even if a crash occurs here, all content exists in both units. Re-preview can
        // retry the source tombstone using the merge receipt rather than recopying content.
        let to_delete = report
            .merged_sources
            .iter()
            .chain(report.already_merged.iter())
            .cloned()
            .collect::<Vec<_>>();
        for id in to_delete {
            match self.delete(&id) {
                Ok(()) => report.tombstoned.push(id),
                Err(e) => {
                    report.errors.insert(id, format!("{e:#}"));
                }
            }
        }
        Ok(report)
    }
    pub fn unit_inventory(&self, id: &str, full_verify: bool) -> Result<UnitDirectoryInfo> {
        let unit = self.unit_path(id)?;
        let mut identities = BTreeMap::new();
        let (m, files) =
            directory_inventory_record(&unit, full_verify, full_verify.then_some(&mut identities))?;
        ensure!(m.id == id, "unit ID mismatch");
        if full_verify {
            sparse::remember_verified(&self.root, id, &files, &identities);
        }
        Ok(UnitDirectoryInfo {
            id: m.id,
            title: m.title,
            revision: m.revision,
            files: files.into_values().collect(),
        })
    }
    /// Explicit recovery-only projection reconciliation. The caller supplies
    /// an independently authenticated complete native physical inventory, not
    /// a digest taken from the disposable index. Recheck every authority byte
    /// and tombstone before replacing only this unit's derived projection.
    ///
    /// Ordinary reads/edits and normal sync deliberately retain their indexed
    /// immutable-history fence. Do not use this operation to accept a divergent
    /// local branch or to clear an unexplained index warning.
    pub fn reconcile_verified_unit_projection(
        &mut self,
        id: &str,
        expected_inventory: &[StoredFile],
        expected_tombstone: bool,
    ) -> Result<()> {
        let root = self.unit_path(id)?;
        let packed = unit_pack::is_packed(&root);
        let (head, logical) = verify_directory(&root)?;
        ensure!(head.id == id && head.deleted == expected_tombstone,
            "verified projection recovery unit/tombstone differs");
        // Packed transport inventory describes physical pack/head + payloads,
        // not the legacy logical revision file list.
        let actual = if packed {
            self.unit_pack_inventory(id, true)?.files
        } else {
            logical.into_values().collect()
        };
        let mut actual = actual;
        let mut expected = expected_inventory.to_vec();
        actual.sort_by(|a,b|a.relative_path.cmp(&b.relative_path));
        expected.sort_by(|a,b|a.relative_path.cmp(&b.relative_path));
        ensure!(actual == expected, "verified projection recovery inventory differs");
        // No authoritative file mutation or history reset. The ordinary
        // projection transaction rebinds exact retained source extraction
        // receipts where possible and rebuilds materialized metadata/FTS.
        self.begin_mutation()?;
        self.project(&head)?;
        ensure!(self.load(id)? == head, "verified projection remains inconsistent");
        Ok(())
    }

    /// Export only files referenced by finalized manifests, excluding orphan/staging files.
    /// Stage beside destination, validate each copied byte and history, then rename.
    pub fn export_unit_directory(&self, id: &str, dest: &Path) -> Result<()> {
        let (parent_path, destination_path) = protected_unit_export_target(&self.root, dest)?;
        let parent = parent_path.as_path();
        let dest = destination_path.as_path();
        let source = self.unit_path(id)?;
        let expected = self.unit_inventory(id, true)?;
        let stage = Stage {
            path: parent.join(format!(".lit-unit-{}", Uuid::new_v4())),
        };
        fs::create_dir(&stage.path)?;
        for file in &expected.files {
            ensure!(
                copy_unit_file(
                    &stage.path,
                    &file.relative_path,
                    &source,
                    &file.relative_path
                )? == *file,
                "unit changed while copying"
            );
        }
        ensure!(
            inspect_unit_directory(&stage.path)? == expected,
            "exported directory differs from source"
        );
        sync_tree_directories(&stage.path)?;
        ensure!(!dest.exists(), "destination directory exists");
        fs::rename(&stage.path, dest)?;
        sync_dir(parent)?;
        Ok(())
    }
    pub fn recover_unit_expected(&mut self, path: &Path, expected_id: &str) -> Result<String> {
        validate_id(expected_id)?;
        self.recover_unit_checked(path, Some(expected_id))
    }
    /// Internal immutable attachment reference: checks containment, symlinks and size.
    /// Native renderers may retain this reference after verifying the checksum once.
    /// Never pass it to an external editor; use open_readonly_attachment instead.
    pub fn attachment_path(&self, id: &str, attachment_id: &str) -> Result<PathBuf> {
        let m = self.load(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .ok_or_else(|| anyhow!("attachment not found"))?;
        let path = checked_file(&self.unit_path(id)?, &a.relative_path)?;
        ensure!(
            fs::metadata(&path)?.len() == a.size,
            "attachment size mismatch"
        );
        Ok(path)
    }
    pub fn delta_path(&self, id: &str, delta_id: &str) -> Result<PathBuf> {
        let m = self.load(id)?;
        let d = m
            .deltas
            .iter()
            .find(|d| d.id == delta_id)
            .ok_or_else(|| anyhow!("delta not found"))?;
        let path = checked_file(&self.unit_path(id)?, &d.relative_path)?;
        ensure!(fs::metadata(&path)?.len() == d.size, "delta size mismatch");
        Ok(path)
    }
    /// Verify a bounded, owner-selected set of current immutable annotation
    /// records, including their packed body and exact manifest projection.
    /// No verification of unrelated attachments or historical revisions is
    /// necessary to construct a linked note from these selected records.
    pub fn verify_annotation_selection(&self,id:&str,revision:u64,expected:&[Annotation])->Result<()> {
        ensure!((1..=256).contains(&expected.len()),"invalid annotation selection count");
        let manifest=self.load(id)?;
        ensure!(!manifest.deleted&&manifest.revision==revision,"annotation selection changed");
        let mut seen=BTreeSet::new();
        let mut bytes_total=0u64;
        let unit=self.unit_path(id)?;
        for reviewed in expected{
            validate_id(&reviewed.id)?;
            ensure!(seen.insert(reviewed.id.as_str()),"duplicate reviewed annotation");
            let live=manifest.annotations.iter().find(|a|a.id==reviewed.id).context("reviewed annotation missing")?;
            ensure!(live==reviewed,"reviewed annotation changed");
            let stored=StoredFile{relative_path:live.relative_path.clone(),sha256:live.sha256.clone(),size:live.size};
            validate_stored(&stored,"annotations/")?;
            bytes_total=bytes_total.checked_add(live.size).context("annotation byte budget overflow")?;
            ensure!(live.size<=1024*1024&&bytes_total<=8*1024*1024,"annotation selection exceeds byte budget");
            let raw=read_unit_bytes(&unit,&live.relative_path,live.size)?;
            ensure!(raw.len() as u64==live.size&&hex::encode(Sha256::digest(&raw))==live.sha256,"reviewed annotation checksum differs");
            let decoded:AnnotationInput=serde_json::from_slice(&raw)?;
            verify_annotation_projection(&decoded,live)?;
        }
        ensure!(self.load(id)?==manifest,"annotation selection changed during verification");
        Ok(())
    }
    /// Check one immutable historical annotation receipt without treating a
    /// same-ID current annotation as the original selected evidence.
    pub fn verify_historical_annotation_receipt(&self,id:&str,revision:u64,annotation_id:&str,expected_sha256:&str)->Result<Annotation>{
        validate_id(annotation_id)?;
        let manifest=self.load_revision(id,revision)?;
        ensure!(!manifest.deleted,"historical annotation unit deleted");
        let live=manifest.annotations.iter().find(|a|a.id==annotation_id).context("historical annotation absent")?;
        ensure!(live.sha256==expected_sha256&&live.size<=1024*1024,"historical annotation identity differs");
        let stored=StoredFile{relative_path:live.relative_path.clone(),sha256:live.sha256.clone(),size:live.size};
        validate_stored(&stored,"annotations/")?;
        let raw=read_unit_bytes(&self.unit_path(id)?,&live.relative_path,live.size)?;
        ensure!(raw.len() as u64==live.size&&hex::encode(Sha256::digest(&raw))==live.sha256,"historical annotation body differs");
        let decoded:AnnotationInput=serde_json::from_slice(&raw)?;
        verify_annotation_projection(&decoded,live)?;
        Ok(live.clone())
    }
    pub fn verified_attachment_path(&self, id: &str, attachment_id: &str) -> Result<PathBuf> {
        let m = self.load(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .ok_or_else(|| anyhow!("attachment not found"))?;
        let path = checked_file(&self.unit_path(id)?, &a.relative_path)?;
        ensure!(
            hash_file(&path, &a.relative_path)? == a.stored_file(),
            "attachment checksum mismatch"
        );
        Ok(path)
    }
    pub fn verified_delta_path(&self, id: &str, delta_id: &str) -> Result<PathBuf> {
        let m = self.load(id)?;
        let d = m
            .deltas
            .iter()
            .find(|d| d.id == delta_id)
            .ok_or_else(|| anyhow!("delta not found"))?;
        let path = checked_file(&self.unit_path(id)?, &d.relative_path)?;
        let expected = StoredFile {
            relative_path: d.relative_path.clone(),
            sha256: d.sha256.clone(),
            size: d.size,
        };
        ensure!(
            hash_file(&path, &d.relative_path)? == expected,
            "delta checksum mismatch"
        );
        Ok(path)
    }
}
pub fn inspect_unit_directory(path: &Path) -> Result<UnitDirectoryInfo> {
    let (m, files) = verify_directory(path)?;
    Ok(UnitDirectoryInfo {
        id: m.id,
        title: m.title,
        revision: m.revision,
        files: files.into_values().collect(),
    })
}
fn scalar_pairs<'a>(
    target: &'a Metadata,
    source: &'a Metadata,
) -> [(&'static str, &'a Option<String>, &'a Option<String>); 6] {
    [
        ("doi", &target.doi, &source.doi),
        ("date", &target.date, &source.date),
        ("publication", &target.publication, &source.publication),
        ("item_type", &target.item_type, &source.item_type),
        ("url", &target.url, &source.url),
        (
            "abstract_text",
            &target.abstract_text,
            &source.abstract_text,
        ),
    ]
}
fn merge_metadata(target: &mut Metadata, source: &Metadata, id: &str) -> Result<()> {
    target.creators = normalized_list(std::mem::take(&mut target.creators), &source.creators, &[])?;
    target.tags = normalized_list(std::mem::take(&mut target.tags), &source.tags, &[])?;
    target.collections = normalized_list(
        std::mem::take(&mut target.collections),
        &source.collections,
        &[],
    )?;
    macro_rules! merge_scalar {($($f:ident),*)=>{$(match (&target.$f,&source.$f){
        (None,Some(v))=>target.$f=Some(v.clone()),
        (Some(a),Some(b)) if a!=b=>{target.extra.insert(format!("lit.merge-conflict/{id}/{}",stringify!($f)),b.clone());},
        _=>{},
    })*};}
    merge_scalar!(doi, date, publication, item_type, url, abstract_text);
    for (k, v) in &source.extra {
        if k.starts_with("lit.merge/") {
            continue;
        }
        if target.extra.get(k).is_some_and(|a| a != v) {
            target
                .extra
                .insert(format!("lit.merge-conflict/{id}/extra/{k}"), v.clone());
        } else {
            target.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
    Ok(())
}
fn copy_content(src: &Path, dst: &Path, old: &StoredFile, rel: &str) -> Result<StoredFile> {
    let copied = copy_unit_file(dst, rel, src, &old.relative_path)?;
    ensure!(
        copied.sha256 == old.sha256 && copied.size == old.size,
        "source changed during merge"
    );
    Ok(copied)
}
fn merge_content(
    unit: &Path,
    target: &mut UnitManifest,
    src: &Path,
    source: &UnitManifest,
) -> Result<()> {
    let mut attachments = BTreeMap::<String, String>::new();
    for a in &source.attachments {
        let id = Uuid::new_v4().to_string();
        attachments.insert(a.id.clone(), id.clone());
        let mut copy = a.clone();
        copy.id = id.clone();
        if a.resources.is_empty() {
            let rel = format!(
                "attachments/{id}-v{}{}",
                a.version,
                safe_extension(Path::new(&a.file_name))
            );
            let f = copy_content(src, unit, &a.stored_file(), &rel)?;
            copy.relative_path = f.relative_path;
        } else {
            let p: Vec<_> = a.relative_path.split('/').collect();
            ensure!(p.len() >= 3, "invalid snapshot primary path");
            let old_prefix = format!("attachments/{}/", p[1]);
            let new_prefix = format!("attachments/{id}-v{}/", a.version);
            let primary = a
                .relative_path
                .strip_prefix(&old_prefix)
                .ok_or_else(|| anyhow!("invalid snapshot entry"))?;
            copy.relative_path = format!("{new_prefix}{primary}");
            copy.resources = Vec::new();
            let mut primary_seen = false;
            for f in &a.resources {
                let suffix = f
                    .relative_path
                    .strip_prefix(&old_prefix)
                    .ok_or_else(|| anyhow!("snapshot resource outside snapshot root"))?;
                let copied = copy_content(src, unit, f, &format!("{new_prefix}{suffix}"))?;
                primary_seen |= copied.relative_path == copy.relative_path;
                copy.resources.push(copied);
            }
            ensure!(primary_seen, "snapshot primary resource missing");
        }
        target.attachments.push(copy);
    }
    for n in &source.notes {
        let id = Uuid::new_v4().to_string();
        if n.document.is_some() {
            target
                .notes
                .push(rich_notes::copy_structured_note(unit, src, n, &id)?);
            continue;
        }
        let file = copy_content(
            src,
            unit,
            &StoredFile {
                relative_path: n.relative_path.clone(),
                sha256: n.sha256.clone(),
                size: n.size,
            },
            &format!("notes/{id}.md"),
        )?;
        target.notes.push(Note {
            id,
            text: n.text.clone(),
            relative_path: file.relative_path,
            sha256: file.sha256,
            size: file.size,
            document: None,
            resources: vec![],
            evidence: n.evidence.clone(),
        });
    }
    for a in &source.annotations {
        let id = Uuid::new_v4().to_string();
        let attachment_id = attachments
            .get(&a.attachment_id)
            .ok_or_else(|| anyhow!("missing annotation attachment mapping"))?
            .clone();
        let input = AnnotationInput {
            attachment_id: attachment_id.clone(),
            kind: a.kind.clone(),
            text: a.text.clone(),
            comment: a.comment.clone(),
            page: a.page,
            timestamp_ms: a.timestamp_ms,
            anchor: a.anchor.clone(),
            color: a.color.clone(),
        };
        let f = store_bytes(
            unit,
            &format!("annotations/{id}.json"),
            &serde_json::to_vec_pretty(&input)?,
        )?;
        let mut new = a.clone();
        new.id = id;
        new.attachment_id = attachment_id;
        new.relative_path = f.relative_path;
        new.sha256 = f.sha256;
        new.size = f.size;
        target.annotations.push(new);
    }
    for d in &source.deltas {
        let id = Uuid::new_v4().to_string();
        let attachment_id = attachments
            .get(&d.attachment_id)
            .ok_or_else(|| anyhow!("missing delta attachment mapping"))?
            .clone();
        let f = copy_content(
            src,
            unit,
            &StoredFile {
                relative_path: d.relative_path.clone(),
                sha256: d.sha256.clone(),
                size: d.size,
            },
            &format!("changes/{id}{}", safe_extension(Path::new(&d.file_name))),
        )?;
        let mut new = d.clone();
        new.id = id;
        new.attachment_id = attachment_id;
        new.relative_path = f.relative_path;
        target.deltas.push(new);
    }
    for correction in &source.ocr_corrections {
        let new_attachment_id = attachments
            .get(&correction.attachment_id)
            .ok_or_else(|| anyhow!("missing OCR correction attachment mapping"))?;
        target
            .ocr_corrections
            .push(ocr_corrections::remap_correction_record(
                unit,
                correction,
                new_attachment_id,
            )?);
    }
    Ok(())
}
