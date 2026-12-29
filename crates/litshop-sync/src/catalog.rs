//! Library-wide authenticated catalog snapshots over ordinary WebDAV.
//! Individual unit heads remain independently committed; a catalog publishes
//! a selected coherent SET of exact immutable, previously committed unit
//! revisions using a separate library-level lock and conditional pointer.
//! Recovery follows the authenticated catalog/manifest revisions, never the
//! mutable latest unit heads.
use super::directory::{DIR_CONTEXT, DIR_HEAD};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const CATALOG_POINTER: &[&str] = &["catalog", "CATALOGHEAD.enc"];
pub(super) const CATALOG_CONTEXT: &str = "lit-sync/v1/library/CATALOGHEAD";
pub(super) const MAX_CATALOG_BYTES: usize = 64 * 1024 * 1024;
const MAX_CATALOG_UNITS: usize = 100_000;
const MAX_HISTORY: usize = 10_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogEntry {
    pub unit_id: String,
    pub plan_id: String,
    pub manifest_sha256: String,
    pub tree_sha256: String,
    /// A deletion marker, not destructive removal. Last exact data reference
    /// remains for explicit recovery and catalog history.
    pub tombstone: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transport: Option<UnitTransportDescriptor>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryCatalog {
    pub format_version: u32,
    pub catalog_id: String,
    pub parent_catalog_id: Option<String>,
    pub parent_manifest_sha256: Option<String>,
    pub entries: Vec<CatalogEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<LibraryMetadataSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization_control: Option<CatalogEntry>,
}
/// Versioned opaque canonical organization snapshot. Core validates its
/// semantic schema, hierarchy and references before native installation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LibraryMetadataSnapshot {
    pub format_version: u32,
    #[serde(serialize_with = "serialize_canonical_content")]
    pub content: serde_json::Value,
}
fn serialize_canonical_content<S: serde::Serializer>(
    value: &serde_json::Value,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    // Cargo feature unification may enable serde_json/preserve_order in a
    // GUI build but not its CLI counterpart. Catalog history digests must
    // not depend on either build's map insertion order.
    let mut canonical = value.clone();
    canonical.sort_all_objects();
    canonical.serialize(serializer)
}
impl LibraryMetadataSnapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.format_version == 1 && self.content.is_object(),
            "unsupported library metadata snapshot version/shape"
        );
        ensure!(
            serde_json::to_vec(self)?.len() <= 16 * 1024 * 1024,
            "library metadata exceeds implementation limit"
        );
        Ok(())
    }
}
/// Unforgeable-by-public-construction authenticated catalog snapshot token.
/// Reuse across recover-all operations avoids fetching the entire catalog
/// once per unit. The token is bound to the original URL and library key;
/// it contains no credentials and cannot be deserialized from untrusted JSON.
pub struct VerifiedLibraryCatalog {
    catalog: LibraryCatalog,
    server: String,
    key_fingerprint: String,
}
impl VerifiedLibraryCatalog {
    pub fn catalog(&self) -> &LibraryCatalog {
        &self.catalog
    }
}

