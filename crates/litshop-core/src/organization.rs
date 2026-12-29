//! Authoritative library organization. Unit memberships remain in self-contained
//! manifests; definitions and empty folders live in a separate immutable journal.
use super::*;
mod source_feed;
pub use source_feed::{FeedArchiveCell, SourceFeedSubscriptionFields, SourceFeedSubscriptionReceipt};
pub(super) use source_feed::union_source_feed_receipts;

const ORGANIZATION_MAGIC: &str = "LIT-LIBRARY-ORGANIZATION";
const ORGANIZATION_VERSION: u32 = 1;
const PREFIX: &str = "lit-collection:";
const PATH_HINT_PREFIX: &str = "lit.collection.path/";
const MAX_DEFINITIONS: usize = 50_000;
const MAX_SOURCE_SEARCH_RECEIPTS: usize = 4096;
const MAX_SOURCE_SEARCH_TOTAL_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CollectionDefinition {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSearchDefinition {
    pub id: String,
    pub name: String,
    pub query: SearchQuery,
    pub deleted: bool,
}
impl PartialEq for SavedSearchDefinition {
    fn eq(&self, other: &Self) -> bool {
        let a = &self.query;
        let b = &other.query;
        self.id == other.id
            && self.name == other.name
            && self.deleted == other.deleted
            && a.text == b.text
            && a.tags == b.tags
            && a.collections == b.collections
            && a.creators == b.creators
            && a.kinds == b.kinds
            && a.limit == b.limit
    }
}
impl Eq for SavedSearchDefinition {}

/// Archived Zotero query evidence is not a native executable saved search.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceSavedSearchReceipt {
    pub sha256: String,
    pub source_namespace: String,
    pub source_library_id: i64,
    pub source_key: String,
    pub source_search_id: i64,
    pub evidence: serde_json::Value,
}
impl SourceSavedSearchReceipt {
    pub fn new(
        source_namespace: String, source_library_id: i64, source_key: String,
        source_search_id: i64, evidence: serde_json::Value,
    ) -> Result<Self> {
        let mut receipt = Self {
            sha256: String::new(), source_namespace, source_library_id, source_key,
            source_search_id, evidence,
        };
        receipt.sha256 = receipt.digest()?;
        Ok(receipt)
    }
    fn digest(&self) -> Result<String> {
        ensure!(self.source_namespace.len() == 64 &&
            self.source_namespace.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid archived search source namespace");
        ensure!(!self.source_key.is_empty() && self.source_key.len() <= 256 &&
            !self.source_key.chars().any(char::is_control), "invalid archived search source key");
        ensure!(self.evidence.is_object(), "invalid archived search evidence");
        let bytes = serde_json::to_vec(&(
            "lit-zotero-saved-search-v1", &self.source_namespace, self.source_library_id,
            &self.source_key, self.source_search_id, &self.evidence,
        ))?;
        ensure!(bytes.len() <= 256 * 1024, "archived search receipt too large");
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

pub(super) fn union_source_search_receipts<'a>(
    snapshots: impl IntoIterator<Item=&'a OrganizationSnapshot>,
) -> Result<Vec<SourceSavedSearchReceipt>> {
    let mut result = BTreeMap::<String, SourceSavedSearchReceipt>::new();
    let mut total_bytes = 2usize; // JSON array brackets
    for snapshot in snapshots {
        for receipt in &snapshot.source_saved_search_receipts {
            ensure!(receipt.digest()? == receipt.sha256, "archived search receipt digest mismatch");
            if let Some(old) = result.get(&receipt.sha256) {
                ensure!(old == receipt, "archived search receipt collision");
            } else {
                ensure!(result.len() < MAX_SOURCE_SEARCH_RECEIPTS, "too many archived source searches");
                total_bytes = total_bytes.checked_add(serde_json::to_vec(receipt)?.len() + 1)
                    .context("archived source search receipt size overflow")?;
                ensure!(total_bytes <= MAX_SOURCE_SEARCH_TOTAL_BYTES,
                    "archived source search receipts exceed organization bound");
                result.insert(receipt.sha256.clone(), receipt.clone());
            }
        }
    }
    Ok(result.into_values().collect())
}
pub(super) fn ensure_archived_source_receipts_retained(
    previous: &OrganizationSnapshot, next: &OrganizationSnapshot,
) -> Result<()> {
    ensure!(union_source_search_receipts([previous,next])? == next.source_saved_search_receipts,
        "archived source search evidence cannot be removed or rewritten");
    ensure!(union_source_feed_receipts([previous,next])? == next.source_feed_subscription_receipts,
        "archived source feed evidence cannot be removed or rewritten");
    Ok(())
}

/// Synchronized content, independent of a device-local monotonic revision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrganizationSnapshot {
    pub format_version: u32,
    pub collections: Vec<CollectionDefinition>,
    pub saved_searches: Vec<SavedSearchDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_saved_search_receipts: Vec<SourceSavedSearchReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_feed_subscription_receipts: Vec<SourceFeedSubscriptionReceipt>,
}
impl Default for OrganizationSnapshot {
    fn default() -> Self {
        Self {
            format_version: ORGANIZATION_VERSION,
            collections: vec![],
            saved_searches: vec![],
            source_saved_search_receipts: vec![],
            source_feed_subscription_receipts: vec![],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryOrganization {
    pub revision: u64,
    pub collections: Vec<CollectionDefinition>,
    pub saved_searches: Vec<SavedSearchDefinition>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_saved_search_receipts: Vec<SourceSavedSearchReceipt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_feed_subscription_receipts: Vec<SourceFeedSubscriptionReceipt>,
}
impl LibraryOrganization {
    pub fn snapshot(&self) -> OrganizationSnapshot {
        OrganizationSnapshot {
            format_version: ORGANIZATION_VERSION,
            collections: self.collections.clone(),
            saved_searches: self.saved_searches.clone(),
            source_saved_search_receipts: self.source_saved_search_receipts.clone(),
            source_feed_subscription_receipts: self.source_feed_subscription_receipts.clone(),
        }
    }
}
/// Durable semantic-merge evidence. The exact local snapshot is the previous
/// immutable journal record; common ancestor and remote snapshot are retained here.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrganizationMergeAudit {
    pub revision: u64,
    pub plan_id: String,
    pub base: Option<OrganizationSnapshot>,
    pub local_sha256: String,
    pub remote_sha256: String,
    pub target_sha256: String,
    pub remote: OrganizationSnapshot,
    pub choices: BTreeMap<String, OrganizationMergeChoice>,
}
impl OrganizationMergeAudit {
    fn verify(
        &self,
        revision: u64,
        local: &OrganizationSnapshot,
        target: &OrganizationSnapshot,
    ) -> Result<()> {
        ensure!(
            self.revision == revision,
            "organization merge audit revision mismatch"
        );
        ensure!(
            self.base
                .as_ref()
                .map(canonical_organization_snapshot)
                .transpose()?
                == self.base
                && canonical_organization_snapshot(&self.remote)? == self.remote,
            "non-canonical organization merge audit"
        );
        let replay = preview_organization_merge_with_choices(
            self.base.as_ref(),
            local,
            &self.remote,
            &self.choices,
        )?;
        ensure!(
            replay.plan_id == self.plan_id
                && replay.local_sha256 == self.local_sha256
                && replay.remote_sha256 == self.remote_sha256
                && self.target_sha256 == organization_content_digest(target)?
                && replay.candidate.as_ref() == Some(target),
            "organization merge audit proof/target mismatch"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct OrganizationRecord {
    format: String,
    revision: u64,
    previous_sha256: Option<String>,
    content_sha256: String,
    snapshot: OrganizationSnapshot,
    // Omitting absent evidence preserves old record canonical hashes exactly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merge_audit: Option<OrganizationMergeAudit>,
}

fn store_state(record: &OrganizationRecord) -> LibraryOrganization {
    LibraryOrganization {
        revision: record.revision,
        collections: record.snapshot.collections.clone(),
        saved_searches: record.snapshot.saved_searches.clone(),
        source_saved_search_receipts: record.snapshot.source_saved_search_receipts.clone(),
        source_feed_subscription_receipts: record.snapshot.source_feed_subscription_receipts.clone(),
    }
}

pub fn collection_membership_key(id: &str) -> Result<String> {
    validate_id(id)?;
    Ok(format!("{PREFIX}{id}"))
}
pub fn collection_id_from_membership(value: &str) -> Option<&str> {
    let id = value.strip_prefix(PREFIX)?;
    validate_id(id).ok()?;
    Some(id)
}

/// Human-readable historical membership hint carried in an independent .lit.
pub fn collection_path_hint<'a>(metadata: &'a Metadata, id: &str) -> Option<&'a str> {
    let key = collection_membership_key(id).ok()?;
    if !metadata.collections.contains(&key) {
        return None;
    }
    metadata
        .extra
        .get(&format!("{PATH_HINT_PREFIX}{id}"))
        .map(String::as_str)
        .filter(|path| !path.trim().is_empty())
}

fn normalized_name(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.len() <= 512,
        "invalid organization name"
    );
    ensure!(
        !name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\'),
        "organization name contains a separator or control character"
    );
    Ok(name.into())
}

fn validate_query(query: &SearchQuery) -> Result<()> {
    ensure!(
        query.text.len() <= 4096
            && query.text.split_whitespace().count() <= 32
            && !query.text.contains('\0')
            && query.limit > 0
            && query.limit <= 500,
        "invalid saved-search text/limit"
    );
    ensure!(
        query.tags.len() + query.collections.len() + query.creators.len() <= 64,
        "too many saved-search facet filters"
    );
    for facet in query
        .tags
        .iter()
        .chain(&query.collections)
        .chain(&query.creators)
    {
        ensure!(
            !facet.trim().is_empty()
                && facet.trim().to_lowercase().len() <= 1024
                && !facet.contains('\0'),
            "invalid saved search facet"
        );
    }
    ensure!(
        query.kinds.len() <= 5
            && query.kinds.iter().collect::<BTreeSet<_>>().len() == query.kinds.len(),
        "duplicate or excessive source kinds"
    );
    Ok(())
}

/// Validate and sort by UUID before digesting or applying. Deleted nodes retain their
/// stable IDs and original parent. Active children may never target deleted parents.
/// All parent graphs, including tombstones, must remain acyclic.
pub fn canonical_organization_snapshot(
    snapshot: &OrganizationSnapshot,
) -> Result<OrganizationSnapshot> {
    ensure!(
        snapshot.format_version == ORGANIZATION_VERSION,
        "unsupported organization snapshot"
    );
    ensure!(
        snapshot.collections.len() + snapshot.saved_searches.len() <= MAX_DEFINITIONS,
        "too many organization definitions"
    );
    let mut out = snapshot.clone();
    out.collections.sort_by(|a, b| a.id.cmp(&b.id));
    out.saved_searches.sort_by(|a, b| a.id.cmp(&b.id));
    let mut ids = BTreeSet::new();
    let mut siblings = BTreeSet::new();
    let by_id = out
        .collections
        .iter()
        .map(|c| (c.id.as_str(), c))
        .collect::<BTreeMap<_, _>>();
    for c in &out.collections {
        validate_id(&c.id)?;
        ensure!(ids.insert(c.id.clone()), "duplicate collection UUID");
        ensure!(
            normalized_name(&c.name)? == c.name,
            "non-canonical collection name"
        );
        if let Some(p) = &c.parent_id {
            let parent = by_id
                .get(p.as_str())
                .ok_or_else(|| anyhow!("missing collection parent"))?;
            ensure!(
                c.deleted || !parent.deleted,
                "active collection has deleted parent"
            );
        }
        if !c.deleted {
            ensure!(
                siblings.insert((c.parent_id.clone(), c.name.to_lowercase())),
                "duplicate collection name under parent"
            );
        }
    }
    // Iterative traversal with cached depth; malformed/deep remote trees cannot
    // overflow a reader's recursive rendering stack.
    let mut depths = BTreeMap::new();
    for c in &out.collections {
        let mut chain = Vec::new();
        let mut visited = BTreeSet::new();
        let mut current = Some(c.id.as_str());
        let mut depth = 0usize;
        while let Some(id) = current {
            if let Some(known) = depths.get(id) {
                depth = *known;
                break;
            }
            ensure!(visited.insert(id), "collection parent cycle");
            chain.push(id);
            ensure!(chain.len() <= 128, "collection nesting exceeds 128 levels");
            current = by_id[id].parent_id.as_deref();
        }
        for id in chain.into_iter().rev() {
            depth += 1;
            ensure!(depth <= 128, "collection nesting exceeds 128 levels");
            depths.insert(id, depth);
        }
    }
    let mut search_names = BTreeSet::new();
    for search in &out.saved_searches {
        validate_id(&search.id)?;
        ensure!(ids.insert(search.id.clone()), "duplicate organized UUID");
        ensure!(
            normalized_name(&search.name)? == search.name,
            "non-canonical saved search name"
        );
        validate_query(&search.query)?;
        if !search.deleted {
            ensure!(
                search_names.insert(search.name.to_lowercase()),
                "duplicate saved search name"
            );
        }
    }
    ensure!(out.source_saved_search_receipts.len() <= MAX_SOURCE_SEARCH_RECEIPTS, "too many archived source searches");
    out.source_saved_search_receipts.sort_by(|a,b| a.sha256.cmp(&b.sha256));
    let receipts = union_source_search_receipts([&out])?;
    ensure!(receipts == out.source_saved_search_receipts, "duplicate archived source search receipt");
    out.source_feed_subscription_receipts.sort_by(|a,b| a.sha256.cmp(&b.sha256));
    let feeds = union_source_feed_receipts([&out])?;
    ensure!(feeds == out.source_feed_subscription_receipts, "duplicate archived source feed receipt");
    Ok(out)
}
pub fn organization_content_digest(snapshot: &OrganizationSnapshot) -> Result<String> {
    let content = canonical_organization_snapshot(snapshot)?;
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(&content)?)))
}

