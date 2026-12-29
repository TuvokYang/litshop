//! Independent authoritative organization control unit. A small framed pack
//! stores exact native revision bytes once within this unit, and immutable
//! frame roots identify complete validated primary histories. Retained prior
//! frames are never rewritten. The transport authenticates the complete file.
use super::*;
use std::io::Cursor;

const MAGIC: &[u8; 8] = b"LITORG02";
const FRAME: &[u8; 4] = b"ORGF";
const MAX_CONTROL: usize = 256 * 1024 * 1024;
const MAX_RECORDS: usize = MAX_PACKAGE_ENTRIES;
type Digest32 = [u8; 32];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrganizationControlInfo {
    pub format_version: u32,
    pub commits: u64,
    pub current_revision: u64,
    pub retained_records: usize,
    pub current: OrganizationSnapshot,
    pub sha256: String,
    pub size: u64,
}

pub struct OrganizationControlMergeRequest<'a> {
    pub preview: &'a OrganizationMergePreview,
    pub base: Option<&'a OrganizationSnapshot>,
    pub local: &'a OrganizationSnapshot,
    pub remote: &'a OrganizationSnapshot,
    pub choices: &'a BTreeMap<String, OrganizationMergeChoice>,
}

struct Pack {
    bytes: Vec<u8>,
    records: BTreeMap<Digest32, Vec<u8>>,
    primary: Vec<Digest32>,
    tail: Digest32,
    commits: u64,
    current: OrganizationSnapshot,
}

fn digest(bytes: &[u8]) -> Digest32 {
    Sha256::digest(bytes).into()
}
fn take<'a>(input: &mut Cursor<&'a [u8]>, n: usize) -> Result<&'a [u8]> {
    let start = usize::try_from(input.position())?;
    let end = start.checked_add(n).context("control offset overflow")?;
    ensure!(
        end <= input.get_ref().len(),
        "truncated organization control pack"
    );
    input.set_position(end as u64);
    Ok(&input.get_ref()[start..end])
}
fn u32_read(r: &mut Cursor<&[u8]>) -> Result<usize> {
    Ok(u32::from_be_bytes(take(r, 4)?.try_into()?) as usize)
}
fn u64_read(r: &mut Cursor<&[u8]>) -> Result<u64> {
    Ok(u64::from_be_bytes(take(r, 8)?.try_into()?))
}
fn hash_read(r: &mut Cursor<&[u8]>) -> Result<Digest32> {
    Ok(take(r, 32)?.try_into()?)
}
fn u32_put(buf: &mut Vec<u8>, n: usize) -> Result<()> {
    buf.extend_from_slice(&u32::try_from(n)?.to_be_bytes());
    Ok(())
}