pub(super) fn revision_aad(catalog_id: &str) -> String {
    format!("lit-sync/v1/library/catalog/{catalog_id}")
}
fn validate_entry(entry: &CatalogEntry) -> Result<()> {
    validate_unit(&entry.unit_id)?;
    validate_plan(&entry.plan_id)?;
    validate_sha(&entry.manifest_sha256)?;
    validate_sha(&entry.tree_sha256)?;
    super::directory::validate_transport(&entry.unit_id, entry.transport.as_ref())?;
    ensure!(
        entry
            .transport
            .as_ref()
            .is_none_or(|d| d.tombstone == entry.tombstone),
        "catalog tombstone differs from typed native unit descriptor"
    );
    Ok(())
}
pub(super) fn validate_catalog(c: &LibraryCatalog, id: &str) -> Result<()> {
    let typed = c.organization_control.is_some() || c.entries.iter().any(|e| e.transport.is_some());
    ensure!(
        ((c.format_version == 1 && c.metadata.is_none() && !typed)
            || (c.format_version == 2 && c.metadata.is_some() && !typed)
            || (c.format_version == 3 && typed))
            && c.catalog_id == id,
        "wrong library catalog identity/version"
    );
    validate_plan(id)?;
    if let Some(metadata) = &c.metadata {
        metadata.validate()?;
    }
    ensure!(
        c.entries.len() <= MAX_CATALOG_UNITS,
        "library catalog unit count exceeds implementation limit"
    );
    match (&c.parent_catalog_id, &c.parent_manifest_sha256) {
        (None, None) => (),
        (Some(p), Some(h)) => {
            validate_plan(p)?;
            validate_sha(h)?;
            ensure!(p != id, "self-referential catalog");
        }
        _ => bail!("invalid catalog predecessor"),
    }
    if let Some(control) = &c.organization_control {
        validate_entry(control)?;
        ensure!(
            control.unit_id == ORGANIZATION_CONTROL_UNIT_ID && c.metadata.is_some(),
            "catalog organization control requires authenticated metadata target"
        );
    }
    let mut previous = "";
    let mut folded = BTreeSet::new();
    for entry in &c.entries {
        validate_entry(entry)?;
        ensure!(
            entry.unit_id != ORGANIZATION_CONTROL_UNIT_ID,
            "organization control cannot appear in literature entries"
        );
        ensure!(
            previous < entry.unit_id.as_str() && folded.insert(entry.unit_id.to_ascii_lowercase()),
            "duplicate, conflicting or unsorted catalog unit ID"
        );
        previous = &entry.unit_id;
    }
    Ok(())
}
fn entry_pointer(entry: &CatalogEntry) -> Head {
    Head {
        format_version: 1,
        plan_id: Some(entry.plan_id.clone()),
        manifest_sha256: Some(entry.manifest_sha256.clone()),
    }
}
fn catalog_parent(c: &LibraryCatalog) -> Head {
    Head {
        format_version: 1,
        plan_id: c.parent_catalog_id.clone(),
        manifest_sha256: c.parent_manifest_sha256.clone(),
    }
}

impl DavClient {
    fn prepare_catalog(&self) -> Result<()> {
        self.probe_webdav_write_capabilities()?;
        self.mkcol(&["catalog"])?;
        self.mkcol(&["catalog", "commits"])?;
        Ok(())
    }

    fn read_catalog_manifest(&self, head: &Head, key: &dyn WireKey) -> Result<LibraryCatalog> {
        head.validate()?;
        let id = head.plan_id.as_deref().context("no published catalog")?;
        let encrypted = self
            .get_optional(
                &["catalog", "commits", id],
                MAX_CATALOG_BYTES + ENVELOPE_OVERHEAD,
            )?
            .context("committed library catalog missing")?;
        let plain = unseal(key, &revision_aad(id), &encrypted)?;
        ensure!(
            head.manifest_sha256.as_deref() == Some(sha(&plain).as_str()),
            "library catalog digest differs from authenticated HEAD"
        );
        let catalog: LibraryCatalog = serde_json::from_slice(&plain)?;
        validate_catalog(&catalog, id)?;
        Ok(catalog)
    }

    fn catalog_from_head(
        &self,
        head: &Head,
        target: Option<&str>,
        key: &dyn WireKey,
    ) -> Result<LibraryCatalog> {
        if let Some(id) = target {
            validate_plan(id)?;
        }
        let mut head = head.clone();
        let mut seen = BTreeSet::new();
        loop {
            let catalog = self.read_catalog_manifest(&head, key)?;
            if target.is_none() || target == Some(catalog.catalog_id.as_str()) {
                return Ok(catalog);
            }
            ensure!(
                seen.len() < MAX_HISTORY && seen.insert(catalog.catalog_id.clone()),
                "invalid or too-long catalog history"
            );
            head = catalog_parent(&catalog);
            head.validate()?;
            ensure!(
                head.plan_id.is_some(),
                "requested catalog not in committed catalog history"
            );
        }
    }

    /// Maintenance pin gate: if a catalog is present, authenticate its
    /// entire committed ancestry and require every reference for this unit
    /// to be an exact revision in the independently authenticated history.
    pub(super) fn verify_direct_catalog_pins(
        &self,
        unit: &str,
        history: &BTreeMap<String, (String, String, Option<UnitTransportDescriptor>)>,
        key: &dyn WireKey,
    ) -> Result<()> {
        self.collect_direct_catalog_pins(unit, history, key)
            .map(|_| ())
    }