fn record_path(revision: u64) -> String {
    format!("organization/revisions/{revision:020}/state.json")
}
fn record_digest(record: &OrganizationRecord) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(record)?)))
}
fn visit_records(
    root: &Path,
    mut visit: impl FnMut(OrganizationRecord) -> Result<()>,
) -> Result<()> {
    let base = root.join("organization");
    match fs::symlink_metadata(&base) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
        Ok(_) => checked_dir(&base)?,
    };
    let dir = base.join("revisions");
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ensure!(
                fs::read_dir(&base)?.next().is_none(),
                "organization journal directory missing"
            );
            // Crash between creating the two empty directories before the first commit.
            return Ok(());
        }
        Err(e) => return Err(e.into()),
        Ok(_) => checked_dir(&dir)?,
    };
    let mut numbers = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("invalid organization revision path"))?;
        // Old interrupted staging directories are intentionally never authoritative.
        if name.starts_with(".staging-") {
            ensure!(
                entry.file_type()?.is_dir() && !entry.file_type()?.is_symlink(),
                "invalid organization staging entry"
            );
            continue;
        }
        ensure!(
            entry.file_type()?.is_dir()
                && !entry.file_type()?.is_symlink()
                && name.len() == 20
                && name.bytes().all(|b| b.is_ascii_digit()),
            "unexpected organization revision entry"
        );
        numbers.push(name.parse::<u64>()?);
        ensure!(
            numbers.len() <= MAX_PACKAGE_ENTRIES,
            "too many organization revisions"
        );
    }
    numbers.sort_unstable();
    let mut previous = None;
    let mut previous_snapshot = OrganizationSnapshot::default();
    for (i, rev) in numbers.into_iter().enumerate() {
        ensure!(rev == i as u64 + 1, "missing organization revision");
        let record: OrganizationRecord = read_json(&checked_file(root, &record_path(rev))?)?;
        ensure!(
            record.format == ORGANIZATION_MAGIC
                && record.revision == rev
                && record.previous_sha256 == previous,
            "organization revision identity or ancestry mismatch"
        );
        ensure!(
            canonical_organization_snapshot(&record.snapshot)? == record.snapshot
                && organization_content_digest(&record.snapshot)? == record.content_sha256,
            "organization content digest mismatch"
        );
        ensure_archived_source_receipts_retained(&previous_snapshot, &record.snapshot)?;
        if let Some(audit) = &record.merge_audit {
            audit.verify(rev, &previous_snapshot, &record.snapshot)?;
        }
        previous_snapshot = record.snapshot.clone();
        previous = Some(record_digest(&record)?);
        visit(record)?;
    }
    Ok(())
}