fn parse_record(bytes: &[u8]) -> Result<OrganizationRecord> {
    ensure!(
        bytes.len() as u64 <= MAX_JSON_BYTES,
        "organization control record too large"
    );
    Ok(serde_json::from_slice(bytes)?)
}
/// Every frame's primary chain is checked, including historical merge proofs.
/// No unreferenced bytes are interpreted as native records.
fn verify_chain(
    records: &BTreeMap<Digest32, Vec<u8>>,
    ids: &[Digest32],
) -> Result<OrganizationSnapshot> {
    ensure!(
        ids.len() <= MAX_RECORDS,
        "organization control chain too long"
    );
    let mut previous = None;
    let mut snapshot = OrganizationSnapshot::default();
    for (i, id) in ids.iter().enumerate() {
        let bytes = records
            .get(id)
            .context("organization control missing referenced record")?;
        ensure!(
            digest(bytes) == *id,
            "organization control record hash differs"
        );
        let record = parse_record(bytes)?;
        let rev = i as u64 + 1;
        ensure!(
            record.format == ORGANIZATION_MAGIC
                && record.revision == rev
                && record.previous_sha256 == previous,
            "organization control ancestry mismatch"
        );
        ensure!(
            canonical_organization_snapshot(&record.snapshot)? == record.snapshot
                && organization_content_digest(&record.snapshot)? == record.content_sha256,
            "organization control snapshot invalid"
        );
        ensure_archived_source_receipts_retained(&snapshot, &record.snapshot)?;
        if let Some(audit) = &record.merge_audit {
            audit.verify(rev, &snapshot, &record.snapshot)?;
        }
        previous = Some(record_digest(&record)?);
        snapshot = record.snapshot;
    }
    Ok(snapshot)
}
impl Pack {
    fn empty() -> Self {
        Self {
            bytes: MAGIC.to_vec(),
            records: BTreeMap::new(),
            primary: vec![],
            tail: [0; 32],
            commits: 0,
            current: OrganizationSnapshot::default(),
        }
    }
    fn parse(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_CONTROL,
            "organization control exceeds size budget"
        );
        let mut r = Cursor::new(bytes.as_slice());
        ensure!(
            take(&mut r, MAGIC.len())? == MAGIC,
            "unsupported organization control format"
        );
        let mut p = Self::empty();
        while r.position() < bytes.len() as u64 {
            let start = r.position() as usize;
            ensure!(
                take(&mut r, 4)? == FRAME,
                "invalid organization control frame"
            );
            let len = usize::try_from(u64_read(&mut r)?)?;
            let payload = take(&mut r, len)?;
            let end = r.position() as usize;
            let expected = hash_read(&mut r)?;
            ensure!(
                digest(&bytes[start..end]) == expected,
                "organization control frame checksum mismatch"
            );
            let mut f = Cursor::new(payload);
            let seq = u64_read(&mut f)?;
            ensure!(
                seq == p
                    .commits
                    .checked_add(1)
                    .context("control sequence overflow")?
                    && seq <= MAX_RECORDS as u64
                    && hash_read(&mut f)? == p.tail,
                "organization control frame order/parent mismatch"
            );
            let n = u32_read(&mut f)?;
            ensure!(
                n <= MAX_RECORDS
                    && p.records
                        .len()
                        .checked_add(n)
                        .is_some_and(|v| v <= MAX_RECORDS),
                "too many organization control records"
            );
            let mut introduced = BTreeSet::new();
            for _ in 0..n {
                let id = hash_read(&mut f)?;
                let size = u32_read(&mut f)?;
                ensure!(
                    size as u64 <= MAX_JSON_BYTES,
                    "organization control record exceeds budget"
                );
                let raw = take(&mut f, size)?;
                ensure!(
                    digest(raw) == id && !p.records.contains_key(&id),
                    "duplicate/corrupt organization control record"
                );
                parse_record(raw)?;
                introduced.insert(id);
                p.records.insert(id, raw.to_vec());
            }
            let chain_count = u32_read(&mut f)?;
            ensure!(
                chain_count <= MAX_RECORDS,
                "organization control primary chain exceeds budget"
            );
            let mut primary = Vec::with_capacity(chain_count);
            for _ in 0..chain_count {
                primary.push(hash_read(&mut f)?);
            }
            ensure!(
                f.position() == payload.len() as u64,
                "trailing organization control frame data"
            );
            let referenced: BTreeSet<_> = primary.iter().copied().collect();
            ensure!(
                referenced.len() == primary.len() && introduced.is_subset(&referenced),
                "duplicate or unreferenced organization control records"
            );
            p.current = verify_chain(&p.records, &primary)?;
            p.primary = primary;
            p.tail = expected;
            p.commits = seq;
        }
        ensure!(p.commits > 0, "organization control has no committed frame");
        p.bytes = bytes;
        Ok(p)
    }
    fn load(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_CONTROL as u64,
            "invalid organization control file"
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "organization control reparse point"
            );
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_CONTROL as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == meta.len(),
            "organization control file changed during read"
        );
        Self::parse(bytes)
    }
    fn append(&mut self, records: Vec<Vec<u8>>) -> Result<()> {
        ensure!(
            records.len() <= MAX_RECORDS,
            "organization control chain too long"
        );
        let mut primary = Vec::with_capacity(records.len());
        let mut new = BTreeMap::new();
        for raw in records {
            let id = digest(&raw);
            ensure!(
                raw.len() as u64 <= MAX_JSON_BYTES,
                "organization record too large"
            );
            if !self.records.contains_key(&id) {
                ensure!(
                    new.insert(id, raw).is_none(),
                    "duplicate organization revision"
                );
            }
            primary.push(id);
        }
        // No change means exact immutable bytes, even on resumed publication.
        if self.commits > 0
            && (self.primary == primary
                || (new.is_empty() && verify_chain(&self.records, &primary)? == self.current))
        {
            return Ok(());
        }
        let seq = self
            .commits
            .checked_add(1)
            .context("control sequence overflow")?;
        ensure!(
            seq <= MAX_RECORDS as u64
                && self
                    .records
                    .len()
                    .checked_add(new.len())
                    .is_some_and(|v| v <= MAX_RECORDS),
            "organization control record limit"
        );
        let mut payload = Vec::new();
        payload.extend_from_slice(&seq.to_be_bytes());
        payload.extend_from_slice(&self.tail);
        u32_put(&mut payload, new.len())?;
        for (id, raw) in &new {
            payload.extend_from_slice(id);
            u32_put(&mut payload, raw.len())?;
            payload.extend_from_slice(raw);
            ensure!(
                payload.len() <= MAX_CONTROL,
                "organization control frame too large"
            );
        }
        u32_put(&mut payload, primary.len())?;
        for id in &primary {
            payload.extend_from_slice(id);
        }
        let mut frame = Vec::with_capacity(12 + payload.len() + 32);
        frame.extend_from_slice(FRAME);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        frame.extend_from_slice(&payload);
        let tail = digest(&frame);
        frame.extend_from_slice(&tail);
        ensure!(
            self.bytes
                .len()
                .checked_add(frame.len())
                .is_some_and(|v| v <= MAX_CONTROL),
            "organization control exceeds pack budget"
        );
        self.records.extend(new);
        self.current = verify_chain(&self.records, &primary)?;
        self.primary = primary;
        self.tail = tail;
        self.commits = seq;
        self.bytes.extend_from_slice(&frame);
        Ok(())
    }
    fn info(&self) -> OrganizationControlInfo {
        OrganizationControlInfo {
            format_version: 2,
            commits: self.commits,
            current_revision: self.primary.len() as u64,
            retained_records: self.records.len(),
            current: self.current.clone(),
            sha256: hex::encode(digest(&self.bytes)),
            size: self.bytes.len() as u64,
        }
    }
}
fn current_history(lib: &Library) -> Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for file in inventory(lib.root())? {
        let bytes = fs::read(checked_file(lib.root(), &file.relative_path)?)?;
        ensure!(
            bytes.len() as u64 == file.size && hex::encode(digest(&bytes)) == file.sha256,
            "organization history changed during copy"
        );
        total = total
            .checked_add(bytes.len())
            .context("organization history size overflow")?;
        ensure!(
            total <= MAX_CONTROL,
            "organization history exceeds control pack budget"
        );
        out.push(bytes);
    }
    Ok(out)
}
fn raw_record(record: &OrganizationRecord) -> Result<Vec<u8>> {
    let mut raw = serde_json::to_vec_pretty(record)?;
    raw.push(b'\n');
    ensure!(
        raw.len() as u64 <= MAX_JSON_BYTES,
        "organization candidate exceeds record limit"
    );
    Ok(raw)
}

