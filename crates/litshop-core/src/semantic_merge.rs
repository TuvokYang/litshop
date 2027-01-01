//! Explicit semantic three-way merge of divergent native unit histories.
//! A merge appends a revision to the local history and retains the complete verified
//! incoming branch as an independent nested .lit archive. No remote file is overwritten.
use super::*;
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MergeBaseSide {
    Local,
    Remote,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MergeBranch {
    pub base_revision: u64,
    pub base_sha256: String,
    pub base_side: MergeBaseSide,
    pub local_parent_revision: u64,
    pub local_parent_sha256: String,
    pub remote_revision: u64,
    pub remote_sha256: String,
    pub remote_inventory_sha256: String,
    pub merge_revision: u64,
    pub archive: StoredFile,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnitMergeChoice {
    Local,
    Remote,
    Base,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UnitConflictKind {
    ConcurrentEdit,
    DeletionVsEdit,
    ConcurrentAdd,
    BlockOrder,
    Dependency,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UnitConflict {
    pub id: String,
    pub path: String,
    pub kind: UnitConflictKind,
    pub base: Value,
    pub local: Value,
    pub remote: Value,
    pub preview_truncated: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UnitMergePreview {
    pub unit_id: String,
    pub base_revision: u64,
    pub base_side: MergeBaseSide,
    pub base_sha256: String,
    pub local_revision: u64,
    pub local_sha256: String,
    pub local_inventory_sha256: String,
    pub remote_revision: u64,
    pub remote_sha256: String,
    pub remote_inventory_sha256: String,
    pub conflicts: Vec<UnitConflict>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UnitMergeResult {
    pub unit_id: String,
    pub revision: u64,
    pub manifest_sha256: String,
    pub remote_manifest_sha256: String,
    pub remote_inventory_sha256: String,
    /// Relative path inside the unit; recoverable through .lit and full snapshots.
    pub branch_archive_path: String,
    pub deleted: bool,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
enum Side {
    Base,
    Local,
    Remote,
}
#[derive(Debug, Clone, Serialize)]
struct Pick<T> {
    side: Side,
    value: T,
}
#[derive(Debug, Clone, Serialize)]
struct NoteVersion {
    pick: Pick<Note>,
    document: Option<Value>,
}
#[derive(Debug, Clone)]
enum PlannedNote {
    Picked(Pick<Note>),
    Blocks {
        note_id: String,
        document: Value,
        resources: Vec<Pick<NoteResource>>,
    },
}
#[derive(Debug, Clone)]
enum PlannedAnnotation {
    Picked(Pick<Annotation>),
    Fields {
        id: String,
        attachment_version: u64,
        input: AnnotationInput,
        sides: BTreeSet<u8>,
    },
}
#[derive(Debug, Clone)]
struct Plan {
    title: String,
    deleted: bool,
    metadata: Metadata,
    attachments: Vec<Pick<Attachment>>,
    notes: Vec<PlannedNote>,
    annotations: Vec<PlannedAnnotation>,
    deltas: Vec<Pick<Delta>>,
    ocr_corrections: Vec<Pick<OcrCorrectionRecord>>,
}
struct Branches {
    local_dir: PathBuf,
    remote_dir: PathBuf,
    local: UnitManifest,
    remote: UnitManifest,
    base: UnitManifest,
    base_side: MergeBaseSide,
    local_files: BTreeMap<String, StoredFile>,
    remote_files: BTreeMap<String, StoredFile>,
    local_sha: String,
    remote_sha: String,
    base_sha: String,
    local_inventory_sha: String,
    remote_inventory_sha: String,
}
impl Branches {
    fn dir(&self, side: Side) -> &Path {
        match side {
            Side::Local => &self.local_dir,
            Side::Remote => &self.remote_dir,
            Side::Base => match self.base_side {
                MergeBaseSide::Local => &self.local_dir,
                MergeBaseSide::Remote => &self.remote_dir,
            },
        }
    }
    fn units(&self, side: Side) -> &UnitManifest {
        match side {
            Side::Base => &self.base,
            Side::Local => &self.local,
            Side::Remote => &self.remote,
        }
    }
}
struct Context<'a> {
    choices: &'a BTreeMap<String, UnitMergeChoice>,
    conflicts: Vec<UnitConflict>,
}
fn preview_value(value: Value) -> (Value, bool) {
    const MAX: usize = 16 * 1024;
    let encoded = serde_json::to_string(&value).unwrap_or_default();
    if encoded.len() <= MAX {
        return (value, false);
    }
    let mut end = MAX.min(encoded.len());
    while !encoded.is_char_boundary(end) {
        end -= 1;
    }
    (
        json!({"truncated":true,"sha256":hex::encode(Sha256::digest(encoded.as_bytes())),"json_prefix":&encoded[..end]}),
        true,
    )
}
fn value<T: Serialize>(item: &T) -> Value {
    serde_json::to_value(item).unwrap_or(Value::Null)
}
fn escape_segment(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}
impl<'a> Context<'a> {
    fn choose(
        &mut self,
        path: &str,
        kind: UnitConflictKind,
        b: Value,
        l: Value,
        r: Value,
    ) -> UnitMergeChoice {
        let (b, bt) = preview_value(b);
        let (l, lt) = preview_value(l);
        let (r, rt) = preview_value(r);
        self.conflicts.push(UnitConflict {
            id: path.into(),
            path: path.into(),
            kind,
            base: b,
            local: l,
            remote: r,
            preview_truncated: bt || lt || rt,
        });
        self.choices
            .get(path)
            .copied()
            .unwrap_or(UnitMergeChoice::Local)
    }
    fn scalar<T: Clone + PartialEq + Serialize>(&mut self, path: &str, b: &T, l: &T, r: &T) -> T {
        if l == r {
            return l.clone();
        }
        if l == b {
            return r.clone();
        }
        if r == b {
            return l.clone();
        }
        match self.choose(
            path,
            UnitConflictKind::ConcurrentEdit,
            value(b),
            value(l),
            value(r),
        ) {
            UnitMergeChoice::Local => l.clone(),
            UnitMergeChoice::Remote => r.clone(),
            UnitMergeChoice::Base => b.clone(),
        }
    }
    fn option<T: Clone + PartialEq + Serialize>(
        &mut self,
        path: &str,
        b: Option<&T>,
        l: Option<&T>,
        r: Option<&T>,
    ) -> Option<T> {
        self.pick(path, b, l, r, |a, b| a == b).map(|p| p.value)
    }
    fn pick<T: Clone + Serialize>(
        &mut self,
        path: &str,
        b: Option<&T>,
        l: Option<&T>,
        r: Option<&T>,
        eq: impl Fn(&T, &T) -> bool,
    ) -> Option<Pick<T>> {
        let equal = |a: Option<&T>, b: Option<&T>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => eq(a, b),
            _ => false,
        };
        if equal(l, r) {
            return l.cloned().map(|value| Pick {
                side: Side::Local,
                value,
            });
        }
        if equal(l, b) {
            return r.cloned().map(|value| Pick {
                side: Side::Remote,
                value,
            });
        }
        if equal(r, b) {
            return l.cloned().map(|value| Pick {
                side: Side::Local,
                value,
            });
        }
        let kind = if b.is_some() && (l.is_none() || r.is_none()) {
            UnitConflictKind::DeletionVsEdit
        } else if b.is_none() {
            UnitConflictKind::ConcurrentAdd
        } else {
            UnitConflictKind::ConcurrentEdit
        };
        let (side, item) = match self.choose(path, kind, value(&b), value(&l), value(&r)) {
            UnitMergeChoice::Local => (Side::Local, l),
            UnitMergeChoice::Remote => (Side::Remote, r),
            UnitMergeChoice::Base => (Side::Base, b),
        };
        item.cloned().map(|value| Pick { side, value })
    }
}

fn digest_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) && s == s.to_ascii_lowercase()
}
fn inventory_digest(files: &BTreeMap<String, StoredFile>) -> Result<String> {
    Ok(hex::encode(Sha256::digest(serde_json::to_vec(
        &files.values().collect::<Vec<_>>(),
    )?)))
}
/// Canonical remote unit inventory proof: sort by validated relative path and
/// serialize exact path/size/SHA-256 records, matching retained archive ancestry.
pub fn unit_inventory_digest(files: &[StoredFile]) -> Result<String> {
    ensure!(
        !files.is_empty() && files.len() <= MAX_PACKAGE_ENTRIES,
        "invalid unit inventory length"
    );
    let mut ordered = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut total = 0u64;
    for file in files {
        validate_relative(&file.relative_path)?;
        ensure!(digest_ok(&file.sha256), "invalid inventory digest");
        ensure!(
            folded.insert(file.relative_path.to_lowercase()),
            "duplicate inventory path"
        );
        total = total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("inventory size overflow"))?;
        ensure!(
            total <= MAX_PACKAGE_BYTES,
            "inventory exceeds package limit"
        );
        ordered.insert(file.relative_path.clone(), file.clone());
    }
    ensure!(
        ordered.contains_key("unit.json"),
        "inventory missing unit header"
    );
    inventory_digest(&ordered)
}
fn revision_digest(files: &BTreeMap<String, StoredFile>, rev: u64) -> Result<String> {
    Ok(files
        .get(&revision_path(rev))
        .ok_or_else(|| anyhow!("missing history revision"))?
        .sha256
        .clone())
}
pub(crate) fn validate_merge_branches(m: &UnitManifest) -> Result<()> {
    let mut seen = BTreeSet::new();
    for branch in &m.merge_branches {
        ensure!(
            branch.base_revision > 0
                && branch.local_parent_revision > 0
                && branch.remote_revision > 0
                && branch.merge_revision
                    == branch
                        .local_parent_revision
                        .checked_add(1)
                        .ok_or_else(|| anyhow!("merge revision overflow"))?
                && branch.merge_revision <= m.revision,
            "invalid merge provenance revisions"
        );
        ensure!(
            match branch.base_side {
                MergeBaseSide::Local => branch.base_revision <= branch.local_parent_revision,
                MergeBaseSide::Remote => branch.base_revision <= branch.remote_revision,
            },
            "invalid merge base revision"
        );
        for sha in [
            &branch.base_sha256,
            &branch.local_parent_sha256,
            &branch.remote_sha256,
            &branch.remote_inventory_sha256,
        ] {
            ensure!(digest_ok(sha), "invalid merge provenance digest");
        }
        ensure!(
            seen.insert(&branch.remote_inventory_sha256),
            "duplicate incoming merge branch"
        );
        validate_stored(&branch.archive, "merge-branches/")?;
        ensure!(
            branch.archive.relative_path
                == format!("merge-branches/{}.lit", branch.remote_inventory_sha256),
            "invalid branch archive path"
        );
    }
    Ok(())
}
fn zip_entry_bytes(zip: &mut ZipArchive<File>, rel: &str) -> Result<Vec<u8>> {
    let mut entry = zip.by_name(rel)?;
    ensure!(
        entry.size() <= MAX_JSON_BYTES,
        "oversized archived manifest"
    );
    let mut data = Vec::new();
    (&mut entry)
        .take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_JSON_BYTES,
        "oversized archived manifest"
    );
    Ok(data)
}
fn archive_inventory_proof(
    zip: &mut ZipArchive<File>,
    id: &str,
    remote_revision: u64,
) -> Result<String> {
    ensure!(
        remote_revision > 0
            && remote_revision <= MAX_PACKAGE_ENTRIES as u64
            && zip.len() <= MAX_PACKAGE_ENTRIES,
        "invalid archived revision inventory"
    );
    let mut files = BTreeMap::new();
    let mut folded = BTreeSet::new();
    let mut total = 0u64;
    let mut buffer = vec![0u8; 1024 * 1024];
    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx)?;
        let rel = entry.name().to_owned();
        validate_relative(&rel)?;
        ensure!(
            !entry.is_dir() && folded.insert(rel.to_lowercase()),
            "invalid/duplicate archived branch path"
        );
        if let Some(mode) = entry.unix_mode() {
            let kind = mode & 0o170000;
            ensure!(
                kind == 0 || kind == 0o100000,
                "unsupported archived branch entry type"
            );
        }
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| anyhow!("archive expanded size overflow"))?;
        ensure!(
            total <= MAX_PACKAGE_BYTES,
            "archived branch exceeds package limit"
        );
        let mut sha = Sha256::new();
        let mut bytes = 0u64;
        loop {
            let n = entry.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            bytes = bytes
                .checked_add(n as u64)
                .ok_or_else(|| anyhow!("archive entry size overflow"))?;
            ensure!(bytes <= entry.size(), "oversized archived entry");
            sha.update(&buffer[..n]);
        }
        ensure!(bytes == entry.size(), "truncated archived entry");
        files.insert(
            rel.clone(),
            StoredFile {
                relative_path: rel,
                sha256: hex::encode(sha.finalize()),
                size: bytes,
            },
        );
    }
    let mut closure = BTreeMap::new();
    closure.insert(
        "unit.json".to_owned(),
        files
            .get("unit.json")
            .ok_or_else(|| anyhow!("archived unit header missing"))?
            .clone(),
    );
    for revision in 1..=remote_revision {
        let rel = revision_path(revision);
        let m: UnitManifest = serde_json::from_slice(&zip_entry_bytes(zip, &rel)?)?;
        validate_manifest(&m)?;
        ensure!(
            m.id == id && m.revision == revision,
            "archived unit revision identity mismatch"
        );
        collect_manifest_files(&m, &mut closure)?;
        closure.insert(
            rel.clone(),
            files
                .get(&rel)
                .ok_or_else(|| anyhow!("archived revision missing"))?
                .clone(),
        );
        for ann in &m.annotations {
            let input: AnnotationInput =
                serde_json::from_slice(&zip_entry_bytes(zip, &ann.relative_path)?)?;
            ensure!(
                input.attachment_id == ann.attachment_id
                    && input.kind == ann.kind
                    && input.text == ann.text
                    && input.comment == ann.comment
                    && input.page == ann.page
                    && input.timestamp_ms == ann.timestamp_ms
                    && input.anchor == ann.anchor
                    && input.color == ann.color,
                "archived annotation projection mismatch"
            );
        }
        for note in &m.notes {
            if let Some(doc) = &note.document {
                let d: Value = serde_json::from_slice(&zip_entry_bytes(zip, &doc.relative_path)?)?;
                ensure!(
                    d.get("format_version").and_then(Value::as_u64) == Some(1)
                        && d.get("note_id").and_then(Value::as_str) == Some(note.id.as_str())
                        && d.get("revision")
                            .and_then(Value::as_u64)
                            .is_some_and(|r| r > 0),
                    "archived note identity mismatch"
                );
                let mut block_ids = BTreeSet::new();
                let mut resources = BTreeSet::new();
                for block in blocks(&d)? {
                    let bid = block_id(block)?;
                    validate_id(bid)?;
                    ensure!(block_ids.insert(bid), "duplicate archived block ID");
                    if let Some(content) = block.get("content") {
                        if content.get("kind").and_then(Value::as_str) == Some("image") {
                            resources.insert(
                                content
                                    .get("resource_id")
                                    .and_then(Value::as_str)
                                    .ok_or_else(|| anyhow!("archived image resource missing"))?
                                    .to_owned(),
                            );
                        }
                    }
                }
                ensure!(
                    resources
                        == note
                            .resources
                            .iter()
                            .map(|r| r.resource_id.clone())
                            .collect::<BTreeSet<_>>(),
                    "archived note resource closure mismatch"
                );
            }
        }
    }
    ensure!(
        closure == files,
        "archived incoming unit inventory differs from manifest closure"
    );
    inventory_digest(&files)
}
pub(crate) fn verify_branch_record(unit: &Path, id: &str, branch: &MergeBranch) -> Result<()> {
    let path = checked_file(unit, &branch.archive.relative_path)?;
    let mut zip = ZipArchive::new(File::open(&path)?)?;
    ensure!(
        zip.len() <= MAX_PACKAGE_ENTRIES,
        "merge branch archive too large"
    );
    let header: UnitHeader = serde_json::from_slice(&zip_entry_bytes(&mut zip, "unit.json")?)?;
    ensure!(
        header.format == UNIT_FORMAT_MAGIC
            && header.format_version == FORMAT_VERSION
            && header.id == id,
        "merge branch archive identity mismatch"
    );
    let remote = zip_entry_bytes(&mut zip, &revision_path(branch.remote_revision))?;
    ensure!(
        hex::encode(Sha256::digest(&remote)) == branch.remote_sha256,
        "archived remote head digest mismatch"
    );
    let remote_manifest: UnitManifest = serde_json::from_slice(&remote)?;
    ensure!(
        remote_manifest.id == id && remote_manifest.revision == branch.remote_revision,
        "archived remote revision mismatch"
    );
    validate_manifest(&remote_manifest)?;
    ensure!(
        archive_inventory_proof(&mut zip, id, branch.remote_revision)?
            == branch.remote_inventory_sha256,
        "archived incoming inventory digest mismatch"
    );
    let local = hash_unit_file(unit, &revision_path(branch.local_parent_revision))?;
    ensure!(
        local.sha256 == branch.local_parent_sha256,
        "merge local parent digest mismatch"
    );
    let base_sha = match branch.base_side {
        MergeBaseSide::Local => hash_unit_file(unit, &revision_path(branch.base_revision))?.sha256,
        MergeBaseSide::Remote => hex::encode(Sha256::digest(zip_entry_bytes(
            &mut zip,
            &revision_path(branch.base_revision),
        )?)),
    };
    ensure!(base_sha == branch.base_sha256, "merge base digest mismatch");
    Ok(())
}