fn read_latest(root: &Path) -> Result<Option<OrganizationRecord>> {
    let mut latest = None;
    visit_records(root, |record| {
        latest = Some(record);
        Ok(())
    })?;
    Ok(latest)
}
fn state_from_record(record: Option<&OrganizationRecord>) -> LibraryOrganization {
    record.map(store_state).unwrap_or(LibraryOrganization {
        revision: 0,
        collections: vec![],
        saved_searches: vec![],
        source_saved_search_receipts: vec![],
        source_feed_subscription_receipts: vec![],
    })
}
fn publish(root: &Path, record: &OrganizationRecord) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(record)?;
    bytes.push(b'\n');
    publish_bytes(root, record.revision, &bytes)
}
fn publish_bytes(root: &Path, revision: u64, bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "organization revision too large"
    );
    let base = root.join("organization");
    let parent = base.join("revisions");
    fs::create_dir_all(&parent)?;
    checked_dir(&base)?;
    checked_dir(&parent)?;
    sync_dir(root)?;
    sync_dir(&base)?;
    let dest = parent.join(format!("{revision:020}"));
    ensure!(!dest.exists(), "organization revision already present");
    let tmp = parent.join(format!(".staging-{}", Uuid::new_v4()));
    fs::create_dir(&tmp)?;
    let stage = Stage { path: tmp };
    {
        let mut file = create_new(&stage.path.join("state.json"))?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    sync_dir(&stage.path)?;
    fs::rename(&stage.path, &dest)?;
    sync_dir(&parent)?;
    Ok(())
}