pub fn inspect_organization_control(path: &Path) -> Result<OrganizationControlInfo> {
    Ok(Pack::load(path)?.info())
}

impl Library {
    /// Build a deterministic standalone control candidate without changing local
    /// authoritative organization. Prior authenticated remote pack is an exact
    /// prefix; divergent original branches remain retained in its prior frames.
    pub fn export_organization_control(
        &self,
        target: &OrganizationSnapshot,
        merge: Option<OrganizationControlMergeRequest<'_>>,
        prior: Option<&Path>,
        output: &Path,
    ) -> Result<OrganizationControlInfo> {
        let target = canonical_organization_snapshot(target)?;
        let local = self.organization()?;
        let mut histories = current_history(self)?;
        ensure!(
            histories.len() as u64 == local.revision,
            "local organization revision changed"
        );
        let mut pack = if let Some(prior) = prior {
            Pack::load(prior)?
        } else {
            Pack::empty()
        };
        // If remote history was lost but a locally retained authenticated control
        // pack exists, preserve its branches in the new pack when exact prefix
        // compatibility permits. Never silently drop divergent retained evidence.
        for file in retained_inventory(self.root())? {
            let kept = Pack::load(&checked_file(self.root(), &file.relative_path)?)?;
            if pack.bytes.starts_with(&kept.bytes) {
                continue;
            }
            if kept.bytes.starts_with(&pack.bytes) {
                pack = kept;
                continue;
            }
            bail!("divergent retained organization control history; export/merge review required");
        }
        // Pulling a known remote control into a fresh device should not create
        // a second identical remote revision merely because local starts empty.
        let prior_suffices = merge.is_none()
            && pack.commits > 0
            && pack.current == target
            && histories
                .iter()
                .all(|r| pack.records.contains_key(&digest(r)));
        let previous = histories.last().map(|r| parse_record(r)).transpose()?;
        if let Some(merge) = merge {
            let resolved = resolve_organization_merge(
                merge.preview,
                merge.base,
                merge.local,
                merge.remote,
                merge.choices,
            )?;
            ensure!(
                resolved == target,
                "organization control target differs from exact semantic merge"
            );
            let base = merge
                .base
                .map(canonical_organization_snapshot)
                .transpose()?;
            let own = canonical_organization_snapshot(merge.local)?;
            let remote = canonical_organization_snapshot(merge.remote)?;
            let mut audit = OrganizationMergeAudit {
                revision: local.revision,
                plan_id: merge.preview.plan_id.clone(),
                base,
                local_sha256: organization_content_digest(&own)?,
                remote_sha256: organization_content_digest(&remote)?,
                target_sha256: organization_content_digest(&target)?,
                remote,
                choices: merge.choices.clone(),
            };
            let already = local.snapshot() == target
                && previous.as_ref().and_then(|r| r.merge_audit.as_ref()) == Some(&audit);
            if !already {
                ensure!(
                    local.snapshot() == own,
                    "organization control merge local snapshot changed"
                );
                audit.revision = local
                    .revision
                    .checked_add(1)
                    .context("organization revision overflow")?;
                audit.verify(audit.revision, &own, &target)?;
                histories.push(raw_record(&OrganizationRecord {
                    format: ORGANIZATION_MAGIC.into(),
                    revision: audit.revision,
                    previous_sha256: previous.as_ref().map(record_digest).transpose()?,
                    content_sha256: audit.target_sha256.clone(),
                    snapshot: target.clone(),
                    merge_audit: Some(audit),
                })?);
            }
        } else if !prior_suffices && local.snapshot() != target {
            histories.push(raw_record(&OrganizationRecord {
                format: ORGANIZATION_MAGIC.into(),
                revision: local
                    .revision
                    .checked_add(1)
                    .context("organization revision overflow")?,
                previous_sha256: previous.as_ref().map(record_digest).transpose()?,
                content_sha256: organization_content_digest(&target)?,
                snapshot: target.clone(),
                merge_audit: None,
            })?);
        }
        if !prior_suffices {
            pack.append(histories)?;
        }
        ensure!(
            pack.current == target,
            "organization control candidate is not target snapshot"
        );
        let verified = Pack::parse(pack.bytes.clone())?;
        ensure!(
            verified.info() == pack.info(),
            "organization control candidate failed replay"
        );
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        checked_dir(parent)?;
        let name = output
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid control filename")?;
        ensure!(
            name == "organization.control",
            "unexpected organization control filename"
        );
        let info = pack.info();
        if output.exists() {
            ensure!(
                inspect_organization_control(output)? == info,
                "existing control candidate differs"
            );
            return Ok(info);
        }
        ensure!(
            store_bytes(parent, name, &pack.bytes)?.sha256 == info.sha256,
            "control write hash mismatch"
        );
        Ok(info)
    }
    /// Strict independent recovery. Only an exact compatible journal lineage is
    /// applied; before any visible writes retain the full verified pack so all
    /// remote prior frames/branches remain available through independent backup.
    pub fn retain_organization_control(
        &self,
        path: &Path,
        expected: &OrganizationSnapshot,
    ) -> Result<OrganizationControlInfo> {
        let pack = Pack::load(path)?;
        let info = pack.info();
        ensure!(
            info.current == canonical_organization_snapshot(expected)?,
            "authenticated organization control differs from expected target"
        );
        let mut redundant = Vec::new();
        let mut already_contained = false;
        for file in retained_inventory(self.root())? {
            let path = checked_file(self.root(), &file.relative_path)?;
            let old = Pack::load(&path)?;
            if old.bytes.starts_with(&pack.bytes) {
                // The incoming older frame sequence is already stored byte for byte
                // inside the longer, fully verified local pack.
                already_contained = true;
            } else if pack.bytes.starts_with(&old.bytes) {
                redundant.push(path);
            }
        }
        if already_contained {
            return Ok(info);
        }
        let rel = format!("organization-control/{}.pack", info.sha256);
        if self.root().join(&rel).exists() {
            ensure!(
                inspect_organization_control(&checked_file(self.root(), &rel)?)? == info,
                "retained organization control differs"
            );
        } else {
            let stored = store_bytes(self.root(), &rel, &pack.bytes)?;
            ensure!(
                stored.sha256 == info.sha256 && stored.size == info.size,
                "retained organization control hash mismatch"
            );
        }
        // This is exact-prefix physical consolidation, not revision deletion:
        // new durable pack contains every byte of each redundant old pack.
        // Divergent histories are kept. Crash before/during this cleanup leaves
        // either both valid packs or the verified superset, never loses a frame.
        let verified = Pack::load(&checked_file(self.root(), &rel)?)?;
        ensure!(
            verified.bytes == pack.bytes,
            "retained control changed after durable publish"
        );
        for old_path in redundant {
            let old = Pack::load(&old_path)?;
            ensure!(
                verified.bytes.starts_with(&old.bytes),
                "refuse nonprefix organization control cleanup"
            );
            fs::remove_file(old_path)?;
        }
        sync_dir(&self.root().join("organization-control"))?;
        Ok(info)
    }
    pub fn restore_organization_control(&mut self, path: &Path) -> Result<OrganizationControlInfo> {
        let pack = Pack::load(path)?;
        let own = current_history(self)?;
        let ids = own.iter().map(|b| digest(b)).collect::<Vec<_>>();
        ensure!(
            pack.primary.starts_with(&ids) || ids.starts_with(&pack.primary),
            "divergent organization history; review required"
        );
        let info = self.retain_organization_control(path, &pack.current)?;
        ensure!(
            info.sha256 == hex::encode(digest(&pack.bytes)),
            "control changed during restore"
        );
        if pack.primary.starts_with(&ids) {
            for (i, id) in pack.primary.iter().enumerate().skip(ids.len()) {
                publish_bytes(
                    self.root(),
                    i as u64 + 1,
                    pack.records.get(id).context("missing retained record")?,
                )?;
            }
            ensure!(
                self.organization_snapshot()? == info.current,
                "restored organization control target differs"
            );
        }
        Ok(info)
    }
}