fn matching_merge_parent(
    owner: &UnitManifest,
    other_files: &BTreeMap<String, StoredFile>,
) -> Result<Option<(u64, String)>> {
    let mut candidates = Vec::new();
    for branch in &owner.merge_branches {
        if other_files
            .get(&revision_path(branch.remote_revision))
            .is_some_and(|f| f.sha256 == branch.remote_sha256)
        {
            candidates.push((branch.remote_revision, branch.remote_sha256.clone()));
        }
    }
    candidates.sort();
    candidates.dedup();
    Ok(candidates.pop())
}
fn load_branches(local_dir: PathBuf, remote_dir: &Path, id: &str) -> Result<Branches> {
    let remote_dir = fs::canonicalize(remote_dir)?;
    ensure!(
        !remote_dir.starts_with(fs::canonicalize(&local_dir)?),
        "remote branch must be staged outside live unit"
    );
    let (local, local_files) = verify_directory(&local_dir)?;
    let (remote, remote_files) = verify_directory(&remote_dir)?;
    ensure!(
        local.id == id && remote.id == id,
        "merge unit identity mismatch"
    );
    ensure!(
        local_files.get("unit.json") == remote_files.get("unit.json"),
        "unit header differs; unrelated colliding ID"
    );
    let local_sha = revision_digest(&local_files, local.revision)?;
    let remote_sha = revision_digest(&remote_files, remote.revision)?;
    let local_inventory_sha = inventory_digest(&local_files)?;
    let remote_inventory_sha = inventory_digest(&remote_files)?;
    ensure!(
        local_inventory_sha != remote_inventory_sha,
        "identical unit histories do not require merge"
    );
    let mut prefix = 0;
    for rev in 1..=local.revision.min(remote.revision) {
        if revision_digest(&local_files, rev)? == revision_digest(&remote_files, rev)? {
            prefix = rev;
        } else {
            break;
        }
    }
    ensure!(prefix > 0, "no byte-identical common ancestor");
    ensure!(
        prefix < local.revision && prefix < remote.revision,
        "histories have a linear prefix; use verified fast-forward instead"
    );
    // A known archived merge parent may be a more recent common ancestor in one
    // branch. Opposite-side parents beyond the shared linear prefix may be incomparable.
    // Fail closed rather than guessing a DAG least common ancestor.
    let local_parent =
        matching_merge_parent(&local, &remote_files)?.filter(|(rev, _)| *rev > prefix);
    let remote_parent =
        matching_merge_parent(&remote, &local_files)?.filter(|(rev, _)| *rev > prefix);
    ensure!(
        local_parent.is_none() || remote_parent.is_none(),
        "ambiguous criss-cross merge ancestry"
    );
    let (base_rev, base_sha, base_side) = match (local_parent, remote_parent) {
        (Some((rev, sha)), None) => (rev, sha, MergeBaseSide::Remote),
        (None, Some((rev, sha))) => (rev, sha, MergeBaseSide::Local),
        _ => (
            prefix,
            revision_digest(&local_files, prefix)?,
            MergeBaseSide::Local,
        ),
    };
    ensure!(
        !(base_side == MergeBaseSide::Remote && base_rev == remote.revision),
        "remote head already recorded as merged ancestor"
    );
    ensure!(
        !(base_side == MergeBaseSide::Local && base_rev == local.revision),
        "local head already recorded as remote ancestor; explicit branch takeover required"
    );
    let base_dir = match base_side {
        MergeBaseSide::Local => &local_dir,
        MergeBaseSide::Remote => &remote_dir,
    };
    let base: UnitManifest = read_unit_json(base_dir, &revision_path(base_rev))?;
    ensure!(
        base.id == id && base.revision == base_rev,
        "common ancestor identity mismatch"
    );
    validate_manifest(&base)?;
    Ok(Branches {
        local_dir,
        remote_dir,
        local,
        remote,
        base,
        base_side,
        local_files,
        remote_files,
        local_sha,
        remote_sha,
        base_sha,
        local_inventory_sha,
        remote_inventory_sha,
    })
}