    pub(super) fn collect_direct_catalog_pins(
        &self,
        unit: &str,
        history: &BTreeMap<String, (String, String, Option<UnitTransportDescriptor>)>,
        key: &dyn WireKey,
    ) -> Result<Vec<(String, String, Vec<CatalogEntry>)>> {
        let Some((mut h, _)) = self.get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)? else {
            return Ok(Vec::new());
        };
        let mut seen = BTreeSet::new();
        let mut pins = Vec::new();
        while h.plan_id.is_some() {
            let catalog = self.read_catalog_manifest(&h, key)?;
            ensure!(
                seen.len() < MAX_HISTORY && seen.insert(catalog.catalog_id.clone()),
                "catalog pin history cycle/limit"
            );
            let mut entries = Vec::new();
            for entry in catalog
                .entries
                .iter()
                .chain(catalog.organization_control.iter())
                .filter(|e| e.unit_id == unit)
            {
                let (digest, tree, transport) = history
                    .get(&entry.plan_id)
                    .context("catalog pins unit revision outside independent committed history")?;
                ensure!(
                    digest == &entry.manifest_sha256,
                    "catalog pins wrong exact committed manifest digest"
                );
                ensure!(
                    tree == &entry.tree_sha256 && transport == &entry.transport,
                    "catalog pin tree/transport descriptor differs from exact committed manifest"
                );
                entries.push(entry.clone());
            }
            pins.push((
                catalog.catalog_id.clone(),
                h.manifest_sha256
                    .clone()
                    .context("catalog digest missing")?,
                entries,
            ));
            h = catalog_parent(&catalog);
            h.validate()?;
        }
        Ok(pins)
    }
    /// Authenticate the current committed library catalog (no payload reads).
    pub fn read_library_catalog(&self, key: &dyn WireKey) -> Result<Option<LibraryCatalog>> {
        self.ensure_wire_key(key)?;
        match self.get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)? {
            Some((head, _)) if head.plan_id.is_some() => {
                self.read_catalog_manifest(&head, key).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Read one historical catalog by following the current authenticated
    /// history chain, not by accepting a directly named unpublished object.
    pub fn read_library_catalog_revision(
        &self,
        catalog_id: &str,
        key: &dyn WireKey,
    ) -> Result<LibraryCatalog> {
        self.ensure_wire_key(key)?;
        self.open_library_catalog(Some(catalog_id), key)?
            .map(|verified| verified.catalog)
            .context("no published library catalog")
    }

    /// Open a stable, authenticated catalog snapshot once for recovery of
    /// many units. No mutable per-unit head is consulted for its entries.
    pub fn open_library_catalog(
        &self,
        catalog_id: Option<&str>,
        key: &dyn WireKey,
    ) -> Result<Option<VerifiedLibraryCatalog>> {
        self.ensure_wire_key(key)?;
        let Some((head, _)) = self.get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)? else {
            ensure!(catalog_id.is_none(), "no committed catalog history");
            return Ok(None);
        };
        if head.plan_id.is_none() {
            ensure!(catalog_id.is_none(), "no committed catalog history");
            return Ok(None);
        }
        let catalog = self.catalog_from_head(&head, catalog_id, key)?;
        Ok(Some(VerifiedLibraryCatalog {
            catalog,
            server: self.base.to_string(),
            key_fingerprint: key.fingerprint(),
        }))
    }

    fn verify_catalog_token(
        &self,
        verified: &VerifiedLibraryCatalog,
        key: &dyn WireKey,
    ) -> Result<()> {
        ensure!(
            verified.server == self.base.to_string()
                && verified.key_fingerprint == key.fingerprint(),
            "catalog snapshot belongs to another WebDAV root or library key"
        );
        Ok(())
    }

    /// Authenticate a unit's exact manifest by its digest in the already
    /// authenticated catalog. The latest DIRHEAD is irrelevant here.
    pub fn read_catalog_unit_manifest(
        &self,
        verified: &VerifiedLibraryCatalog,
        unit: &str,
        key: &dyn WireKey,
        include_tombstone: bool,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        self.verify_catalog_token(verified, key)?;
        validate_unit(unit)?;
        let index = verified
            .catalog
            .entries
            .binary_search_by(|entry| entry.unit_id.as_str().cmp(unit))
            .map_err(|_| anyhow!("unit not present in resolved catalog"))?;
        let entry = &verified.catalog.entries[index];
        ensure!(
            !entry.tombstone || include_tombstone,
            "catalog unit is tombstoned; explicit recovery required"
        );
        self.read_catalog_entry(entry, key)
    }

    /// Read one bounded file from the exact authenticated catalog unit
    /// revision (e.g. native latest metadata/manifest for a preview). Does
    /// not fetch other attachments. The output is capped at 16 MiB and all
    /// bytes are verified against the immutable file's complete digest.
    pub fn read_catalog_unit_file(
        &self,
        verified: &VerifiedLibraryCatalog,
        unit: &str,
        relative_path: &str,
        max_bytes: usize,
        key: &dyn WireKey,
        include_tombstone: bool,
    ) -> Result<Vec<u8>> {
        self.ensure_wire_key(key)?;
        let manifest = self.read_catalog_unit_manifest(verified, unit, key, include_tombstone)?;
        self.read_exact_manifest_file(&manifest, relative_path, max_bytes, key)
    }

    /// Restore a self-contained unit at the exact immutable catalog version.
    /// No automatic resurrection of tombstoned entries.
    pub fn download_catalog_unit(
        &self,
        verified: &VerifiedLibraryCatalog,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
        include_tombstone: bool,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        let manifest = self.read_catalog_unit_manifest(verified, unit, key, include_tombstone)?;
        self.restore_exact_manifest(&manifest, destination, key)?;
        Ok(manifest)
    }

    /// Sparse native apply against an authenticated catalog snapshot. Only
    /// missing/changed files are staged, without any reads/copies of unchanged
    /// local payload. As with download_unit_changes, Core must validate the
    /// full inventory and prefix then atomically apply under its writer lock.
    pub fn download_catalog_unit_changes(
        &self,
        verified: &VerifiedLibraryCatalog,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
        local_inventory: &[InventoryFile],
        include_tombstone: bool,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        let manifest = self.read_catalog_unit_manifest(verified, unit, key, include_tombstone)?;
        self.restore_exact_changes(&manifest, destination, key, local_inventory)?;
        Ok(manifest)
    }

    /// Authenticate and stage only V2 packed metadata/head for native
    /// logical merge provenance verification. No attachment media fetched.
    pub fn download_catalog_unit_pack_metadata(
        &self,
        verified: &VerifiedLibraryCatalog,
        unit: &str,
        destination: &Path,
        key: &dyn WireKey,
        include_tombstone: bool,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        let manifest = self.read_catalog_unit_manifest(verified, unit, key, include_tombstone)?;
        self.stage_packed_metadata_exact(&manifest, destination, key)?;
        Ok(manifest)
    }
    /// Restore exact authenticated organization control referenced by this
    /// catalog; independent recovery can instead use the reserved DIRHEAD.
    pub fn download_catalog_organization_control(
        &self,
        verified: &VerifiedLibraryCatalog,
        destination: &Path,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        self.ensure_wire_key(key)?;
        self.verify_catalog_token(verified, key)?;
        let entry = verified
            .catalog()
            .organization_control
            .as_ref()
            .context("catalog has no organization control")?;
        let manifest = self.read_catalog_entry(entry, key)?;
        self.restore_exact_manifest(&manifest, destination, key)?;
        Ok(manifest)
    }
    pub(super) fn read_catalog_entry(
        &self,
        entry: &CatalogEntry,
        key: &dyn WireKey,
    ) -> Result<DirectoryManifest> {
        validate_entry(entry)?;
        let manifest = self.read_dir_manifest(&entry.unit_id, &entry_pointer(entry), key)?;
        ensure!(
            manifest.tree_sha256 == entry.tree_sha256 && manifest.transport == entry.transport,
            "catalog unit tree/transport mismatch for {}",
            entry.unit_id
        );
        Ok(manifest)
    }

    /// Find an exact unit revision reachable from authenticated DIRHEAD.
    /// The caller-supplied selected manifest alone is not proof of commit.
    fn committed_unit_revision(
        &self,
        unit: &str,
        plan: &str,
        key: &dyn WireKey,
    ) -> Result<(DirectoryManifest, Head)> {
        validate_unit(unit)?;
        validate_plan(plan)?;
        let (mut head, _) = self
            .get_head_at(unit, key, DIR_HEAD, DIR_CONTEXT)?
            .context("selected unit has no published HEAD")?;
        let resolver = self.unit_resolver(unit, key)?;
        let mut seen = BTreeSet::new();
        loop {
            let manifest = self.read_dir_manifest_resolved(unit, &head, key, &resolver)?;
            if manifest.plan_id == plan {
                return Ok((manifest, head));
            }
            ensure!(
                seen.len() < MAX_HISTORY && seen.insert(manifest.plan_id.clone()),
                "invalid or too-long unit history"
            );
            head = Head {
                format_version: 1,
                plan_id: manifest.parent_plan_id,
                manifest_sha256: manifest.parent_manifest_sha256,
            };
            head.validate()?;
            ensure!(
                head.plan_id.is_some(),
                "selected unit revision is not in authenticated committed history"
            );
        }
    }

    pub(super) fn check_catalog_reference(
        &self,
        manifest: &DirectoryManifest,
        key: &dyn WireKey,
    ) -> Result<()> {
        // Manifest bytes and all paths/hashes are already AEAD authenticated.
        // Check every immutable referenced part's previously authenticated
        // strong validator + length without downloading unchanged media.
        // Explicit deep scrub remains necessary against a server that lies
        // about unchanged validators, and independent backup is still needed.
        self.validate_remote_files(&manifest.unit_id, &manifest.files, key)
    }

    /// The first automatic Catalog must cover every independently
    /// discovered current head, including its own resumed uploads. Called
    /// while the Catalog pointer lock is held immediately before CAS. A
    /// standalone writer not coordinated by this lock can still advance a
    /// unit afterwards; recovery remains independent and never assumes a
    /// missing unit is deleted.
    fn verify_initial_catalog_discovery(
        &self,
        catalog: &LibraryCatalog,
        key: &dyn WireKey,
    ) -> Result<()> {
        let observed = self.list_remote_units(key)?;
        ensure!(
            observed.errors.is_empty() && observed.unpublished.is_empty()
                && observed.units.len() == catalog.entries.len()
                && observed.organization_control.is_some() == catalog.organization_control.is_some(),
            "initial catalog discovery changed or incomplete; prepared revisions retained, no catalog published"
        );
        let entries = catalog.entries.iter()
            .map(|entry| (entry.unit_id.as_str(), entry))
            .collect::<BTreeMap<_, _>>();
        let check = |manifest: &DirectoryManifest, entry: &CatalogEntry| -> Result<()> {
            ensure!(
                manifest.unit_id == entry.unit_id && manifest.plan_id == entry.plan_id
                    && manifest.tree_sha256 == entry.tree_sha256
                    && manifest.transport == entry.transport,
                "initial catalog unit head differs from reviewed candidate; preserve independent revisions"
            );
            let (head, _) = self.get_head_at(&manifest.unit_id, key, DIR_HEAD, DIR_CONTEXT)?
                .context("initial catalog unit head disappeared")?;
            ensure!(
                head.plan_id.as_deref() == Some(entry.plan_id.as_str())
                    && head.manifest_sha256.as_deref() == Some(entry.manifest_sha256.as_str()),
                "initial catalog unit digest changed; preserve independent revisions"
            );
            Ok(())
        };
        for manifest in &observed.units {
            let entry = entries.get(manifest.unit_id.as_str())
                .context("unreviewed independent unit appeared before initial catalog commit")?;
            check(manifest, entry)?;
        }
        if let (Some(control), Some(entry)) = (&observed.organization_control, &catalog.organization_control) {
            check(control, entry)?;
        }
        Ok(())
    }

    fn publish_catalog_candidate(
        &self,
        current: &Head,
        baseline: &str,
        entries: Vec<CatalogEntry>,
        previous: Option<&LibraryCatalog>,
        metadata: Option<LibraryMetadataSnapshot>,
        organization_control: Option<CatalogEntry>,
        key: &dyn WireKey,
        candidate_id: Option<&str>,
    ) -> Result<LibraryCatalog> {
        if let Some(previous) = previous {
            if previous.entries == entries
                && previous.metadata == metadata
                && previous.organization_control == organization_control
            {
                let (observed, tag) = self
                    .get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)?
                    .context("catalog HEAD disappeared during no-op validation")?;
                ensure!(
                    observed == *current && tag == baseline,
                    "catalog synchronization conflict during no-op validation"
                );
                return Ok(previous.clone());
            }
        }
        let catalog = LibraryCatalog {
            format_version: if organization_control.is_some()
                || entries.iter().any(|e| e.transport.is_some())
            {
                3
            } else if metadata.is_some() {
                2
            } else {
                1
            },
            catalog_id: candidate_id
                .map(str::to_owned)
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
            parent_catalog_id: current.plan_id.clone(),
            parent_manifest_sha256: current.manifest_sha256.clone(),
            entries,
            metadata,
            organization_control,
        };
        validate_catalog(&catalog, &catalog.catalog_id)?;
        let bytes = serde_json::to_vec(&catalog)?;
        ensure!(
            bytes.len() <= MAX_CATALOG_BYTES,
            "catalog exceeds implementation limit"
        );
        // The new catalog object is uploaded and verified before attempting
        // the pointer lock. If interrupted, it remains an unreachable
        // candidate, not a published historical catalog.
        match self.put_immutable(
            &["catalog", "commits", &catalog.catalog_id],
            &revision_aad(&catalog.catalog_id),
            &bytes,
            key,
        ) {
            Ok(()) => (),
            Err(PartFailure::TooLarge) => bail!("HTTP 413: library catalog request ({} wire bytes) exceeds server limit. Smaller data chunks do not split a catalog; increase WebDAV/proxy request-body limit and resume retained transaction. Previous catalog remains authoritative",bytes.len()+super::ENVELOPE_OVERHEAD),
            Err(PartFailure::Collision) => {
                bail!("immutable catalog revision collision; candidate retained")
            }
            Err(PartFailure::Other(e)) => return Err(e),
        }
        let next = Head {
            format_version: 1,
            plan_id: Some(catalog.catalog_id.clone()),
            manifest_sha256: Some(sha(&bytes)),
        };
        if candidate_id.is_some() && previous.is_none() {
            self.publish_pointer_guarded(
                CATALOG_POINTER, baseline, &next, key, CATALOG_CONTEXT,
                || self.verify_initial_catalog_discovery(&catalog, key),
            )?;
        } else {
            // Explicit reviewed rebuild/history operations keep their own
            // selection semantics; this guard is for automatic initialization.
            self.publish_pointer(CATALOG_POINTER, baseline, &next, key, CATALOG_CONTEXT)?;
        }
        Ok(catalog)
    }

    /// Atomically publish a selected set of exact committed unit revisions
    /// in a library-wide catalog. Unselected prior catalog entries are
    /// preserved, not accidentally deleted; explicit tombstones retain
    /// their last exact data references. Selecting a newly committed native
    /// deletion revision and the same ID as a tombstone is allowed (including
    /// a unit new to this catalog), preserving the latest deletion history. The caller must supply the exact
    /// current catalog ID to approve a nonempty predecessor. Fresh selected
    /// references are authenticated via committed unit history and checked
    /// for every file's immutable part metadata before publication.
    ///
    /// This makes publication of the catalog set atomic, not concurrent
    /// mutation of every independent unit DIRHEAD. A crash before catalog
    /// publication leaves the old catalog intact even if some unit heads
    /// already advanced; recovery reads exact immutable plans from catalog.
    pub fn publish_library_catalog(
        &self,
        key: &dyn WireKey,
        expected_catalog: Option<&str>,
        selected: &[DirectoryManifest],
        tombstones: &[String],
    ) -> Result<LibraryCatalog> {
        self.ensure_wire_key(key)?;
        self.publish_library_catalog_inner(
            key,
            expected_catalog,
            selected,
            tombstones,
            None,
            None,
            None,
            None,
        )
    }

    /// Explicitly publish a new coherent catalog from independently
    /// authenticated unit heads plus an exact native organization control.
    /// Caller must review/validate the native control matches metadata.
    /// Does not claim to recover a previously missing atomic catalog.
    pub fn publish_library_catalog_with_control(
        &self,
        key: &dyn WireKey,
        expected_catalog: Option<&str>,
        selected: &[DirectoryManifest],
        tombstones: &[String],
        metadata: &LibraryMetadataSnapshot,
        control: &DirectoryManifest,
    ) -> Result<LibraryCatalog> {
        self.ensure_wire_key(key)?;
        self.publish_library_catalog_inner(
            key,
            expected_catalog,
            selected,
            tombstones,
            None,
            None,
            Some(metadata),
            Some(control),
        )
    }

    pub(super) fn publish_library_catalog_with_candidate(
        &self,
        key: &dyn WireKey,
        expected_catalog: Option<&str>,
        selected: &[DirectoryManifest],
        tombstones: &[String],
        candidate_id: &str,
        expected_hash: Option<&str>,
        metadata: Option<&LibraryMetadataSnapshot>,
        organization_control: Option<&DirectoryManifest>,
    ) -> Result<LibraryCatalog> {
        validate_plan(candidate_id)?;
        ensure!(
            expected_catalog != Some(candidate_id),
            "catalog candidate must differ from predecessor"
        );
        if let Some(h) = expected_hash {
            validate_sha(h)?;
        }
        ensure!(
            expected_catalog.is_some() == expected_hash.is_some(),
            "resumable catalog predecessor hash required"
        );
        self.publish_library_catalog_inner(
            key,
            expected_catalog,
            selected,
            tombstones,
            Some(candidate_id),
            expected_hash,
            metadata,
            organization_control,
        )
    }

    fn publish_library_catalog_inner(
        &self,
        key: &dyn WireKey,
        expected_catalog: Option<&str>,
        selected: &[DirectoryManifest],
        tombstones: &[String],
        candidate_id: Option<&str>,
        expected_hash: Option<&str>,
        metadata: Option<&LibraryMetadataSnapshot>,
        organization_control: Option<&DirectoryManifest>,
    ) -> Result<LibraryCatalog> {
        if let Some(id) = expected_catalog {
            validate_plan(id)?;
        }
        ensure!(
            selected.len() <= MAX_CATALOG_UNITS && tombstones.len() <= MAX_CATALOG_UNITS,
            "too many selected units"
        );
        let mut selected_ids = BTreeSet::new();
        for m in selected {
            validate_unit(&m.unit_id)?;
            ensure!(
                m.unit_id != ORGANIZATION_CONTROL_UNIT_ID,
                "organization control is not an ordinary literature entry"
            );
            validate_plan(&m.plan_id)?;
            ensure!(
                selected_ids.insert(m.unit_id.as_str()),
                "duplicate selected unit"
            );
        }
        let mut deleted = BTreeSet::new();
        for unit in tombstones {
            validate_unit(unit)?;
            ensure!(deleted.insert(unit.as_str()), "duplicate tombstone unit");
            // A selected committed native deletion revision may be
            // published and then explicitly tombstoned in the same catalog.
            // The exact latest native history reference is preserved.
        }
        self.prepare_catalog()?;
        let (head, tag) = self.ensure_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)?;
        ensure!(
            head.plan_id.as_deref() == expected_catalog,
            "catalog synchronization conflict: expected catalog differs from current {}",
            head.plan_id.as_deref().unwrap_or("<empty>")
        );
        if candidate_id.is_some() {
            ensure!(
                head.manifest_sha256.as_deref() == expected_hash,
                "authenticated catalog predecessor digest changed"
            );
        }
        let previous = if head.plan_id.is_some() {
            Some(self.read_catalog_manifest(&head, key)?)
        } else {
            None
        };
        let mut entries: BTreeMap<String, CatalogEntry> = previous
            .as_ref()
            .map(|c| {
                c.entries
                    .iter()
                    .map(|e| (e.unit_id.clone(), e.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for supplied in selected {
            let prior = entries.get(&supplied.unit_id);
            // Existing authenticated catalog refs are themselves evidence
            // of a committed unit version, even if DIRHEAD is later advanced
            // or unavailable. New refs must resolve through unit history.
            let (actual, source_head) = match prior {
                Some(old) if old.plan_id == supplied.plan_id => {
                    (self.read_catalog_entry(old, key)?, entry_pointer(old))
                }
                _ => self.committed_unit_revision(&supplied.unit_id, &supplied.plan_id, key)?,
            };
            ensure!(
                actual == *supplied,
                "supplied unit manifest differs from authenticated committed revision: {}",
                supplied.unit_id
            );
            self.check_catalog_reference(&actual, key)?;
            entries.insert(
                actual.unit_id.clone(),
                CatalogEntry {
                    unit_id: actual.unit_id,
                    plan_id: actual.plan_id,
                    manifest_sha256: source_head
                        .manifest_sha256
                        .context("committed manifest hash missing")?,
                    tree_sha256: actual.tree_sha256,
                    tombstone: actual.transport.as_ref().is_some_and(|d| d.tombstone),
                    transport: actual.transport,
                },
            );
        }
        for id in deleted {
            let entry = entries
                .get_mut(id)
                .with_context(|| format!("cannot tombstone unknown catalog unit {id}"))?;
            ensure!(
                entry.transport.as_ref().is_none_or(|d| d.tombstone),
                "typed unit deletion requires actual authenticated native tombstone revision"
            );
            entry.tombstone = true;
        }
        let control_entry = if let Some(supplied) = organization_control {
            ensure!(
                supplied.unit_id == ORGANIZATION_CONTROL_UNIT_ID
                    && supplied
                        .transport
                        .as_ref()
                        .is_some_and(|d| d.kind == UnitTransportKind::OrganizationControl),
                "invalid organization control candidate"
            );
            let (actual, pointer) =
                self.committed_unit_revision(ORGANIZATION_CONTROL_UNIT_ID, &supplied.plan_id, key)?;
            ensure!(
                &actual == supplied,
                "organization control candidate differs from authenticated committed revision"
            );
            self.check_catalog_reference(&actual, key)?;
            Some(CatalogEntry {
                unit_id: actual.unit_id,
                plan_id: actual.plan_id,
                manifest_sha256: pointer
                    .manifest_sha256
                    .context("organization control manifest hash missing")?,
                tree_sha256: actual.tree_sha256,
                tombstone: false,
                transport: actual.transport,
            })
        } else {
            previous
                .as_ref()
                .and_then(|c| c.organization_control.clone())
        };
        ensure!(
            control_entry.is_none()
                || organization_control.is_some()
                || metadata
                    .is_none_or(|m| previous.as_ref().and_then(|c| c.metadata.as_ref()) == Some(m)),
            "metadata changed without matching organization control candidate"
        );
        // All carried-forward exact refs were authenticated by the prior
        // committed catalog and are not newly introduced. Don't refetch
        // unrelated library metadata/media on every single-unit edit.
        self.publish_catalog_candidate(
            &head,
            &tag,
            entries.into_values().collect(),
            previous.as_ref(),
            metadata
                .cloned()
                .or_else(|| previous.as_ref().and_then(|p| p.metadata.clone())),
            control_entry,
            key,
            candidate_id,
        )
    }

    /// Explicitly restore the active set of a historical committed catalog
    /// as a NEW catalog revision, against an exact current catalog ID. Units
    /// added after the target catalog become tombstones rather than losing
    /// their last immutable reference. All target active files are verified
    /// against their exact historical manifests and remote chunk metadata.
    /// This does not overwrite individual unit heads or old catalogs.
    pub fn restore_library_catalog(
        &self,
        target_catalog_id: &str,
        expected_current_catalog: &str,
        key: &dyn WireKey,
    ) -> Result<LibraryCatalog> {
        self.ensure_wire_key(key)?;
        validate_plan(target_catalog_id)?;
        validate_plan(expected_current_catalog)?;
        self.probe_webdav_write_capabilities()?;
        let (head, tag) = self
            .get_pointer(CATALOG_POINTER, key, CATALOG_CONTEXT)?
            .context("no committed catalog")?;
        ensure!(
            head.plan_id.as_deref() == Some(expected_current_catalog),
            "catalog changed before explicit restore"
        );
        let previous = self.read_catalog_manifest(&head, key)?;
        let target = self.catalog_from_head(&head, Some(target_catalog_id), key)?;
        ensure!(!previous.entries.iter().any(|e|e.transport.is_some() && !e.tombstone && !target.entries.iter().any(|t|t.unit_id==e.unit_id)),
            "historical catalog restore would synthesize a typed tombstone; explicitly delete native units first");
        ensure!(target.organization_control.is_some() || target.metadata.is_none() || previous.organization_control.is_none() || target.metadata==previous.metadata,
            "historical metadata has no matching organization control; restore native organization explicitly");
        let mut entries: BTreeMap<String, CatalogEntry> = previous
            .entries
            .iter()
            .map(|entry| {
                let mut tombstone = entry.clone();
                tombstone.tombstone = true;
                (entry.unit_id.clone(), tombstone)
            })
            .collect();
        if let Some(control) = &target.organization_control {
            self.check_catalog_reference(&self.read_catalog_entry(control, key)?, key)?;
        }
        for entry in target.entries {
            if !entry.tombstone {
                let exact = self.read_catalog_entry(&entry, key)?;
                self.check_catalog_reference(&exact, key)?;
            }
            entries.insert(entry.unit_id.clone(), entry);
        }
        self.publish_catalog_candidate(
            &head,
            &tag,
            entries.into_values().collect(),
            Some(&previous),
            target.metadata.or_else(|| previous.metadata.clone()),
            target
                .organization_control
                .or_else(|| previous.organization_control.clone()),
            key,
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_is_sorted_and_tombstones_retain_exact_reference() {
        let id = Uuid::new_v4().to_string();
        let entry = CatalogEntry {
            unit_id: "a".into(),
            plan_id: Uuid::new_v4().to_string(),
            manifest_sha256: sha(b"manifest"),
            tree_sha256: sha(b"tree"),
            tombstone: true,
            transport: None,
        };
        let mut catalog = LibraryCatalog {
            format_version: 1,
            catalog_id: id.clone(),
            parent_catalog_id: None,
            parent_manifest_sha256: None,
            entries: vec![entry.clone()],
            metadata: None,
            organization_control: None,
        };
        assert!(validate_catalog(&catalog, &id).is_ok());
        let mut other = entry;
        other.unit_id = "A".into();
        catalog.entries.insert(0, other);
        assert!(validate_catalog(&catalog, &id).is_err());
        catalog.entries.pop();
        catalog.parent_catalog_id = Some(id.clone());
        catalog.parent_manifest_sha256 = Some(sha(b"self"));
        assert!(validate_catalog(&catalog, &id).is_err());
    }
}