impl LibraryReader {
    pub fn organization(&self) -> Result<LibraryOrganization> {
        Ok(state_from_record(read_latest(self.root())?.as_ref()))
    }
    pub fn organization_snapshot(&self) -> Result<OrganizationSnapshot> {
        Ok(self.organization()?.snapshot())
    }
}
impl Library {
    pub fn organization(&self) -> Result<LibraryOrganization> {
        Ok(state_from_record(read_latest(self.root())?.as_ref()))
    }
    pub fn organization_snapshot(&self) -> Result<OrganizationSnapshot> {
        Ok(self.organization()?.snapshot())
    }
    pub fn organization_history(&self) -> Result<Vec<LibraryOrganization>> {
        let mut history = Vec::new();
        visit_records(self.root(), |r| {
            history.push(store_state(&r));
            Ok(())
        })?;
        Ok(history)
    }
    pub fn organization_merge_history(&self) -> Result<Vec<OrganizationMergeAudit>> {
        let mut history = Vec::new();
        visit_records(self.root(), |r| {
            if let Some(audit) = r.merge_audit {
                history.push(audit);
            }
            Ok(())
        })?;
        Ok(history)
    }

    /// Publish one semantic merge revision, retaining the authenticated remote
    /// snapshot and proof without ever making it an intermediate visible state.
    /// Exact retry of the latest recorded merge is idempotent. A coincidentally
    /// equal target without the proof is not accepted when local differs.
    pub fn apply_organization_merge(
        &mut self,
        expected_revision: u64,
        preview: &OrganizationMergePreview,
        base: Option<&OrganizationSnapshot>,
        local: &OrganizationSnapshot,
        remote: &OrganizationSnapshot,
        choices: &BTreeMap<String, OrganizationMergeChoice>,
    ) -> Result<()> {
        let target = resolve_organization_merge(preview, base, local, remote, choices)?;
        let base = base.map(canonical_organization_snapshot).transpose()?;
        let local = canonical_organization_snapshot(local)?;
        let remote = canonical_organization_snapshot(remote)?;
        let previous = read_latest(self.root())?;
        let current = state_from_record(previous.as_ref());
        ensure!(
            current.revision == expected_revision,
            "stale organization revision"
        );
        let audit = OrganizationMergeAudit {
            revision: current.revision,
            plan_id: preview.plan_id.clone(),
            base,
            local_sha256: organization_content_digest(&local)?,
            remote_sha256: organization_content_digest(&remote)?,
            target_sha256: organization_content_digest(&target)?,
            remote,
            choices: choices.clone(),
        };
        if current.snapshot() == target
            && previous.as_ref().and_then(|r| r.merge_audit.as_ref()) == Some(&audit)
        {
            return Ok(());
        }
        ensure!(
            current.snapshot() == local,
            "stale organization merge local snapshot or missing merge audit"
        );
        let revision = current
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow!("organization revision overflow"))?;
        let mut audit = audit;
        audit.revision = revision;
        audit.verify(revision, &local, &target)?;
        let record = OrganizationRecord {
            format: ORGANIZATION_MAGIC.into(),
            revision,
            previous_sha256: previous.as_ref().map(record_digest).transpose()?,
            content_sha256: organization_content_digest(&target)?,
            snapshot: target,
            merge_audit: Some(audit),
        };
        publish(self.root(), &record)
    }
    /// Conditional content replacement for an authenticated sync plan. Device-local
    /// revision remains monotonic; prior local definitions are retained in history.
    pub fn apply_organization_snapshot(
        &mut self,
        expected: &OrganizationSnapshot,
        remote: &OrganizationSnapshot,
    ) -> Result<()> {
        let current = self.organization()?;
        ensure!(
            current.snapshot() == canonical_organization_snapshot(expected)?,
            "stale organization snapshot"
        );
        self.commit_organization(current.revision, remote)
    }
    pub fn apply_organization(
        &mut self,
        expected: &LibraryOrganization,
        remote: &LibraryOrganization,
    ) -> Result<()> {
        ensure!(
            &self.organization()? == expected,
            "stale organization revision"
        );
        self.commit_organization(expected.revision, &remote.snapshot())
    }
    fn commit_organization(&mut self, expected: u64, next: &OrganizationSnapshot) -> Result<()> {
        let previous = read_latest(self.root())?;
        let current = state_from_record(previous.as_ref());
        ensure!(current.revision == expected, "stale organization revision");
        let next = canonical_organization_snapshot(next)?;
        ensure_archived_source_receipts_retained(&current.snapshot(), &next)?;
        if current.snapshot() == next {
            return Ok(());
        }
        let record = OrganizationRecord {
            format: ORGANIZATION_MAGIC.into(),
            revision: expected
                .checked_add(1)
                .ok_or_else(|| anyhow!("organization revision overflow"))?,
            previous_sha256: previous.as_ref().map(record_digest).transpose()?,
            content_sha256: organization_content_digest(&next)?,
            snapshot: next,
            merge_audit: None,
        };
        publish(self.root(), &record)
    }
    pub fn restore_organization_revision(&mut self, expected: u64, revision: u64) -> Result<()> {
        let mut snapshot = (revision == 0).then(OrganizationSnapshot::default);
        visit_records(self.root(), |record| {
            if record.revision == revision {
                snapshot = Some(record.snapshot);
            }
            Ok(())
        })?;
        let mut snapshot = snapshot.ok_or_else(|| anyhow!("organization revision unknown"))?;
        snapshot.source_saved_search_receipts =
            union_source_search_receipts([&snapshot, &self.organization()?.snapshot()])?;
        snapshot.source_feed_subscription_receipts =
            union_source_feed_receipts([&snapshot, &self.organization()?.snapshot()])?;
        self.commit_organization(expected, &snapshot)
    }
    pub fn create_collection(
        &mut self,
        expected: u64,
        name: &str,
        parent: Option<&str>,
    ) -> Result<String> {
        let mut snapshot = self.organization()?.snapshot();
        let id = Uuid::new_v4().to_string();
        snapshot.collections.push(CollectionDefinition {
            id: id.clone(),
            name: normalized_name(name)?,
            parent_id: parent.map(str::to_owned),
            deleted: false,
        });
        self.commit_organization(expected, &snapshot)?;
        Ok(id)
    }
    fn edit_collection(
        &mut self,
        expected: u64,
        id: &str,
        edit: impl FnOnce(&mut CollectionDefinition) -> Result<()>,
    ) -> Result<()> {
        let mut snapshot = self.organization()?.snapshot();
        let collection = snapshot
            .collections
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or_else(|| anyhow!("collection not found"))?;
        edit(collection)?;
        self.commit_organization(expected, &snapshot)
    }
    pub fn rename_collection(&mut self, expected: u64, id: &str, name: &str) -> Result<()> {
        self.edit_collection(expected, id, |c| {
            ensure!(!c.deleted, "collection deleted");
            c.name = normalized_name(name)?;
            Ok(())
        })
    }
    pub fn move_collection(&mut self, expected: u64, id: &str, parent: Option<&str>) -> Result<()> {
        self.edit_collection(expected, id, |c| {
            ensure!(!c.deleted, "collection deleted");
            c.parent_id = parent.map(str::to_owned);
            Ok(())
        })
    }
    /// Delete a definition, not its items. Active children must first be moved/deleted.
    pub fn delete_collection(&mut self, expected: u64, id: &str) -> Result<()> {
        self.edit_collection(expected, id, |c| {
            c.deleted = true;
            Ok(())
        })
    }
    pub fn restore_collection(&mut self, expected: u64, id: &str) -> Result<()> {
        self.edit_collection(expected, id, |c| {
            c.deleted = false;
            Ok(())
        })
    }
    pub fn collection_path(&self, id: &str) -> Result<String> {
        let org = self.organization()?;
        let by_id = org
            .collections
            .iter()
            .map(|c| (c.id.as_str(), c))
            .collect::<BTreeMap<_, _>>();
        let mut parts = Vec::new();
        let mut current = Some(id);
        while let Some(i) = current {
            let c = by_id.get(i).ok_or_else(|| anyhow!("unknown collection"))?;
            ensure!(!c.deleted, "collection deleted");
            parts.push(c.name.as_str());
            current = c.parent_id.as_deref();
        }
        parts.reverse();
        Ok(parts.join("/"))
    }
    pub fn collection_members(&self, id: &str) -> Result<Vec<ItemSummary>> {
        let key = collection_membership_key(id)?;
        ensure!(
            self.organization()?
                .collections
                .iter()
                .any(|c| c.id == id && !c.deleted),
            "unknown/deleted collection"
        );
        let mut stmt=self.db.prepare("SELECT i.id,i.title,i.revision FROM items i WHERE EXISTS(SELECT 1 FROM facets f WHERE f.unit_id=i.id AND f.kind='collection' AND f.folded=?1) ORDER BY i.title COLLATE NOCASE,i.id")?;
        let rows = stmt.query_map([key], |r| {
            Ok(ItemSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                revision: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    /// Bounded indexed collection viewport with the same ordering as list_page.
    pub fn collection_members_page(
        &self,
        id: &str,
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<ItemPage> {
        ensure!((1..=1000).contains(&limit), "page limit must be 1..1000");
        let key = collection_membership_key(id)?;
        ensure!(
            self.organization()?
                .collections
                .iter()
                .any(|c| c.id == id && !c.deleted),
            "unknown/deleted collection"
        );
        let common="SELECT i.id,i.title,i.revision FROM items i WHERE EXISTS(SELECT 1 FROM facets f WHERE f.unit_id=i.id AND f.kind='collection' AND f.folded=?1)";
        let row = |r: &rusqlite::Row<'_>| {
            Ok(ItemSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                revision: r.get(2)?,
            })
        };
        let mut items = if let Some(after) = after {
            let sql=format!("{common} AND (i.title COLLATE NOCASE,i.id)>(?2,?3) ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?4");
            let mut stmt = self.db.prepare(&sql)?;
            let rows = stmt.query_map(params![key, after.title, after.id, limit + 1], row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let sql = format!("{common} ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?2");
            let mut stmt = self.db.prepare(&sql)?;
            let rows = stmt.query_map(params![key, limit + 1], row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let next = if items.len() > limit {
            items.truncate(limit);
            items.last().map(|i| ListCursor {
                title: i.title.clone(),
                id: i.id.clone(),
            })
        } else {
            None
        };
        Ok(ItemPage { items, next })
    }
    pub fn set_collection_membership(
        &mut self,
        unit: &str,
        expected_unit_revision: u64,
        collection_id: &str,
        member: bool,
    ) -> Result<()> {
        let key = collection_membership_key(collection_id)?;
        let mut m = self.load(unit)?;
        ensure!(
            m.revision == expected_unit_revision && !m.deleted,
            "stale or deleted unit"
        );
        let hint_key = format!("{PATH_HINT_PREFIX}{collection_id}");
        if member {
            // Current definition wins; the path is a historical fallback only.
            let path = self.collection_path(collection_id)?;
            let has_member = m.metadata.collections.contains(&key);
            let same_hint = m.metadata.extra.get(&hint_key) == Some(&path);
            if has_member && same_hint {
                return Ok(());
            }
            if !has_member {
                m.metadata.collections.push(key);
            }
            m.metadata.extra.insert(hint_key, path);
        } else {
            let old = m.metadata.collections.len();
            m.metadata.collections.retain(|c| c != &key);
            let removed_hint = m.metadata.extra.remove(&hint_key).is_some();
            if old == m.metadata.collections.len() && !removed_hint {
                return Ok(());
            }
        }
        self.set_item_fields(unit, expected_unit_revision, None, m.metadata)
    }
    pub fn create_saved_search(
        &mut self,
        expected: u64,
        name: &str,
        query: SearchQuery,
    ) -> Result<String> {
        let mut snapshot = self.organization()?.snapshot();
        let id = Uuid::new_v4().to_string();
        snapshot.saved_searches.push(SavedSearchDefinition {
            id: id.clone(),
            name: normalized_name(name)?,
            query,
            deleted: false,
        });
        self.commit_organization(expected, &snapshot)?;
        Ok(id)
    }
    pub fn update_saved_search(
        &mut self,
        expected: u64,
        id: &str,
        name: &str,
        query: SearchQuery,
    ) -> Result<()> {
        let mut snapshot = self.organization()?.snapshot();
        let s = snapshot
            .saved_searches
            .iter_mut()
            .find(|s| s.id == id && !s.deleted)
            .ok_or_else(|| anyhow!("saved search not found"))?;
        s.name = normalized_name(name)?;
        s.query = query;
        self.commit_organization(expected, &snapshot)
    }
    pub fn delete_saved_search(&mut self, expected: u64, id: &str) -> Result<()> {
        let mut snapshot = self.organization()?.snapshot();
        let s = snapshot
            .saved_searches
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| anyhow!("saved search not found"))?;
        s.deleted = true;
        self.commit_organization(expected, &snapshot)
    }
    pub fn run_saved_search(&self, id: &str) -> Result<Vec<SearchHit>> {
        let org = self.organization()?;
        let s = org
            .saved_searches
            .iter()
            .find(|s| s.id == id && !s.deleted)
            .ok_or_else(|| anyhow!("saved search not found"))?;
        self.search_advanced(&s.query)
    }
}

/// Verified authoritative organization files for backup. Staging files omitted.
pub(crate) fn inventory(root: &Path) -> Result<Vec<StoredFile>> {
    let mut files = Vec::new();
    visit_records(root, |record| {
        let relative_path = record_path(record.revision);
        let bytes = fs::read(checked_file(root, &relative_path)?)?;
        ensure!(
            bytes.len() as u64 <= MAX_JSON_BYTES,
            "organization record too large"
        );
        files.push(StoredFile {
            relative_path,
            sha256: hex::encode(Sha256::digest(&bytes)),
            size: bytes.len() as u64,
        });
        Ok(())
    })?;
    Ok(files)
}
pub(crate) fn copy_history(source: &Path, dest: &Path, expected: &[StoredFile]) -> Result<()> {
    ensure!(
        inventory(source)? == expected,
        "organization history differs from catalog"
    );
    for f in expected {
        ensure!(
            store_file(
                dest,
                &f.relative_path,
                &checked_file(source, &f.relative_path)?
            )? == *f,
            "organization changed during copy"
        );
    }
    ensure!(
        inventory(dest)? == expected,
        "copied organization history invalid"
    );
    Ok(())
}
pub(crate) fn restore_history(
    source: &Path,
    lib: &mut Library,
    expected: &[StoredFile],
) -> Result<bool> {
    ensure!(
        inventory(source)? == expected,
        "organization history differs from catalog"
    );
    let local = inventory(lib.root())?;
    if local == expected || local.starts_with(expected) {
        return Ok(false);
    }
    ensure!(
        expected.starts_with(&local),
        "divergent library organization history"
    );
    // Full source history verified above; publish exact bytes in prefix order.
    visit_records(source, |record| {
        if record.revision as usize <= local.len() {
            return Ok(());
        }
        let file = &expected[record.revision as usize - 1];
        let bytes = fs::read(checked_file(source, &file.relative_path)?)?;
        ensure!(
            bytes.len() as u64 == file.size && hex::encode(Sha256::digest(&bytes)) == file.sha256,
            "source organization changed during restore"
        );
        publish_bytes(lib.root(), record.revision, &bytes)
    })?;
    ensure!(
        inventory(lib.root())? == expected,
        "restored organization history differs"
    );
    Ok(true)
}

mod control;
pub use control::{inspect_organization_control, OrganizationControlInfo, OrganizationControlMergeRequest};
pub(crate) use control::{copy_retained, retained_inventory};