fn member_map(values: &[String]) -> Option<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for v in values {
        if out.insert(v.trim().to_lowercase(), v.clone()).is_some() {
            return None;
        }
    }
    Some(out)
}
fn merge_members(
    ctx: &mut Context<'_>,
    path: &str,
    b: &Vec<String>,
    l: &Vec<String>,
    r: &Vec<String>,
) -> Vec<String> {
    let (Some(bm), Some(lm), Some(rm)) = (member_map(b), member_map(l), member_map(r)) else {
        return ctx.scalar(path, b, l, r);
    };
    let mut ordered = Vec::new();
    let mut seen = BTreeSet::new();
    for v in b.iter().chain(l).chain(r) {
        let key = v.trim().to_lowercase();
        if seen.insert(key.clone()) {
            ordered.push(key);
        }
    }
    ordered
        .into_iter()
        .filter_map(|key| {
            ctx.option(
                &format!("{path}/{}", escape_segment(&key)),
                bm.get(&key),
                lm.get(&key),
                rm.get(&key),
            )
        })
        .collect()
}
fn merge_metadata_fields(
    ctx: &mut Context<'_>,
    b: &Metadata,
    l: &Metadata,
    r: &Metadata,
) -> Metadata {
    let keys = b
        .extra
        .keys()
        .chain(l.extra.keys())
        .chain(r.extra.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let extra = keys
        .into_iter()
        .filter_map(|k| {
            ctx.option(
                &format!("metadata/extra/{}", escape_segment(&k)),
                b.extra.get(&k),
                l.extra.get(&k),
                r.extra.get(&k),
            )
            .map(|v| (k, v))
        })
        .collect();
    Metadata {
        creators: ctx.scalar("metadata/creators", &b.creators, &l.creators, &r.creators),
        tags: merge_members(ctx, "metadata/tags", &b.tags, &l.tags, &r.tags),
        collections: merge_members(
            ctx,
            "metadata/collections",
            &b.collections,
            &l.collections,
            &r.collections,
        ),
        doi: ctx.option(
            "metadata/doi",
            b.doi.as_ref(),
            l.doi.as_ref(),
            r.doi.as_ref(),
        ),
        date: ctx.option(
            "metadata/date",
            b.date.as_ref(),
            l.date.as_ref(),
            r.date.as_ref(),
        ),
        publication: ctx.option(
            "metadata/publication",
            b.publication.as_ref(),
            l.publication.as_ref(),
            r.publication.as_ref(),
        ),
        item_type: ctx.option(
            "metadata/item_type",
            b.item_type.as_ref(),
            l.item_type.as_ref(),
            r.item_type.as_ref(),
        ),
        url: ctx.option(
            "metadata/url",
            b.url.as_ref(),
            l.url.as_ref(),
            r.url.as_ref(),
        ),
        abstract_text: ctx.option(
            "metadata/abstract_text",
            b.abstract_text.as_ref(),
            l.abstract_text.as_ref(),
            r.abstract_text.as_ref(),
        ),
        extra,
    }
}
fn key_map<T>(values: &[T], id: impl Fn(&T) -> &str) -> BTreeMap<String, &T> {
    values.iter().map(|x| (id(x).to_owned(), x)).collect()
}
fn keys_ordered<T>(b: &[T], l: &[T], r: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for x in b.iter().chain(l).chain(r) {
        let key = id(x).to_owned();
        if seen.insert(key.clone()) {
            out.push(key);
        }
    }
    out
}
fn merge_records<T: Clone + Serialize>(
    ctx: &mut Context<'_>,
    kind: &str,
    b: &[T],
    l: &[T],
    r: &[T],
    id: impl Fn(&T) -> &str + Copy,
    eq: impl Fn(&T, &T) -> bool + Copy,
) -> Vec<Pick<T>> {
    let bm = key_map(b, id);
    let lm = key_map(l, id);
    let rm = key_map(r, id);
    keys_ordered(b, l, r, id)
        .into_iter()
        .filter_map(|key| {
            ctx.pick(
                &format!("{kind}/{key}"),
                bm.get(&key).copied(),
                lm.get(&key).copied(),
                rm.get(&key).copied(),
                eq,
            )
        })
        .collect()
}
fn snapshot_suffix(path: &str) -> &str {
    path.splitn(3, '/').nth(2).unwrap_or(path)
}
fn attachment_eq(a: &Attachment, b: &Attachment) -> bool {
    a.id == b.id
        && a.file_name == b.file_name
        && a.sha256 == b.sha256
        && a.size == b.size
        && a.media_type == b.media_type
        && a.version == b.version
        && if a.resources.is_empty() && b.resources.is_empty() {
            true
        } else {
            snapshot_suffix(&a.relative_path) == snapshot_suffix(&b.relative_path)
                && a.resources
                    .iter()
                    .map(|r| (snapshot_suffix(&r.relative_path), &r.sha256, r.size))
                    .collect::<BTreeSet<_>>()
                    == b.resources
                        .iter()
                        .map(|r| (snapshot_suffix(&r.relative_path), &r.sha256, r.size))
                        .collect::<BTreeSet<_>>()
        }
}
fn delta_eq(a: &Delta, b: &Delta) -> bool {
    a.id == b.id
        && a.attachment_id == b.attachment_id
        && a.attachment_version == b.attachment_version
        && a.file_name == b.file_name
        && a.sha256 == b.sha256
        && a.size == b.size
}
fn annotation_eq(a: &Annotation, b: &Annotation) -> bool {
    a.id == b.id
        && a.attachment_id == b.attachment_id
        && a.attachment_version == b.attachment_version
        && a.kind == b.kind
        && a.text == b.text
        && a.comment == b.comment
        && a.page == b.page
        && a.timestamp_ms == b.timestamp_ms
        && a.anchor == b.anchor
        && a.color == b.color
}
fn merge_annotations(
    ctx: &mut Context<'_>,
    b: &[Annotation],
    l: &[Annotation],
    r: &[Annotation],
) -> Vec<PlannedAnnotation> {
    let bm = key_map(b, |x| &x.id);
    let lm = key_map(l, |x| &x.id);
    let rm = key_map(r, |x| &x.id);
    let mut out = Vec::new();
    for id in keys_ordered(b, l, r, |x| &x.id) {
        let (b, l, r) = (
            bm.get(&id).copied(),
            lm.get(&id).copied(),
            rm.get(&id).copied(),
        );
        let path = format!("annotation/{id}");
        if let (Some(b), Some(l), Some(r)) = (b, l, r) {
            if !annotation_eq(l, r) && !annotation_eq(l, b) && !annotation_eq(r, b) {
                let b_ref = (b.attachment_id.clone(), b.attachment_version);
                let l_ref = (l.attachment_id.clone(), l.attachment_version);
                let r_ref = (r.attachment_id.clone(), r.attachment_version);
                let (attachment_id, attachment_version) =
                    ctx.scalar(&format!("{path}/attachment"), &b_ref, &l_ref, &r_ref);
                let input = AnnotationInput {
                    attachment_id,
                    kind: ctx.scalar(&format!("{path}/kind"), &b.kind, &l.kind, &r.kind),
                    text: ctx.scalar(&format!("{path}/text"), &b.text, &l.text, &r.text),
                    comment: ctx.scalar(
                        &format!("{path}/comment"),
                        &b.comment,
                        &l.comment,
                        &r.comment,
                    ),
                    page: ctx.option(
                        &format!("{path}/page"),
                        b.page.as_ref(),
                        l.page.as_ref(),
                        r.page.as_ref(),
                    ),
                    timestamp_ms: ctx.option(
                        &format!("{path}/timestamp_ms"),
                        b.timestamp_ms.as_ref(),
                        l.timestamp_ms.as_ref(),
                        r.timestamp_ms.as_ref(),
                    ),
                    anchor: ctx.scalar(&format!("{path}/anchor"), &b.anchor, &l.anchor, &r.anchor),
                    color: ctx.option(
                        &format!("{path}/color"),
                        b.color.as_ref(),
                        l.color.as_ref(),
                        r.color.as_ref(),
                    ),
                };
                // Preserve source attachment identity checks for all branches that contributed
                // an annotation referring to the chosen attachment version.
                let sides = [(0u8, b), (1, l), (2, r)]
                    .into_iter()
                    .filter(|(_, a)| {
                        a.attachment_id == input.attachment_id
                            && a.attachment_version == attachment_version
                    })
                    .map(|(s, _)| s)
                    .collect();
                out.push(PlannedAnnotation::Fields {
                    id,
                    attachment_version,
                    input,
                    sides,
                });
                continue;
            }
        }
        if let Some(p) = ctx.pick(&path, b, l, r, annotation_eq) {
            out.push(PlannedAnnotation::Picked(p));
        }
    }
    out
}

fn note_version(branches: &Branches, side: Side, note: &Note) -> Result<NoteVersion> {
    let document = if let Some(doc) = &note.document {
        let data: Value = read_unit_json(branches.dir(side), &doc.relative_path)?;
        Some(data)
    } else {
        None
    };
    Ok(NoteVersion {
        pick: Pick {
            side,
            value: note.clone(),
        },
        document,
    })
}
fn doc_semantic(v: &Value) -> Value {
    let mut copy = v.clone();
    if let Some(obj) = copy.as_object_mut() {
        obj.remove("revision");
    }
    copy
}
fn resource_eq(a: &NoteResource, b: &NoteResource) -> bool {
    a.resource_id == b.resource_id
        && a.file_name == b.file_name
        && a.sha256 == b.sha256
        && a.size == b.size
}
fn note_version_eq(a: &NoteVersion, b: &NoteVersion) -> bool {
    let n = &a.pick.value;
    let m = &b.pick.value;
    if n.id != m.id || n.evidence != m.evidence || n.reader_assistant != m.reader_assistant {
        return false;
    }
    match (&a.document, &b.document) {
        (None, None) => n.text == m.text,
        (Some(a), Some(b)) => {
            doc_semantic(a) == doc_semantic(b)
                && n.resources.len() == m.resources.len()
                && n.resources
                    .iter()
                    .all(|r| m.resources.iter().any(|q| resource_eq(r, q)))
        }
        _ => false,
    }
}
fn block_id(block: &Value) -> Result<&str> {
    block
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing rich note block ID"))
}
fn blocks(doc: &Value) -> Result<&Vec<Value>> {
    doc.get("blocks")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing rich note blocks"))
}
fn block_map(doc: &Value) -> Result<BTreeMap<String, Value>> {
    let mut map = BTreeMap::new();
    for block in blocks(doc)? {
        let id = block_id(block)?.to_owned();
        validate_id(&id)?;
        ensure!(
            map.insert(id, block.clone()).is_none(),
            "duplicate block ID"
        );
    }
    Ok(map)
}
fn order_of(doc: &Value, keep: &BTreeSet<String>) -> Result<Vec<String>> {
    Ok(blocks(doc)?
        .iter()
        .map(block_id)
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|id| keep.contains(*id))
        .map(str::to_owned)
        .collect())
}
fn filtered_order(order: &[String], set: &BTreeSet<String>) -> Vec<String> {
    order
        .iter()
        .filter(|id| set.contains(*id))
        .cloned()
        .collect()
}
fn augment_order(
    primary: Vec<String>,
    secondary: &[String],
    keep: &BTreeSet<String>,
) -> Vec<String> {
    let own = primary.iter().cloned().collect::<BTreeSet<_>>();
    let mut seen = own.clone();
    let mut groups: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    let mut anchor = None;
    for id in secondary {
        if own.contains(id) {
            anchor = Some(id.clone());
        } else if keep.contains(id) && seen.insert(id.clone()) {
            groups.entry(anchor.clone()).or_default().push(id.clone());
        }
    }
    let mut out = groups.remove(&None).unwrap_or_default();
    for id in primary {
        out.push(id.clone());
        out.extend(groups.remove(&Some(id)).unwrap_or_default());
    }
    out
}
fn chosen_order(
    choice: UnitMergeChoice,
    b: &[String],
    l: &[String],
    r: &[String],
    keep: &BTreeSet<String>,
) -> Vec<String> {
    let (primary, other1, other2) = match choice {
        UnitMergeChoice::Local => (l, r, b),
        UnitMergeChoice::Remote => (r, l, b),
        UnitMergeChoice::Base => (b, l, r),
    };
    let out = augment_order(filtered_order(primary, keep), other1, keep);
    let mut out = augment_order(out, other2, keep);
    let have = out.iter().cloned().collect::<BTreeSet<_>>();
    out.extend(keep.difference(&have).cloned());
    out
}
fn insert_groups(
    order: &[String],
    base_ids: &BTreeSet<String>,
) -> BTreeMap<Option<String>, Vec<String>> {
    let mut groups: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    let mut anchor = None;
    for id in order {
        if base_ids.contains(id) {
            anchor = Some(id.clone());
        } else {
            groups.entry(anchor.clone()).or_default().push(id.clone());
        }
    }
    groups
}
fn topological_merge(l: &[String], r: &[String]) -> Option<Vec<String>> {
    let all = l.iter().chain(r).cloned().collect::<BTreeSet<_>>();
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut indeg = all
        .iter()
        .map(|id| (id.clone(), 0usize))
        .collect::<BTreeMap<_, _>>();
    for seq in [l, r] {
        for pair in seq.windows(2) {
            if pair[0] != pair[1]
                && edges
                    .entry(pair[0].clone())
                    .or_default()
                    .insert(pair[1].clone())
            {
                *indeg.get_mut(&pair[1]).unwrap() += 1;
            }
        }
    }
    let mut ready = indeg
        .iter()
        .filter(|(_, n)| **n == 0)
        .map(|(id, _)| id.clone())
        .collect::<BTreeSet<_>>();
    let mut out = Vec::new();
    while let Some(id) = ready.pop_first() {
        out.push(id.clone());
        if let Some(next) = edges.get(&id) {
            for child in next {
                let n = indeg.get_mut(child).unwrap();
                *n -= 1;
                if *n == 0 {
                    ready.insert(child.clone());
                }
            }
        }
    }
    (out.len() == all.len()).then_some(out)
}
fn auto_block_order(
    b: &[String],
    l: &[String],
    r: &[String],
    keep: &BTreeSet<String>,
) -> Option<Vec<String>> {
    let base_ids = b.iter().cloned().collect::<BTreeSet<_>>();
    let lbase = filtered_order(l, &base_ids);
    let rbase = filtered_order(r, &base_ids);
    let lset = lbase.iter().cloned().collect::<BTreeSet<_>>();
    let rset = rbase.iter().cloned().collect::<BTreeSet<_>>();
    let l_changed = lbase != filtered_order(b, &lset);
    let r_changed = rbase != filtered_order(b, &rset);
    if l_changed && r_changed {
        let common = lset.intersection(&rset).cloned().collect::<BTreeSet<_>>();
        if filtered_order(&lbase, &common) != filtered_order(&rbase, &common) {
            return None;
        }
    }
    let mut skeleton = if l_changed {
        augment_order(lbase, b, &base_ids)
    } else if r_changed {
        augment_order(rbase, b, &base_ids)
    } else {
        b.to_vec()
    };
    if skeleton.len() != base_ids.len() {
        return None;
    }
    let lg = insert_groups(l, &base_ids);
    let rg = insert_groups(r, &base_ids);
    let remote_anchor = rg
        .iter()
        .flat_map(|(anchor, ids)| ids.iter().map(move |id| (id, anchor)))
        .collect::<BTreeMap<_, _>>();
    for (anchor, ids) in &lg {
        for id in ids {
            if remote_anchor.get(id).is_some_and(|a| *a != anchor) {
                return None;
            }
        }
    }
    let mut out = topological_merge(
        lg.get(&None).map(Vec::as_slice).unwrap_or(&[]),
        rg.get(&None).map(Vec::as_slice).unwrap_or(&[]),
    )?;
    for id in skeleton.drain(..) {
        out.push(id.clone());
        let gap = Some(id);
        out.extend(topological_merge(
            lg.get(&gap).map(Vec::as_slice).unwrap_or(&[]),
            rg.get(&gap).map(Vec::as_slice).unwrap_or(&[]),
        )?);
    }
    let actual = out.iter().cloned().collect::<BTreeSet<_>>();
    (actual == *keep && out.len() == keep.len()).then_some(out)
}
fn merge_rich_note(
    ctx: &mut Context<'_>,
    id: &str,
    b: &NoteVersion,
    l: &NoteVersion,
    r: &NoteVersion,
) -> Result<PlannedNote> {
    let bd = b.document.as_ref().unwrap();
    let ld = l.document.as_ref().unwrap();
    let rd = r.document.as_ref().unwrap();
    let bm = block_map(bd)?;
    let lm = block_map(ld)?;
    let rm = block_map(rd)?;
    let keys = bm
        .keys()
        .chain(lm.keys())
        .chain(rm.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut merged = BTreeMap::new();
    for block_id in keys {
        if let Some(block) = ctx.option(
            &format!("note/{id}/block/{block_id}"),
            bm.get(&block_id),
            lm.get(&block_id),
            rm.get(&block_id),
        ) {
            merged.insert(block_id, block);
        }
    }
    let keep = merged.keys().cloned().collect::<BTreeSet<_>>();
    let border = order_of(bd, &keep)?;
    let lorder = order_of(ld, &keep)?;
    let rorder = order_of(rd, &keep)?;
    let order = if lorder == rorder && lorder.len() == keep.len() {
        lorder.clone()
    } else if let Some(order) = auto_block_order(&border, &lorder, &rorder, &keep) {
        order
    } else {
        let choice = ctx.choose(
            &format!("note/{id}/order"),
            UnitConflictKind::BlockOrder,
            value(&border),
            value(&lorder),
            value(&rorder),
        );
        chosen_order(choice, &border, &lorder, &rorder, &keep)
    };
    let title = ctx.scalar(
        &format!("note/{id}/title"),
        bd.get("title").unwrap_or(&Value::Null),
        ld.get("title").unwrap_or(&Value::Null),
        rd.get("title").unwrap_or(&Value::Null),
    );
    let max_rev = [bd, ld, rd]
        .into_iter()
        .map(|d| d.get("revision").and_then(Value::as_u64).unwrap_or(0))
        .max()
        .unwrap_or(0);
    let revision = max_rev
        .checked_add(1)
        .ok_or_else(|| anyhow!("note revision overflow"))?;
    let mut document = json!({"format_version":1,"note_id":id,"revision":revision,"title":title,"blocks":order.into_iter().map(|block_id|merged.remove(&block_id).unwrap()).collect::<Vec<_>>()});
    // Preserve future compatible document fields independently instead of dropping them.
    let keys = [bd, ld, rd]
        .into_iter()
        .flat_map(|d| d.as_object().unwrap().keys().cloned())
        .collect::<BTreeSet<_>>();
    for key in keys {
        if ["format_version", "note_id", "revision", "title", "blocks"].contains(&key.as_str()) {
            continue;
        }
        if let Some(v) = ctx.option(
            &format!("note/{id}/document/{}", escape_segment(&key)),
            bd.get(&key),
            ld.get(&key),
            rd.get(&key),
        ) {
            document[&key] = v;
        }
    }
    let needed = blocks(&document)?
        .iter()
        .filter_map(|block| {
            let c = block.get("content")?;
            (c.get("kind").and_then(Value::as_str) == Some("image"))
                .then(|| c.get("resource_id").and_then(Value::as_str))
                .flatten()
                .map(str::to_owned)
        })
        .collect::<BTreeSet<_>>();
    let br = key_map(&b.pick.value.resources, |r| &r.resource_id);
    let lr = key_map(&l.pick.value.resources, |r| &r.resource_id);
    let rr = key_map(&r.pick.value.resources, |r| &r.resource_id);
    let mut resources = Vec::new();
    for rid in needed {
        let (bv, lv, rv) = (
            br.get(&rid).copied(),
            lr.get(&rid).copied(),
            rr.get(&rid).copied(),
        );
        // A referenced image must retain a resource from a branch where the block exists.
        // Concurrent byte replacements of the same resource ID require an explicit choice.
        let pick = match (lv, rv) {
            (None, Some(v)) => Some(Pick {
                side: Side::Remote,
                value: v.clone(),
            }),
            (Some(v), None) => Some(Pick {
                side: Side::Local,
                value: v.clone(),
            }),
            (None, None) => bv.cloned().map(|value| Pick {
                side: Side::Base,
                value,
            }),
            (Some(_), Some(_)) => ctx.pick(
                &format!("note/{id}/resource/{}", escape_segment(&rid)),
                bv,
                lv,
                rv,
                resource_eq,
            ),
        };
        if let Some(pick) = pick {
            resources.push(pick);
        } else {
            // During an unresolved preview use a present resource only to discover the
            // rest of the conflicts. A supplied invalid Base choice is rejected on apply.
            let path = format!("note/{id}/resource/{}", escape_segment(&rid));
            ensure!(
                !ctx.choices.contains_key(&path),
                "selected image resource is absent but merged block references it: {rid}"
            );
            let (side, v) = lv
                .map(|v| (Side::Local, v))
                .or_else(|| rv.map(|v| (Side::Remote, v)))
                .or_else(|| bv.map(|v| (Side::Base, v)))
                .ok_or_else(|| anyhow!("merged note references missing resource {rid}"))?;
            resources.push(Pick {
                side,
                value: v.clone(),
            });
        }
    }
    Ok(PlannedNote::Blocks {
        note_id: id.into(),
        document,
        resources,
    })
}
fn merge_notes(ctx: &mut Context<'_>, branches: &Branches) -> Result<Vec<PlannedNote>> {
    let bm = key_map(&branches.base.notes, |n| &n.id);
    let lm = key_map(&branches.local.notes, |n| &n.id);
    let rm = key_map(&branches.remote.notes, |n| &n.id);
    let mut out = Vec::new();
    for id in keys_ordered(
        &branches.base.notes,
        &branches.local.notes,
        &branches.remote.notes,
        |n| &n.id,
    ) {
        let b = bm
            .get(&id)
            .map(|n| note_version(branches, Side::Base, n))
            .transpose()?;
        let l = lm
            .get(&id)
            .map(|n| note_version(branches, Side::Local, n))
            .transpose()?;
        let r = rm
            .get(&id)
            .map(|n| note_version(branches, Side::Remote, n))
            .transpose()?;
        if let (Some(b), Some(l), Some(r)) = (&b, &l, &r) {
            if b.pick.value.reader_assistant.is_none()&&l.pick.value.reader_assistant.is_none()&&r.pick.value.reader_assistant.is_none()
                && b.document.is_some()
                && l.document.is_some()
                && r.document.is_some()
                && !note_version_eq(l, r)
                && !note_version_eq(l, b)
                && !note_version_eq(r, b)
            {
                out.push(merge_rich_note(ctx, &id, b, l, r)?);
                continue;
            }
        }
        if let Some(pick) = ctx.pick(
            &format!("note/{id}"),
            b.as_ref(),
            l.as_ref(),
            r.as_ref(),
            note_version_eq,
        ) {
            out.push(PlannedNote::Picked(pick.value.pick));
        }
    }
    Ok(out)
}
fn unit_body(m: &UnitManifest) -> Value {
    json!({"title":m.title,"deleted":m.deleted,"metadata":m.metadata,"attachments":m.attachments,"notes":m.notes,"annotations":m.annotations,"deltas":m.deltas,"ocr_corrections":m.ocr_corrections})
}
fn unit_preview(m: &UnitManifest) -> Value {
    json!({"title":m.title,"deleted":m.deleted,"revision":m.revision,"metadata":m.metadata,"attachment_count":m.attachments.len(),"note_count":m.notes.len(),"annotation_count":m.annotations.len(),"delta_count":m.deltas.len(),"ocr_correction_count":m.ocr_corrections.len()})
}
fn whole_plan(branches: &Branches, choice: UnitMergeChoice) -> Plan {
    let side = match choice {
        UnitMergeChoice::Local => Side::Local,
        UnitMergeChoice::Remote => Side::Remote,
        UnitMergeChoice::Base => Side::Base,
    };
    let m = branches.units(side);
    Plan {
        title: m.title.clone(),
        deleted: m.deleted,
        metadata: m.metadata.clone(),
        attachments: m
            .attachments
            .iter()
            .cloned()
            .map(|value| Pick { side, value })
            .collect(),
        notes: m
            .notes
            .iter()
            .cloned()
            .map(|value| PlannedNote::Picked(Pick { side, value }))
            .collect(),
        annotations: m
            .annotations
            .iter()
            .cloned()
            .map(|value| PlannedAnnotation::Picked(Pick { side, value }))
            .collect(),
        deltas: m
            .deltas
            .iter()
            .cloned()
            .map(|value| Pick { side, value })
            .collect(),
        ocr_corrections: m
            .ocr_corrections
            .iter()
            .cloned()
            .map(|value| Pick { side, value })
            .collect(),
    }
}
fn dependency_ok(plan: &Plan, branches: &Branches) -> bool {
    let selected = key_map(&plan.attachments, |a| &a.value.id);
    let check = |id: &str, version: u64, side: Side| {
        let Some(a) = selected.get(id) else {
            return false;
        };
        let origin = branches
            .units(side)
            .attachments
            .iter()
            .find(|a| a.id == id && a.version == version);
        a.value.version == version && origin.is_some_and(|o| attachment_eq(o, &a.value))
    };
    for ann in &plan.annotations {
        match ann {
            PlannedAnnotation::Picked(p) => {
                if !check(&p.value.attachment_id, p.value.attachment_version, p.side) {
                    return false;
                }
            }
            PlannedAnnotation::Fields {
                input,
                attachment_version,
                sides,
                ..
            } => {
                for side in sides {
                    let side = match side {
                        0 => Side::Base,
                        1 => Side::Local,
                        _ => Side::Remote,
                    };
                    if !check(&input.attachment_id, *attachment_version, side) {
                        return false;
                    }
                }
            }
        }
    }
    for d in &plan.deltas {
        if !check(&d.value.attachment_id, d.value.attachment_version, d.side) {
            return false;
        }
    }
    for c in &plan.ocr_corrections {
        if !check(&c.value.attachment_id, c.value.attachment_version, c.side) {
            return false;
        }
        if !selected
            .get(&c.value.attachment_id)
            .is_some_and(|a| a.value.sha256 == c.value.source_sha256)
        {
            return false;
        }
    }
    true
}
fn correction_eq(a: &OcrCorrectionRecord, b: &OcrCorrectionRecord) -> bool {
    a.attachment_id == b.attachment_id
        && a.attachment_version == b.attachment_version
        && a.page == b.page
        && a.source_sha256 == b.source_sha256
        && a.machine_text_sha256 == b.machine_text_sha256
        && a.corrected_text == b.corrected_text
        && a.revision == b.revision
}
fn correction_key(c: &OcrCorrectionRecord) -> String {
    format!("{}/v{}/p{}", c.attachment_id, c.attachment_version, c.page)
}
fn merge_corrections(
    ctx: &mut Context<'_>,
    b: &[OcrCorrectionRecord],
    l: &[OcrCorrectionRecord],
    r: &[OcrCorrectionRecord],
) -> Vec<Pick<OcrCorrectionRecord>> {
    let map = |records: &[OcrCorrectionRecord]| {
        records
            .iter()
            .map(|c| (correction_key(c), c.clone()))
            .collect::<BTreeMap<_, _>>()
    };
    let (bm, lm, rm) = (map(b), map(l), map(r));
    let keys = bm
        .keys()
        .chain(lm.keys())
        .chain(rm.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    keys.into_iter()
        .filter_map(|key| {
            ctx.pick(
                &format!("ocr-correction/{key}"),
                bm.get(&key),
                lm.get(&key),
                rm.get(&key),
                correction_eq,
            )
        })
        .collect()
}
fn construct_plan(
    branches: &Branches,
    ctx: &mut Context<'_>,
    whole_dependency: bool,
) -> Result<Plan> {
    let (b, l, r) = (&branches.base, &branches.local, &branches.remote);
    if whole_dependency {
        let choice = ctx.choose(
            "unit/dependencies",
            UnitConflictKind::Dependency,
            unit_preview(b),
            unit_preview(l),
            unit_preview(r),
        );
        return Ok(whole_plan(branches, choice));
    }
    if l.deleted != r.deleted {
        let body_b = unit_body(b);
        let body_l = unit_body(l);
        let body_r = unit_body(r);
        if body_l == body_b {
            return Ok(whole_plan(branches, UnitMergeChoice::Remote));
        }
        if body_r == body_b {
            return Ok(whole_plan(branches, UnitMergeChoice::Local));
        }
        let choice = ctx.choose(
            "unit/deletion",
            UnitConflictKind::DeletionVsEdit,
            unit_preview(b),
            unit_preview(l),
            unit_preview(r),
        );
        return Ok(whole_plan(branches, choice));
    }
    let plan = Plan {
        title: ctx.scalar("title", &b.title, &l.title, &r.title),
        deleted: ctx.scalar("deleted", &b.deleted, &l.deleted, &r.deleted),
        metadata: merge_metadata_fields(ctx, &b.metadata, &l.metadata, &r.metadata),
        attachments: merge_records(
            ctx,
            "attachment",
            &b.attachments,
            &l.attachments,
            &r.attachments,
            |a| &a.id,
            attachment_eq,
        ),
        notes: merge_notes(ctx, branches)?,
        annotations: merge_annotations(ctx, &b.annotations, &l.annotations, &r.annotations),
        deltas: merge_records(
            ctx,
            "delta",
            &b.deltas,
            &l.deltas,
            &r.deltas,
            |d| &d.id,
            delta_eq,
        ),
        ocr_corrections: merge_corrections(
            ctx,
            &b.ocr_corrections,
            &l.ocr_corrections,
            &r.ocr_corrections,
        ),
    };
    Ok(plan)
}
fn preview_from(branches: &Branches) -> Result<UnitMergePreview> {
    let no_choices = BTreeMap::new();
    let mut ctx = Context {
        choices: &no_choices,
        conflicts: vec![],
    };
    let plan = construct_plan(branches, &mut ctx, false)?;
    if !dependency_ok(&plan, branches) {
        // A coherent whole-branch choice is safer than guessing attachment versions or
        // silently dropping annotations/deltas whose original content was removed.
        ctx.conflicts.clear();
        construct_plan(branches, &mut ctx, true)?;
    }
    let mut ids = BTreeSet::new();
    ensure!(
        ctx.conflicts.iter().all(|c| ids.insert(c.id.clone())),
        "duplicate merge conflict ID"
    );
    Ok(UnitMergePreview {
        unit_id: branches.local.id.clone(),
        base_revision: branches.base.revision,
        base_side: branches.base_side,
        base_sha256: branches.base_sha.clone(),
        local_revision: branches.local.revision,
        local_sha256: branches.local_sha.clone(),
        local_inventory_sha256: branches.local_inventory_sha.clone(),
        remote_revision: branches.remote.revision,
        remote_sha256: branches.remote_sha.clone(),
        remote_inventory_sha256: branches.remote_inventory_sha.clone(),
        conflicts: ctx.conflicts,
    })
}

fn escape_md(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if matches!(
            c,
            '\\' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '!' | '~'
        ) || c as u32 == 96
        {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
fn text_field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}
fn safe_resource_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
fn source_markdown(s: &Value) -> String {
    let unit = text_field(s, "unit_id");
    let label = escape_md(text_field(s, "label"));
    if !safe_resource_id(unit) {
        return label;
    }
    let mut url = format!("lit://unit/{unit}");
    for (key, path) in [
        ("attachment_id", "attachment"),
        ("annotation_id", "annotation"),
        ("block_id", "block"),
    ] {
        if let Some(id) = s.get(key).and_then(Value::as_str) {
            if !safe_resource_id(id) {
                return label;
            }
            url.push_str(&format!("/{path}/{id}"));
        }
    }
    if let Some(page) = s
        .get("anchor")
        .and_then(|v| v.get("page"))
        .and_then(Value::as_u64)
    {
        url.push_str(&format!("?page={page}"));
    }
    format!("[{label}]({url})")
}
fn safe_link(url: &str) -> bool {
    url.len() <= 4096
        && !url.chars().any(|c| {
            c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '\\')
        })
        && (url.starts_with("https://")
            || url.starts_with("http://")
            || url.starts_with("lit://unit/"))
}
fn fence(language: &str, text: &str) -> String {
    let n = text
        .split(|c| c as u32 != 96)
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(2)
        + 1;
    let marker = char::from(96u8).to_string().repeat(n);
    let language = if language.len() <= 64
        && language
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+'))
    {
        language
    } else {
        "text"
    };
    format!("{marker}{language}\n{text}\n{marker}")
}
fn inline_md(values: &Value) -> String {
    if let Some(text) = values.as_str() {
        return escape_md(text);
    }
    values
        .as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            let text = text_field(x, "text");
            let escaped = escape_md(text);
            match text_field(x, "kind") {
                "text" => escaped,
                "bold" => format!("**{escaped}**"),
                "italic" => format!("*{escaped}*"),
                "code" => {
                    let ticks = char::from(96u8).to_string().repeat(
                        text.split(|c| c as u32 != 96)
                            .map(str::len)
                            .max()
                            .unwrap_or(0)
                            + 1,
                    );
                    format!("{ticks} {text} {ticks}")
                }
                "link" => {
                    let url = text_field(x, "url");
                    if safe_link(url) {
                        format!("[{escaped}]({url})")
                    } else {
                        escaped
                    }
                }
                "citation" => source_markdown(x.get("source").unwrap_or(&Value::Null)),
                _ => escape_md(&x.to_string()),
            }
        })
        .collect::<Vec<_>>()
        .join("")
}
fn project_rich_document(document: &Value) -> Result<String> {
    let mut out = String::new();
    let title = text_field(document, "title");
    if !title.is_empty() {
        out.push_str(&format!("# {}\n\n", escape_md(title)));
    }
    for block in blocks(document)? {
        let c = block
            .get("content")
            .ok_or_else(|| anyhow!("merged note block missing content"))?;
        let content = || {
            if let Some(v) = c.get("content") {
                inline_md(v)
            } else {
                escape_md(text_field(c, "text"))
            }
        };
        let text = match text_field(c, "kind") {
            "paragraph" => content(),
            "heading" => format!(
                "{} {}",
                "#".repeat(
                    c.get("level")
                        .and_then(Value::as_u64)
                        .unwrap_or(1)
                        .clamp(1, 6) as usize
                ),
                content()
            ),
            "quote" => {
                let mut s = content()
                    .lines()
                    .map(|l| format!("> {l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if let Some(source) = c.get("source").filter(|s| !s.is_null()) {
                    s.push_str(&format!("\n> {}", source_markdown(source)));
                }
                s
            }
            "bulleted" | "numbered" => {
                let numbered = text_field(c, "kind") == "numbered";
                c.get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .map(|(i, v)| {
                        format!(
                            "{} {}",
                            if numbered {
                                format!("{}.", i + 1)
                            } else {
                                "-".into()
                            },
                            inline_md(v)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            "task" => format!(
                "- [{}] {}",
                if c.get("done").and_then(Value::as_bool) == Some(true) {
                    "x"
                } else {
                    " "
                },
                content()
            ),
            "code" => fence(text_field(c, "language"), text_field(c, "text")),
            "formula" => format!("$$\n{}\n$$", text_field(c, "latex").replace("$$", "\\$\\$")),
            "table" => {
                let cells = |row: &Value| {
                    row.as_array()
                        .into_iter()
                        .flatten()
                        .map(|v| {
                            escape_md(v.as_str().unwrap_or(""))
                                .replace('|', "\\|")
                                .replace('\n', " ")
                        })
                        .collect::<Vec<_>>()
                };
                let headers = cells(c.get("headers").unwrap_or(&Value::Null));
                let mut lines = vec![
                    format!("| {} |", headers.join(" | ")),
                    format!("| {} |", vec!["---"; headers.len()].join(" | ")),
                ];
                for row in c
                    .get("rows")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    lines.push(format!("| {} |", cells(row).join(" | ")));
                }
                lines.join("\n")
            }
            "image" => {
                let id = text_field(c, "resource_id");
                ensure!(safe_resource_id(id), "invalid merged image resource ID");
                format!("![{}](lit-resource:{id})", escape_md(text_field(c, "alt")))
            }
            "reference" => source_markdown(c.get("source").unwrap_or(&Value::Null)),
            "divider" => "---".into(),
            "imported_markup" => fence("text", text_field(c, "source")),
            _ => fence("json", &c.to_string()), // preserve unknown future block literally
        };
        out.push_str(&text);
        out.push_str("\n\n");
        ensure!(
            out.len() as u64 <= MAX_JSON_BYTES,
            "merged Markdown exceeds size limit"
        );
    }
    Ok(out)
}
struct Materializer<'a> {
    branches: &'a Branches,
}
impl Materializer<'_> {
    fn compatible(&self, path: &str, file: &StoredFile) -> Result<bool> {
        let dest = self.branches.local_dir.join(path);
        let staged = unit_pack::staging_rel(path);
        let expected = StoredFile {
            relative_path: path.into(),
            sha256: file.sha256.clone(),
            size: file.size,
        };
        if let Some(old) = self.branches.local_files.get(path) {
            return Ok(old == &expected);
        }
        let actual = if dest.exists() {
            hash_unit_file(&self.branches.local_dir, path)?
        } else if self.branches.local_dir.join(&staged).exists() {
            hash_file(&checked_file(&self.branches.local_dir, &staged)?, path)?
        } else {
            return Ok(true);
        };
        Ok(actual == expected)
    }
    fn copy_file(&self, side: Side, file: &StoredFile, desired: &str) -> Result<StoredFile> {
        validate_relative(desired)?;
        let expected = StoredFile {
            relative_path: desired.into(),
            sha256: file.sha256.clone(),
            size: file.size,
        };
        let dest = self.branches.local_dir.join(desired);
        if dest.exists()
            || self.branches.local_files.contains_key(desired)
            || self
                .branches
                .local_dir
                .join(unit_pack::staging_rel(desired))
                .exists()
        {
            ensure!(
                self.compatible(desired, file)?,
                "immutable destination collision: {desired}"
            );
            return Ok(expected);
        }
        let actual = copy_unit_file(
            &self.branches.local_dir,
            desired,
            self.branches.dir(side),
            &file.relative_path,
        )?;
        ensure!(
            actual == expected,
            "merge source changed while copying: {}",
            file.relative_path
        );
        Ok(actual)
    }
    fn copy_or_unique(
        &self,
        side: Side,
        file: &StoredFile,
        prefix: &str,
        ext: &str,
    ) -> Result<StoredFile> {
        let desired = if self.compatible(&file.relative_path, file)? {
            file.relative_path.clone()
        } else {
            format!("{prefix}/{}{ext}", Uuid::new_v4())
        };
        self.copy_file(side, file, &desired)
    }
    fn attachment(&self, p: Pick<Attachment>) -> Result<Attachment> {
        let mut a = p.value;
        if a.resources.is_empty() {
            a.relative_path = self
                .copy_or_unique(
                    p.side,
                    &a.stored_file(),
                    "attachments",
                    &safe_extension(Path::new(&a.file_name)),
                )?
                .relative_path;
            return Ok(a);
        }
        // Preserve snapshot-relative links. If any path conflicts, copy the snapshot
        // into one fresh logical root rather than changing individual resource links.
        let parts = a.relative_path.split('/').collect::<Vec<_>>();
        ensure!(
            parts.len() >= 3,
            "snapshot attachment entry outside dedicated resource root"
        );
        let old_prefix = format!("attachments/{}/", parts[1]);
        let suffix = a
            .relative_path
            .strip_prefix(&old_prefix)
            .ok_or_else(|| anyhow!("invalid snapshot path"))?;
        let primary = a.stored_file();
        let mut files = a.resources.clone();
        ensure!(
            files.iter().any(|f| f == &primary),
            "snapshot primary record missing"
        );
        let mut collision = false;
        for f in &files {
            ensure!(
                f.relative_path.starts_with(&old_prefix),
                "snapshot resource escapes root"
            );
            if !self.compatible(&f.relative_path, f)? {
                collision = true;
            }
        }
        let new_prefix = if collision {
            format!("attachments/{}-merge-{}/", a.id, Uuid::new_v4())
        } else {
            old_prefix.clone()
        };
        let mut resources = Vec::new();
        for f in files.drain(..) {
            let suffix = f.relative_path.strip_prefix(&old_prefix).unwrap();
            resources.push(self.copy_file(p.side, &f, &format!("{new_prefix}{suffix}"))?);
        }
        a.relative_path = format!("{new_prefix}{suffix}");
        a.resources = resources;
        Ok(a)
    }
    fn resource(&self, p: Pick<NoteResource>, note_id: &str) -> Result<NoteResource> {
        let mut r = p.value;
        let f = self.copy_or_unique(
            p.side,
            &r.stored_file(),
            &format!("notes/{note_id}-resources"),
            &safe_extension(Path::new(&r.file_name)),
        )?;
        r.relative_path = f.relative_path;
        Ok(r)
    }
    fn note(&self, plan: PlannedNote) -> Result<Note> {
        match plan {
            PlannedNote::Picked(p) => {
                let mut n = p.value;
                let f = StoredFile {
                    relative_path: n.relative_path.clone(),
                    sha256: n.sha256.clone(),
                    size: n.size,
                };
                n.relative_path = self
                    .copy_or_unique(p.side, &f, "notes", ".md")?
                    .relative_path;
                if let Some(doc) = &n.document {
                    let mut document: Value =
                        read_unit_json(self.branches.dir(p.side), &doc.relative_path)?;
                    let revision = document
                        .get("revision")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| anyhow!("missing note revision"))?;
                    let versions = [Side::Base, Side::Local, Side::Remote]
                        .iter()
                        .map(|side| {
                            self.branches
                                .units(*side)
                                .notes
                                .iter()
                                .find(|x| x.id == n.id)
                                .map(|x| note_version(self.branches, *side, x))
                                .transpose()
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let max = versions
                        .iter()
                        .flatten()
                        .filter_map(|v| v.document.as_ref()?.get("revision")?.as_u64())
                        .max()
                        .unwrap_or(revision);
                    let eq = |a: Option<&NoteVersion>, b: Option<&NoteVersion>| match (a, b) {
                        (None, None) => true,
                        (Some(a), Some(b)) => note_version_eq(a, b),
                        _ => false,
                    };
                    let concurrent = !eq(versions[1].as_ref(), versions[0].as_ref())
                        && !eq(versions[2].as_ref(), versions[0].as_ref())
                        && !eq(versions[1].as_ref(), versions[2].as_ref());
                    if concurrent || revision < max {
                        let next_revision=max.checked_add(1).ok_or_else(||anyhow!("note revision overflow"))?;
                        document["revision"] = json!(next_revision);
                        reader_assistant::update_merged_revision(&mut n,&mut document,next_revision)?;
                        let bytes = serde_json::to_vec_pretty(&document)?;
                        ensure!(
                            bytes.len() as u64 <= MAX_JSON_BYTES,
                            "merged note document too large"
                        );
                        n.document = Some(store_bytes(
                            &self.branches.local_dir,
                            &format!("notes/{}-merge-{}.json", n.id, Uuid::new_v4()),
                            &bytes,
                        )?);
                    } else {
                        n.document = Some(self.copy_or_unique(p.side, doc, "notes", ".json")?);
                    }
                }
                let mut resources = Vec::new();
                for r in n.resources {
                    resources.push(self.resource(
                        Pick {
                            side: p.side,
                            value: r,
                        },
                        &n.id,
                    )?);
                }
                n.resources = resources;
                rich_notes::verify_note_document_staged(&self.branches.local_dir, &n)?;
                Ok(n)
            }
            PlannedNote::Blocks {
                note_id,
                document,
                resources,
            } => {
                let projected = project_rich_document(&document)?;
                let bytes = serde_json::to_vec_pretty(&document)?;
                ensure!(
                    bytes.len() as u64 <= MAX_JSON_BYTES,
                    "merged note document exceeds limit"
                );
                let version = Uuid::new_v4().to_string();
                let doc = store_bytes(
                    &self.branches.local_dir,
                    &format!("notes/{note_id}-{version}.json"),
                    &bytes,
                )?;
                let md = store_bytes(
                    &self.branches.local_dir,
                    &format!("notes/{note_id}-{version}.md"),
                    projected.as_bytes(),
                )?;
                let resources = resources
                    .into_iter()
                    .map(|r| self.resource(r, &note_id))
                    .collect::<Result<Vec<_>>>()?;
                let n = Note {
                    id: note_id,
                    text: projected,
                    relative_path: md.relative_path,
                    sha256: md.sha256,
                    size: md.size,
                    document: Some(doc),
                    resources,
                    evidence: None,
                    reader_assistant:None,
                };
                rich_notes::verify_note_document_staged(&self.branches.local_dir, &n)?;
                Ok(n)
            }
        }
    }
    fn annotation(&self, plan: PlannedAnnotation) -> Result<Annotation> {
        match plan {
            PlannedAnnotation::Picked(p) => {
                let mut a = p.value;
                let f = StoredFile {
                    relative_path: a.relative_path.clone(),
                    sha256: a.sha256.clone(),
                    size: a.size,
                };
                a.relative_path = self
                    .copy_or_unique(p.side, &f, "annotations", ".json")?
                    .relative_path;
                Ok(a)
            }
            PlannedAnnotation::Fields {
                id,
                attachment_version,
                input,
                ..
            } => {
                let f = store_bytes(
                    &self.branches.local_dir,
                    &format!("annotations/{id}-merge-{}.json", Uuid::new_v4()),
                    &serde_json::to_vec_pretty(&input)?,
                )?;
                Ok(Annotation {
                    id,
                    attachment_id: input.attachment_id,
                    attachment_version,
                    kind: input.kind,
                    text: input.text,
                    comment: input.comment,
                    page: input.page,
                    timestamp_ms: input.timestamp_ms,
                    anchor: input.anchor,
                    color: input.color,
                    relative_path: f.relative_path,
                    sha256: f.sha256,
                    size: f.size,
                })
            }
        }
    }
    fn correction(&self, p: Pick<OcrCorrectionRecord>) -> Result<OcrCorrectionRecord> {
        let mut c = p.value;
        let key = correction_key(&c);
        let versions = [Side::Base, Side::Local, Side::Remote]
            .iter()
            .map(|side| {
                self.branches
                    .units(*side)
                    .ocr_corrections
                    .iter()
                    .find(|x| correction_key(x) == key)
            })
            .collect::<Vec<_>>();
        let max = versions
            .iter()
            .flatten()
            .map(|r| r.revision)
            .max()
            .unwrap_or(c.revision);
        let equal = |a: Option<&OcrCorrectionRecord>, b: Option<&OcrCorrectionRecord>| match (a, b)
        {
            (None, None) => true,
            (Some(a), Some(b)) => correction_eq(a, b),
            _ => false,
        };
        let concurrent = !equal(versions[1], versions[0])
            && !equal(versions[2], versions[0])
            && !equal(versions[1], versions[2]);
        if concurrent || c.revision < max {
            return ocr_corrections::revise_correction_record(
                &self.branches.local_dir,
                &c,
                max.checked_add(1)
                    .ok_or_else(|| anyhow!("OCR revision overflow"))?,
            );
        }
        let f = self.copy_or_unique(p.side, &c.stored_file(), "ocr-corrections", ".json")?;
        c.relative_path = f.relative_path;
        Ok(c)
    }
    fn delta(&self, p: Pick<Delta>) -> Result<Delta> {
        let mut d = p.value;
        let f = StoredFile {
            relative_path: d.relative_path.clone(),
            sha256: d.sha256.clone(),
            size: d.size,
        };
        d.relative_path = self
            .copy_or_unique(
                p.side,
                &f,
                "changes",
                &safe_extension(Path::new(&d.file_name)),
            )?
            .relative_path;
        Ok(d)
    }
}
fn verify_archive_inventory(path: &Path, expected: &BTreeMap<String, StoredFile>) -> Result<()> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    ensure!(
        zip.len() == expected.len(),
        "merge branch archive entry count mismatch"
    );
    let mut seen = BTreeSet::new();
    let mut buf = vec![0u8; 1024 * 1024];
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = entry.name().to_owned();
        ensure!(
            !entry.is_dir() && seen.insert(name.clone()),
            "invalid merge branch archive entry"
        );
        let f = expected
            .get(&name)
            .ok_or_else(|| anyhow!("unexpected merge branch archive entry"))?;
        ensure!(entry.size() == f.size, "merge branch archive size mismatch");
        let mut sha = Sha256::new();
        let mut count = 0u64;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            ensure!(count <= f.size, "oversized branch archive entry");
            sha.update(&buf[..n]);
        }
        ensure!(
            count == f.size && hex::encode(sha.finalize()) == f.sha256,
            "merge branch archive checksum mismatch"
        );
    }
    Ok(())
}
fn archive_remote(root: &Path, branches: &Branches) -> Result<StoredFile> {
    let rel = format!("merge-branches/{}.lit", branches.remote_inventory_sha);
    let dest = branches.local_dir.join(&rel);
    if dest.exists() {
        let path = checked_file(&branches.local_dir, &rel)?;
        verify_archive_inventory(&path, &branches.remote_files)?;
        return hash_file(&path, &rel);
    }
    let stage = Stage::new(root)?;
    let path = stage.path.join("remote.lit");
    let mut zip = ZipWriter::new(create_new(&path)?);
    let mut buf = vec![0u8; 1024 * 1024];
    for (name, file) in &branches.remote_files {
        zip.start_file(
            name,
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(true),
        )?;
        let mut src = unit_file_reader(&branches.remote_dir, name)?;
        let mut sha = Sha256::new();
        let mut count = 0u64;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            count = count
                .checked_add(n as u64)
                .ok_or_else(|| anyhow!("archive length overflow"))?;
            ensure!(count <= file.size, "merge branch changed during archive");
            sha.update(&buf[..n]);
            zip.write_all(&buf[..n])?;
        }
        ensure!(
            count == file.size && hex::encode(sha.finalize()) == file.sha256,
            "merge branch changed during archive"
        );
    }
    zip.finish()?.sync_all()?;
    store_file(&branches.local_dir, &rel, &path)
}
fn preflight_package(m: &UnitManifest, local_files: &BTreeMap<String, StoredFile>) -> Result<()> {
    let mut inventory = local_files.clone();
    collect_manifest_files(m, &mut inventory)?;
    ensure!(
        inventory.len() + 1 <= MAX_PACKAGE_ENTRIES,
        "merged unit exceeds package entry limit"
    );
    let mut total = serde_json::to_vec_pretty(m)?.len() as u64 + 1;
    ensure!(
        total <= MAX_JSON_BYTES,
        "merged manifest exceeds size limit"
    );
    for file in inventory.values() {
        total = total
            .checked_add(file.size)
            .ok_or_else(|| anyhow!("merged unit size overflow"))?;
    }
    ensure!(
        total <= MAX_PACKAGE_BYTES,
        "merged unit including archived branch exceeds package size limit"
    );
    Ok(())
}