pub(crate) fn retained_inventory(root: &Path) -> Result<Vec<StoredFile>> {
    let dir = root.join("organization-control");
    if !dir.exists() {
        return Ok(vec![]);
    }
    checked_dir(&dir)?;
    let mut result = Vec::new();
    for entry in fs::read_dir(&dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow!("invalid retained control name"))?;
        if name.starts_with(".staging-") {
            ensure!(
                entry.file_type()?.is_file(),
                "invalid retained control staging entry"
            );
            continue;
        }
        let hex = name
            .strip_suffix(".pack")
            .context("unexpected retained organization control file")?;
        ensure!(
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "invalid retained organization control hash name"
        );
        let rel = format!("organization-control/{name}");
        let pack = Pack::load(&checked_file(root, &rel)?)?;
        let info = pack.info();
        ensure!(
            hex == info.sha256,
            "retained organization control identity differs"
        );
        result.push(StoredFile {
            relative_path: rel,
            sha256: info.sha256,
            size: info.size,
        });
        ensure!(
            result.len() <= MAX_RECORDS,
            "too many retained organization controls"
        );
    }
    result.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(result)
}
pub(crate) fn copy_retained(source: &Path, dest: &Path, expected: &[StoredFile]) -> Result<()> {
    ensure!(
        retained_inventory(source)? == expected,
        "retained control inventory differs"
    );
    for file in expected {
        let src = checked_file(source, &file.relative_path)?;
        if dest.join(&file.relative_path).exists() {
            ensure!(
                hash_file(
                    &checked_file(dest, &file.relative_path)?,
                    &file.relative_path
                )? == *file,
                "retained control collision"
            );
        } else {
            ensure!(
                store_file(dest, &file.relative_path, &src)? == *file,
                "retained control copy differs"
            );
        }
    }
    Ok(())
}