impl Library {
    /// Read-only, fully verified semantic conflict preview. Remote must be a complete
    /// staged independent unit directory. No changes until every conflict has a choice.
    pub fn preview_unit_merge(&self, id: &str, remote_dir: &Path) -> Result<UnitMergePreview> {
        let branches = load_branches(self.unit_path(id)?, remote_dir, id)?;
        preview_from(&branches)
    }
    pub fn merge_unit(
        &mut self,
        preview: &UnitMergePreview,
        remote_dir: &Path,
        choices: &BTreeMap<String, UnitMergeChoice>,
    ) -> Result<UnitMergeResult> {
        let branches = load_branches(
            self.unit_path(&preview.unit_id)?,
            remote_dir,
            &preview.unit_id,
        )?;
        let fresh = preview_from(&branches)?;
        ensure!(
            &fresh == preview,
            "stale or modified merge preview; refresh before applying choices"
        );
        ensure!(
            choices.len() == preview.conflicts.len()
                && preview
                    .conflicts
                    .iter()
                    .all(|c| choices.contains_key(&c.id)),
            "every merge conflict requires exactly one explicit choice"
        );
        let mut ctx = Context {
            choices,
            conflicts: vec![],
        };
        let dependencies = preview
            .conflicts
            .iter()
            .any(|c| c.id == "unit/dependencies");
        let plan = construct_plan(&branches, &mut ctx, dependencies)?;
        ensure!(
            ctx.conflicts.iter().all(|c| choices.contains_key(&c.id)),
            "merge choices introduced a new conflict; preview again"
        );
        ensure!(dependency_ok(&plan,&branches),"merge choices are incompatible: retained annotation/delta refers to a missing or different attachment version");
        let materializer = Materializer {
            branches: &branches,
        };
        let mut m = branches.local.clone();
        m.title = plan.title;
        m.deleted = plan.deleted;
        m.metadata = plan.metadata;
        m.attachments = plan
            .attachments
            .into_iter()
            .map(|p| materializer.attachment(p))
            .collect::<Result<Vec<_>>>()?;
        m.notes = plan
            .notes
            .into_iter()
            .map(|p| materializer.note(p))
            .collect::<Result<Vec<_>>>()?;
        m.annotations = plan
            .annotations
            .into_iter()
            .map(|p| materializer.annotation(p))
            .collect::<Result<Vec<_>>>()?;
        m.deltas = plan
            .deltas
            .into_iter()
            .map(|p| materializer.delta(p))
            .collect::<Result<Vec<_>>>()?;
        m.ocr_corrections = plan
            .ocr_corrections
            .into_iter()
            .map(|p| materializer.correction(p))
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            !m.merge_branches
                .iter()
                .any(|b| b.remote_inventory_sha256 == branches.remote_inventory_sha),
            "incoming branch already archived"
        );
        let archive = archive_remote(&self.root, &branches)?;
        let revision = m
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow!("merge revision overflow"))?;
        let branch = MergeBranch {
            base_revision: branches.base.revision,
            base_sha256: branches.base_sha.clone(),
            base_side: branches.base_side,
            local_parent_revision: branches.local.revision,
            local_parent_sha256: branches.local_sha.clone(),
            remote_revision: branches.remote.revision,
            remote_sha256: branches.remote_sha.clone(),
            remote_inventory_sha256: branches.remote_inventory_sha.clone(),
            merge_revision: revision,
            archive,
        };
        verify_branch_record(&branches.local_dir, &m.id, &branch)?;
        m.merge_branches.push(branch.clone());
        // Validate the exact successor before committing, including the complete retained
        // file closure and portable package limits. The local revision itself is never overwritten.
        let mut candidate = m.clone();
        candidate.parent_revision = Some(m.revision);
        candidate.revision = revision;
        validate_manifest(&candidate)?;
        preflight_package(&candidate, &branches.local_files)?;
        self.commit(m)?;
        let (committed, files) = verify_directory(&branches.local_dir)?;
        ensure!(
            committed == candidate,
            "merged revision differs from validated plan"
        );
        Ok(UnitMergeResult {
            unit_id: committed.id,
            revision: committed.revision,
            manifest_sha256: revision_digest(&files, revision)?,
            remote_manifest_sha256: branch.remote_sha256,
            remote_inventory_sha256: branch.remote_inventory_sha256,
            branch_archive_path: branch.archive.relative_path,
            deleted: committed.deleted,
        })
    }
    /// Recover the preserved incoming branch as a standalone .lit package.
    pub fn export_merge_branch(
        &self,
        id: &str,
        remote_inventory_sha256: &str,
        dest: &Path,
    ) -> Result<()> {
        let unit = self.unit_path(id)?;
        let (m, _) = verify_directory(&unit)?;
        let branch = m
            .merge_branches
            .iter()
            .find(|b| b.remote_inventory_sha256 == remote_inventory_sha256)
            .ok_or_else(|| anyhow!("merge branch not found"))?;
        ensure!(
            dest.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("lit")),
            "branch export requires .lit suffix"
        );
        let src = checked_file(&unit, &branch.archive.relative_path)?;
        ensure!(
            hash_file(&src, &branch.archive.relative_path)? == branch.archive,
            "branch archive checksum mismatch"
        );
        let mut out = create_new(dest)?;
        let result = io::copy(&mut File::open(src)?, &mut out).and_then(|_| out.sync_all());
        if let Err(e) = result {
            drop(out);
            let _ = fs::remove_file(dest);
            return Err(e.into());
        }
        Ok(())
    }
    /// Prove a divergent remote native head is an actual parent of a retained merge
    /// revision, not a caller-supplied scalar generation. Sync additionally binds the
    /// authenticated remote plan ID and explicit current local tree approval.
    pub fn verify_merge_provenance(
        &self,
        id: &str,
        remote_latest_manifest_sha256: &str,
    ) -> Result<()> {
        self.verify_merge_provenance_inventory(id, remote_latest_manifest_sha256, None)
    }
    pub fn verify_merge_provenance_inventory(
        &self,
        id: &str,
        remote_latest_manifest_sha256: &str,
        remote_inventory_sha256: Option<&str>,
    ) -> Result<()> {
        ensure!(
            digest_ok(remote_latest_manifest_sha256),
            "invalid remote manifest digest"
        );
        let unit = self.unit_path(id)?;
        let (m, _) = verify_directory(&unit)?;
        let matches = m
            .merge_branches
            .iter()
            .filter(|branch| {
                branch.remote_sha256 == remote_latest_manifest_sha256
                    && remote_inventory_sha256
                        .is_none_or(|expected| expected == branch.remote_inventory_sha256)
            })
            .collect::<Vec<_>>();
        ensure!(
            matches.len() == 1,
            "missing or ambiguous retained remote merge parent"
        );
        let branch = matches[0];
        let merged = self.load_revision(id, branch.merge_revision)?;
        ensure!(
            merged.parent_revision == Some(branch.local_parent_revision)
                && merged.merge_branches.iter().any(|b| b == branch),
            "merge provenance missing from originating merge revision"
        );
        verify_branch_record(&unit, id, branch)?;
        ensure!(
            hash_file(
                &checked_file(&unit, &branch.archive.relative_path)?,
                &branch.archive.relative_path
            )? == branch.archive,
            "merge archive checksum mismatch"
        );
        Ok(())
    }
}
/// Inspect a complete staged remote unit head after verifying its full immutable history.
pub fn inspect_unit_head(path: &Path) -> Result<UnitManifest> {
    Ok(verify_directory(path)?.0)
}
