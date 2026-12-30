//! Bounded metadata-only new-unit ingestion. The operation receipt is
//! explicit retry identity, never a condition for independent .lit recovery.
use super::*;

pub const METADATA_BATCH_MAX_ITEMS: usize = 64;
pub const METADATA_BATCH_MAX_BYTES: usize = 4 * 1024 * 1024;
const RECEIPTS_DIR: &str = "metadata-ingest";
const RECEIPT_MAX_BYTES: u64 = 128 * 1024;
#[derive(Default, Serialize)]
pub(crate) struct MetadataBatchProfile {
    items: usize,
    newly_published: usize,
    planning_micros: u64,
    staging_micros: u64,
    plan_receipt_micros: u64,
    dirty_intent_micros: u64,
    rename_and_sync_micros: u64,
    pub(crate) projection_prepare_micros: u64,
    pub(crate) initial_proof: crate::index::InitialProjectionProfile,
    pub(crate) projection_sql_micros: u64,
    pub(crate) fts_write_micros: u64,
    pub(crate) seal_commit_micros: u64,
    pub(crate) index_marker_micros: u64,
    completion_receipt_micros: u64,
    total_micros: u64,
}
fn micros(t: std::time::Instant) -> u64 {
    t.elapsed().as_micros().min(u64::MAX as u128) as u64
}
fn emit_profile(p: &MetadataBatchProfile) {
    if std::env::var("LIT_METADATA_BATCH_PROFILE").is_ok_and(|v| v == "1") {
        if let Ok(raw) = serde_json::to_string(p) {
            eprintln!("LIT_METADATA_BATCH_PROFILE {raw}");
        }
    }
}

/// Allocate a fresh explicit import operation ID before the first publication.
pub fn new_metadata_batch_operation_id() -> String {
    Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataBatchRecord {
    pub title: String,
    pub metadata: Metadata,
}
impl MetadataBatchRecord {
    /// Conservative batch charge covering both compact request bytes
    /// and expanded pretty manifest bytes.
    pub fn encoded_len(&self) -> Result<usize> {
        let compact = serde_json::to_vec(self)?.len();
        let manifest = unit_pack::serialize_manifest(&first_manifest(
            self,
            "00000000-0000-0000-0000-000000000000",
        )?)?
        .len();
        Ok(compact.max(manifest.div_ceil(2)))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataBatchOrigin {
    pub source_sha256: String,
    pub start_ordinal: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataBatchEntry {
    pub ordinal: usize,
    pub unit_id: String,
    pub initial_manifest_sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataBatchReceipt {
    pub operation_id: String,
    pub origin: Option<MetadataBatchOrigin>,
    pub entries: Vec<MetadataBatchEntry>,
    pub complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MetadataBatchEntryState {
    Published,
    Unpublished,
    Conflict,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MetadataBatchStatus {
    pub receipt: MetadataBatchReceipt,
    pub states: Vec<MetadataBatchEntryState>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Plan {
    format: String,
    operation_id: String,
    input_sha256: String,
    origin: Option<MetadataBatchOrigin>,
    entries: Vec<MetadataBatchEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Completion {
    format: String,
    operation_id: String,
    plan_sha256: String,
}

fn hex_digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn assigned_id(operation: &str, ordinal: usize) -> Result<String> {
    let mut h = Sha256::new();
    h.update(b"lit-native-metadata-ingest-unit-v1\0");
    h.update(Uuid::parse_str(operation)?.as_bytes());
    h.update(u64::try_from(ordinal)?.to_be_bytes());
    let mut id = [0; 16];
    id.copy_from_slice(&h.finalize()[..16]);
    // RFC 9562 custom UUIDv8, domain-specific deterministic operation
    // identity, not a content-addressed unit or global CAS.
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(id).to_string())
}
fn first_manifest(record: &MetadataBatchRecord, id: &str) -> Result<UnitManifest> {
    ensure!(!record.title.trim().is_empty(), "title cannot be empty");
    ensure!(
        !record
            .metadata
            .extra
            .keys()
            .any(|k| k.starts_with("lit.merge/")),
        "reserved metadata keys"
    );
    let m = UnitManifest {
        format_version: FORMAT_VERSION,
        id: id.into(),
        title: record.title.trim().into(),
        revision: 1,
        parent_revision: None,
        deleted: false,
        metadata: record.metadata.clone(),
        attachments: vec![],
        notes: vec![],
        annotations: vec![],
        deltas: vec![],
        merge_branches: vec![],
        ocr_corrections: vec![],
    };
    validate_manifest(&m)?;
    Ok(m)
}
fn planned(
    operation: &str,
    records: &[MetadataBatchRecord],
    origin: Option<&MetadataBatchOrigin>,
) -> Result<(Plan, Vec<(UnitManifest, Vec<u8>)>)> {
    validate_id(operation)?;
    ensure!(
        (1..=METADATA_BATCH_MAX_ITEMS).contains(&records.len()),
        "metadata batch item limit"
    );
    let mut total = 0usize;
    let mut manifest_bytes = 0usize;
    let mut input = Sha256::new();
    input.update(b"lit-native-metadata-ingest-input-v1\0");
    input.update((records.len() as u64).to_be_bytes());
    let origin_bytes = serde_json::to_vec(&origin)?;
    input.update((origin_bytes.len() as u64).to_be_bytes());
    input.update(&origin_bytes);
    let mut entries = Vec::with_capacity(records.len());
    let mut manifests = Vec::with_capacity(records.len());
    for (ordinal, record) in records.iter().enumerate() {
        let bytes = serde_json::to_vec(record)?;
        total = total
            .checked_add(bytes.len())
            .context("metadata batch size overflow")?;
        ensure!(
            total <= METADATA_BATCH_MAX_BYTES,
            "metadata batch byte limit"
        );
        input.update((bytes.len() as u64).to_be_bytes());
        input.update(&bytes);
        let id = assigned_id(operation, ordinal)?;
        let m = first_manifest(record, &id)?;
        let raw = unit_pack::serialize_manifest(&m)?;
        manifest_bytes = manifest_bytes
            .checked_add(raw.len())
            .context("metadata manifest size overflow")?;
        // Compact request capped at 4MiB; bound the expanded pretty
        // manifests buffered concurrently as well.
        ensure!(
            manifest_bytes <= 2 * METADATA_BATCH_MAX_BYTES,
            "metadata batch manifest bytes exceed limit"
        );
        entries.push(MetadataBatchEntry {
            ordinal,
            unit_id: id,
            initial_manifest_sha256: hex_digest(&raw),
        });
        manifests.push((m, raw));
    }
    let p = Plan {
        format: "lit-native-metadata-ingest-v1".into(),
        operation_id: operation.into(),
        input_sha256: hex::encode(input.finalize()),
        origin: origin.cloned(),
        entries,
    };
    validate_plan(&p, operation)?;
    Ok((p, manifests))
}
fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn operation_dir(root: &Path, operation: &str, create: bool) -> Result<PathBuf> {
    validate_id(operation)?;
    let receipts = root.join(RECEIPTS_DIR);
    if !present(&receipts)? && create {
        fs::create_dir(&receipts)?;
        sync_dir(root)?;
    }
    checked_dir(&receipts)?;
    let dir = receipts.join(operation);
    if present(&dir)? {
        checked_dir(&dir)?;
    }
    Ok(dir)
}
fn validate_plan(p: &Plan, operation: &str) -> Result<()> {
    ensure!(
        p.format == "lit-native-metadata-ingest-v1"
            && p.operation_id == operation
            && (1..=METADATA_BATCH_MAX_ITEMS).contains(&p.entries.len()),
        "invalid metadata batch receipt"
    );
    let digest = |s: &str| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    ensure!(digest(&p.input_sha256), "invalid metadata input digest");
    if let Some(origin) = &p.origin {
        ensure!(
            digest(&origin.source_sha256)
                && origin.start_ordinal.checked_add(p.entries.len()).is_some(),
            "invalid metadata batch source identity"
        );
    }
    for (i, e) in p.entries.iter().enumerate() {
        ensure!(
            e.ordinal == i
                && e.unit_id == assigned_id(operation, i)?
                && digest(&e.initial_manifest_sha256),
            "invalid metadata batch mapping"
        );
    }
    Ok(())
}
fn read_small<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
    let path = checked_file(dir, name)?;
    ensure!(
        fs::metadata(&path)?.len() <= RECEIPT_MAX_BYTES,
        "oversized metadata operation receipt"
    );
    read_json(&path)
}
fn load_plan(dir: &Path, operation: &str) -> Result<Plan> {
    let p = read_small(dir, "plan.json")?;
    validate_plan(&p, operation)?;
    Ok(p)
}
fn completion(p: &Plan) -> Result<Completion> {
    Ok(Completion {
        format: "lit-native-metadata-ingest-completion-v1".into(),
        operation_id: p.operation_id.clone(),
        plan_sha256: hex_digest(&serde_json::to_vec(p)?),
    })
}
fn is_complete(dir: &Path, p: &Plan) -> Result<bool> {
    if !present(&dir.join("complete.json"))? {
        return Ok(false);
    }
    let actual: Completion = read_small(dir, "complete.json")?;
    ensure!(
        actual == completion(p)?,
        "metadata batch completion receipt differs"
    );
    Ok(true)
}
fn publish_plan(root: &Path, dir: &Path, plan: &Plan) -> Result<()> {
    let receipts = dir.parent().context("missing receipt parent")?;
    let stage = Stage::new(root)?;
    write_json_new(&stage.path.join("plan.json"), plan)?;
    sync_dir(&stage.path)?;
    ensure!(!present(dir)?, "metadata batch receipt already exists");
    fs::rename(&stage.path, dir)?;
    sync_dir(receipts)?;
    sync_dir(&root.join("staging"))?;
    Ok(())
}
fn publish_completion(dir: &Path, p: &Plan) -> Result<()> {
    if is_complete(dir, p)? {
        return Ok(());
    }
    let temp = dir.join(format!(".complete-{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        write_json_new(&temp, &completion(p)?)?;
        ensure!(
            !present(&dir.join("complete.json"))?,
            "metadata completion already exists"
        );
        fs::rename(&temp, dir.join("complete.json"))?;
        sync_dir(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
fn verify_entry(root: &Path, e: &MetadataBatchEntry) -> Result<bool> {
    let unit = root.join("units").join(&e.unit_id);
    if !present(&unit)? {
        return Ok(false);
    }
    // Explicit retry/status is not a hot new import path. Invalidate
    // any packed stat-identity cache before historical proof so same-size
    // or preserved-mtime file modification cannot reuse cached frames.
    checked_dir(&unit)?;
    if unit_pack::is_packed(&unit) {
        unit_pack::verify_fresh(&unit)?;
    }
    ensure!(
        read_header(&unit)?.id == e.unit_id,
        "metadata retry unit header mismatch"
    );
    // Compare exact *historical* revision one, not the current head: later
    // edits or tombstones are still the same published unit and are not
    // overwritten, resurrected, or replayed.
    let raw = read_unit_bytes(&unit, &revision_path(1), MAX_JSON_BYTES)?;
    ensure!(
        hex_digest(&raw) == e.initial_manifest_sha256,
        "metadata retry initial manifest differs"
    );
    let m: UnitManifest = serde_json::from_slice(&raw)?;
    ensure!(
        m.id == e.unit_id && m.revision == 1,
        "metadata retry initial identity differs"
    );
    validate_manifest(&m)?;
    Ok(true)
}
fn stage_manifest(root: &Path, m: &UnitManifest, raw: Vec<u8>) -> Result<Stage> {
    let stage = Stage::new(root)?;
    unit_pack::initialize_metadata_first(&stage.path, m, raw)?;
    // No empty resource directories are needed for metadata-only revision
    // one. initialize_metadata_first synced both files and stage directory.
    // Later resource writes durably create each ancestor on demand.
    Ok(stage)
}
fn receipt(plan: &Plan, complete: bool) -> MetadataBatchReceipt {
    MetadataBatchReceipt {
        operation_id: plan.operation_id.clone(),
        origin: plan.origin.clone(),
        entries: plan.entries.clone(),
        complete,
    }
}
impl Library {
    /// Inspect a known local operation. Each state is verified from the
    /// actual historical initial manifest; a completion receipt is only
    /// a prior acknowledgement, not a replacement for authority.
    pub fn inspect_metadata_batch(&self, operation_id: &str) -> Result<MetadataBatchStatus> {
        let dir = operation_dir(&self.root, operation_id, false)?;
        let p = load_plan(&dir, operation_id)?;
        let complete = is_complete(&dir, &p)?;
        let states = p
            .entries
            .iter()
            .map(|e| match verify_entry(&self.root, e) {
                Ok(true) => MetadataBatchEntryState::Published,
                Ok(false) if !complete => MetadataBatchEntryState::Unpublished,
                Ok(false) | Err(_) => MetadataBatchEntryState::Conflict,
            })
            .collect();
        Ok(MetadataBatchStatus {
            receipt: receipt(&p, complete),
            states,
        })
    }
    /// Explicit bounded new-unit operation. Failure may leave a durable
    /// subset of independent units; retry only with the identical input
    /// and operation ID. No multi-unit atomicity or rollback of authority.
    pub fn ingest_metadata_batch(
        &mut self,
        operation_id: &str,
        records: &[MetadataBatchRecord],
    ) -> Result<MetadataBatchReceipt> {
        self.ingest_metadata_batch_inner(operation_id, records, None, |_| Ok(()))
    }
    pub fn ingest_metadata_batch_with_origin(
        &mut self,
        operation_id: &str,
        records: &[MetadataBatchRecord],
        origin: &MetadataBatchOrigin,
    ) -> Result<MetadataBatchReceipt> {
        self.ingest_metadata_batch_inner(operation_id, records, Some(origin), |_| Ok(()))
    }
    /// Explicit single-unit recovery of an existing, reviewed unpublished
    /// metadata plan. Return proof that this call actually renamed a staged
    /// authority; verifying preexisting history is not a new publication.
    pub fn resume_reviewed_metadata_batch(
        &mut self,operation_id:&str,record:&MetadataBatchRecord,origin:&MetadataBatchOrigin,
        check:&dyn Fn()->Result<()>,
    )->Result<(MetadataBatchReceipt,bool)>{
        let records=std::slice::from_ref(record);
        let (p,_)=planned(operation_id,records,Some(origin))?;
        let dir=operation_dir(&self.root,operation_id,false)?;
        ensure!(present(&dir)?&&load_plan(&dir,operation_id)?==p&&!is_complete(&dir,&p)?,"Reviewed pending metadata plan changed");
        ensure!(p.entries.len()==1&&!verify_entry(&self.root,&p.entries[0])?,"Existing metadata authority must be reconciled, not republished");
        let target=self.root.join("units").join(&p.entries[0].unit_id);
        check()?;
        let mut published=false;
        let receipt=self.ingest_metadata_batch_inner(operation_id,records,Some(origin),|phase|{
            check()?;
            if phase=="dirty_intent"{ensure!(!present(&target)?,"Metadata authority appeared before recovery publication");}
            if phase=="rename_1"{published=true;}
            Ok(())
        })?;
        Ok((receipt,published))
    }
    /// Reconcile a previously published initial authority and completion
    /// marker without staging, renaming or recreating any unit. A disappeared
    /// or changed historical manifest fails closed even if the plan exists.
    pub fn reconcile_published_metadata_batch(
        &mut self,operation_id:&str,record:&MetadataBatchRecord,origin:&MetadataBatchOrigin,
        check:&dyn Fn()->Result<()>,
    )->Result<MetadataBatchReceipt>{
        let (p,_)=planned(operation_id,std::slice::from_ref(record),Some(origin))?;
        let dir=operation_dir(&self.root,operation_id,false)?;
        ensure!(present(&dir)?&&load_plan(&dir,operation_id)?==p&&p.entries.len()==1,"Reviewed metadata reconcile plan changed");
        ensure!(verify_entry(&self.root,&p.entries[0])?,"Published metadata authority missing");
        check()?;
        self.open_index_refresh(false)?;
        ensure!(verify_entry(&self.root,&p.entries[0])?,"Published metadata authority changed");
        index::verify_retried_metadata_projection(&self.db,&self.root,&p.entries[0].unit_id)?;
        check()?;
        ensure!(load_plan(&dir,operation_id)?==p&&verify_entry(&self.root,&p.entries[0])?,"Reviewed metadata authority changed before acknowledgement");
        publish_completion(&dir,&p)?;
        Ok(receipt(&p,true))
    }
    fn ingest_metadata_batch_inner(
        &mut self,
        operation_id: &str,
        records: &[MetadataBatchRecord],
        origin: Option<&MetadataBatchOrigin>,
        mut checkpoint: impl FnMut(&str) -> Result<()>,
    ) -> Result<MetadataBatchReceipt> {
        let total_start = std::time::Instant::now();
        let mut profile = MetadataBatchProfile {
            items: records.len(),
            ..Default::default()
        };
        let (p, manifests) = planned(operation_id, records, origin)?;
        let dir = operation_dir(&self.root, operation_id, true)?;
        let had_plan = present(&dir)?;
        if had_plan {
            ensure!(
                load_plan(&dir, operation_id)? == p,
                "metadata batch retry input or mapping differs"
            );
        } else {
            // No receipt means no authority to adopt a preexisting ID,
            // even if exact content happens to be identical.
            for e in &p.entries {
                ensure!(
                    !present(&self.root.join("units").join(&e.unit_id))?,
                    "metadata batch identity already exists without matching receipt"
                );
            }
        }
        let done = if had_plan {
            is_complete(&dir, &p)?
        } else {
            false
        };
        // A retained plan may follow an interrupted rename or clean
        // SQLite commit without a marker. Reconcile before recognizing
        // already-published units; never complete a failed projection.
        if had_plan {
            self.open_index_refresh(false)?;
        }
        profile.planning_micros = micros(total_start);
        let stage_start = std::time::Instant::now();
        let mut staged = Vec::new();
        for (e, (m, raw)) in p.entries.iter().zip(manifests) {
            if had_plan && verify_entry(&self.root, e)? {
                index::verify_retried_metadata_projection(&self.db, &self.root, &e.unit_id)?;
                continue;
            }
            ensure!(
                !done,
                "completed metadata batch unit missing; recover authority instead of recreating"
            );
            let stage = stage_manifest(&self.root, &m, raw)?;
            staged.push((e, stage));
        }
        profile.staging_micros = micros(stage_start);
        profile.newly_published = staged.len();
        let receipt_start = std::time::Instant::now();
        if !had_plan {
            publish_plan(&self.root, &dir, &p)?;
        }
        profile.plan_receipt_micros = micros(receipt_start);
        if staged.is_empty() {
            // A previous crash could have published everything but not
            // committed the derived projection/marker.
            let completion_start = std::time::Instant::now();
            publish_completion(&dir, &p)?;
            profile.completion_receipt_micros = micros(completion_start);
            profile.total_micros = micros(total_start);
            emit_profile(&profile);
            return Ok(receipt(&p, true));
        }
        let intent_start = std::time::Instant::now();
        sync_dir(&self.root.join("staging"))?;
        self.begin_mutation()?;
        profile.dirty_intent_micros = micros(intent_start);
        checkpoint("dirty_intent")?;
        let rename_start = std::time::Instant::now();
        // Stage files and directories are already durable. Hold the same
        // exclusive writer lock as all other native publication paths.
        for (i, (e, stage)) in staged.iter().enumerate() {
            let target = self.root.join("units").join(&e.unit_id);
            ensure!(
                !present(&target)?,
                "metadata batch target exists; refusing overwrite"
            );
            fs::rename(&stage.path, &target)?;
            checkpoint(&format!("rename_{}", i + 1))?;
        }
        sync_dir(&self.root.join("units"))?;
        sync_dir(&self.root.join("staging"))?;
        profile.rename_and_sync_micros = micros(rename_start);
        checkpoint("directory_sync")?;
        let expected = staged
            .iter()
            .map(|(e, _)| (e.unit_id.clone(), e.initial_manifest_sha256.clone()))
            .collect::<Vec<_>>();
        self.warnings = index::project_new_metadata_batch(
            &self.db,
            &self.root,
            &expected,
            &mut checkpoint,
            &mut profile,
        )?;
        let completion_start = std::time::Instant::now();
        publish_completion(&dir, &p)?;
        profile.completion_receipt_micros = micros(completion_start);
        profile.total_micros = micros(total_start);
        emit_profile(&profile);
        Ok(receipt(&p, true))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn explicit_recovery_distinguishes_unpublished_and_already_published_authority()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("library");
        let mut lib=Library::open(&root)?;
        let record=MetadataBatchRecord{title:"Reviewed recovery fixture".into(),metadata:Metadata::default()};
        let origin=MetadataBatchOrigin{source_sha256:"a".repeat(64),start_ordinal:0};
        let op=new_metadata_batch_operation_id();
        // A real native checkpoint fails after durable intent but before any
        // publication. Recovery may then publish this exact pending plan.
        ensure!(lib.ingest_metadata_batch_inner(&op,std::slice::from_ref(&record),Some(&origin),|phase|{
            if phase=="dirty_intent"{bail!("fixture interrupted before rename")}Ok(())
        }).is_err(),"fixture should interrupt");
        let pending=lib.inspect_metadata_batch(&op)?;
        ensure!(pending.states==[MetadataBatchEntryState::Unpublished]&&!pending.receipt.complete,"missing pending state");
        ensure!(lib.resume_reviewed_metadata_batch(&op,&record,&origin,&||Err(anyhow!("owner canceled"))).is_err());
        ensure!(lib.inspect_metadata_batch(&op)?.states==[MetadataBatchEntryState::Unpublished]);
        let (receipt,published)=lib.resume_reviewed_metadata_batch(&op,&record,&origin,&||Ok(()))?;
        ensure!(published&&receipt.complete&&receipt.entries==pending.receipt.entries,"pending recovery did not publish exact identity");
        ensure!(lib.resume_reviewed_metadata_batch(&op,&record,&origin,&||Ok(())).is_err(),"completed plan replay must fail");
        let second=new_metadata_batch_operation_id();
        ensure!(lib.ingest_metadata_batch_inner(&second,std::slice::from_ref(&record),Some(&origin),|phase|{
            if phase=="rename_1"{bail!("fixture interrupted after native rename")}Ok(())
        }).is_err());
        let published=lib.inspect_metadata_batch(&second)?;
        ensure!(published.states==[MetadataBatchEntryState::Published]&&!published.receipt.complete);
        let unit=published.receipt.entries[0].unit_id.clone();
        let before=lib.load_revision(&unit,1)?;
        ensure!(lib.resume_reviewed_metadata_batch(&second,&record,&origin,&||Ok(())).is_err(),"published authority must not restart creation");
        let repaired=lib.reconcile_published_metadata_batch(&second,&record,&origin,&||Ok(()))?;
        ensure!(repaired.complete&&lib.load_revision(&unit,1)?==before,"reconcile changed existing authority");
        ensure!(lib.list()?.len()==2);
        // Deliberate isolated storage damage: previously published authority
        // disappears before reconciliation. Do not reconstruct the lost unit.
        let third=new_metadata_batch_operation_id();
        ensure!(lib.ingest_metadata_batch_inner(&third,std::slice::from_ref(&record),Some(&origin),|phase|{
            if phase=="rename_1"{bail!("fixture interrupted after native rename")}Ok(())
        }).is_err());
        let observed=lib.inspect_metadata_batch(&third)?;
        ensure!(observed.states==[MetadataBatchEntryState::Published]);
        let path=root.join("units").join(&observed.receipt.entries[0].unit_id);
        fs::rename(&path,td.path().join("isolated-authority"))?;
        ensure!(lib.reconcile_published_metadata_batch(&third,&record,&origin,&||Ok(())).is_err());
        ensure!(!present(&path)?,"reconciliation recreated missing authority");
        Ok(())
    }

    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    fn sample() -> Vec<MetadataBatchRecord> {
        (0..4)
            .map(|i| MetadataBatchRecord {
                title: format!("Batch witness 研究 {i}"),
                metadata: Metadata {
                    collections: vec!["batch exact membership".into()],
                    tags: vec![format!("tag-{i}")],
                    ..Default::default()
                },
            })
            .collect()
    }
    #[test]
    fn metadata_batch_crash_child() -> Result<()> {
        let Ok(root) = std::env::var("LIT_TEST_METADATA_BATCH_ROOT") else {
            return Ok(());
        };
        let op = std::env::var("LIT_TEST_METADATA_BATCH_OPERATION")?;
        let stop = std::env::var("LIT_TEST_METADATA_BATCH_CHECKPOINT")?;
        let ready = std::env::var("LIT_TEST_METADATA_BATCH_READY")?;
        let mut lib = Library::open(root)?;
        lib.ingest_metadata_batch_inner(&op, &sample(), None, |name| {
            if name == stop {
                let mut file = create_new(Path::new(&ready))?;
                file.write_all(name.as_bytes())?;
                file.sync_all()?;
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            Ok(())
        })?;
        bail!("checkpoint not reached")
    }
    #[test]
    fn real_process_kill_metadata_batch_retry_exact_independent_rebuild() -> Result<()> {
        let td = tempfile::tempdir()?;
        for (phase, n) in [
            ("dirty_intent", 0),
            ("rename_2", 2),
            ("directory_sync", 4),
            ("sqlite_commit", 4),
            ("index_marker", 4),
        ] {
            let root = td.path().join(phase);
            let op = new_metadata_batch_operation_id();
            let ready = td.path().join(format!("ready-{phase}"));
            let mut child = Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "metadata_ingest::tests::metadata_batch_crash_child",
                    "--nocapture",
                ])
                .env("LIT_TEST_METADATA_BATCH_ROOT", &root)
                .env("LIT_TEST_METADATA_BATCH_OPERATION", &op)
                .env("LIT_TEST_METADATA_BATCH_CHECKPOINT", phase)
                .env("LIT_TEST_METADATA_BATCH_READY", &ready)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let start = Instant::now();
            while !ready.exists() {
                if let Some(status) = child.try_wait()? {
                    bail!("metadata crash child exited before {phase}: {status}");
                }
                if start.elapsed() > Duration::from_secs(15) {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("metadata crash child checkpoint timeout {phase}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            // During a dirty publication even a prepared exact remote
            // witness cannot be released. This is the real reader gate.
            let witness = if n > 0 {
                let id = assigned_id(&op, 0)?;
                let reader = LibraryReader::open(&root)?;
                reader.load_many_exact(&[(id, 1)], None, None).is_ok()
            } else {
                false
            };
            child.kill()?;
            child.wait()?;
            assert_eq!(
                witness,
                phase == "index_marker",
                "remote scope gate {phase}"
            );
            let mut lib = Library::open(&root)?;
            let before = lib.inspect_metadata_batch(&op)?;
            assert!(!before.receipt.complete);
            assert_eq!(
                before
                    .states
                    .iter()
                    .filter(|s| **s == MetadataBatchEntryState::Published)
                    .count(),
                n
            );
            assert_eq!(
                before
                    .states
                    .iter()
                    .filter(|s| **s == MetadataBatchEntryState::Unpublished)
                    .count(),
                4 - n
            );
            if n > 0 {
                let id = &before.receipt.entries[0].unit_id;
                if phase == "rename_2" {
                    lib.delete(id)?;
                } else {
                    lib.add_note(id, "user edit before retry")?;
                }
            }
            let actual = lib.ingest_metadata_batch(&op, &sample())?;
            assert!(actual.complete);
            assert_eq!(actual.entries, before.receipt.entries);
            assert_eq!(lib.ingest_metadata_batch(&op, &sample())?, actual);
            let mut changed = sample();
            changed[1].title.push_str(" changed");
            assert!(lib.ingest_metadata_batch(&op, &changed).is_err());
            let ids = lib.list_unit_ids()?;
            assert_eq!(ids.len(), 4);
            for (i, e) in actual.entries.iter().enumerate() {
                let m = lib.load_revision(&e.unit_id, 1)?;
                assert_eq!(m.title, sample()[i].title);
                assert_eq!(m.metadata, sample()[i].metadata);
                lib.verify_unit(&e.unit_id)?;
            }
            if n > 0 {
                let current = lib.load(&actual.entries[0].unit_id)?;
                assert_eq!(current.revision, 2);
                assert_eq!(current.deleted, phase == "rename_2");
            }
            assert_eq!(
                lib.search("Batch witness")?.len(),
                if phase == "rename_2" { 3 } else { 4 }
            );
            lib.verify_index()?;
            let recovered = td.path().join(format!("recovered-{phase}"));
            let mut independent = Library::open(&recovered)?;
            for e in &actual.entries {
                let archive = td.path().join(format!("{phase}-{}.lit", e.ordinal));
                lib.export_lit(&e.unit_id, &archive)?;
                independent.import_lit(&archive)?;
                assert_eq!(independent.load(&e.unit_id)?, lib.load(&e.unit_id)?);
            }
            assert!(!recovered.join(RECEIPTS_DIR).exists());
            independent.verify_index()?;
            assert_eq!(independent.list_unit_ids()?.len(), 4);
            assert_eq!(
                independent.search("Batch witness")?.len(),
                if phase == "rename_2" { 3 } else { 4 }
            );
        }
        Ok(())
    }
    #[test]
    fn batch_refuses_collision_missing_completed_unit_and_changed_origin() -> Result<()> {
        let td = tempfile::tempdir()?;
        let mut lib = Library::open(td.path())?;
        let op = new_metadata_batch_operation_id();
        let rec = sample();
        let collision = assigned_id(&op, 0)?;
        lib.create_with_metadata_and_id(&rec[0].title, rec[0].metadata.clone(), &collision)?;
        assert!(lib.ingest_metadata_batch(&op, &rec).is_err());
        assert_eq!(lib.list()?.len(), 1);
        let op = new_metadata_batch_operation_id();
        let origin = MetadataBatchOrigin {
            source_sha256: "a".repeat(64),
            start_ordinal: 42,
        };
        let actual = lib.ingest_metadata_batch_with_origin(&op, &rec, &origin)?;
        assert_eq!(actual.origin.as_ref(), Some(&origin));
        assert!(lib
            .ingest_metadata_batch_with_origin(
                &op,
                &rec,
                &MetadataBatchOrigin {
                    source_sha256: "b".repeat(64),
                    start_ordinal: 42
                }
            )
            .is_err());
        assert!(lib.ingest_metadata_batch(&op, &rec).is_err());
        // Warm the packed view and then alter actual committed bytes
        // without changing file length or mtime; retry/status must not
        // accept stale cached manifest frames.
        let pack = lib
            .unit_path(&actual.entries[0].unit_id)?
            .join(UNIT_META_FILE);
        let raw = fs::read(&pack)?;
        let modified = fs::metadata(&pack)?.modified()?;
        let mut altered = raw.clone();
        let middle = altered.len() / 2;
        altered[middle] ^= 0x55;
        fs::write(&pack, &altered)?;
        File::options()
            .write(true)
            .open(&pack)?
            .set_times(fs::FileTimes::new().set_modified(modified))?;
        assert_eq!(
            lib.inspect_metadata_batch(&op)?.states[0],
            MetadataBatchEntryState::Conflict
        );
        assert!(lib
            .ingest_metadata_batch_with_origin(&op, &rec, &origin)
            .is_err());
        fs::write(&pack, &raw)?;
        assert_eq!(
            lib.inspect_metadata_batch(&op)?.states[0],
            MetadataBatchEntryState::Published
        );
        // Simulate out-of-band loss *after* completion, never recreate
        // missing native authority automatically from import provenance.
        let target = lib.unit_path(&actual.entries[0].unit_id)?;
        fs::remove_dir_all(target)?;
        assert!(lib
            .ingest_metadata_batch_with_origin(&op, &rec, &origin)
            .is_err());
        let inspected = lib.inspect_metadata_batch(&op)?;
        assert!(inspected.receipt.complete);
        assert_eq!(inspected.states[0], MetadataBatchEntryState::Conflict);
        Ok(())
    }
}

#[cfg(test)]
mod first_stage_tests {
    use super::*;
    #[test]
    fn first_stage_exact_physical_bytes_and_later_revision() -> Result<()> {
        let td = tempfile::tempdir()?;
        let mut old = Library::open(td.path().join("old"))?;
        let mut new = Library::open(td.path().join("new"))?;
        let op = new_metadata_batch_operation_id();
        let r = MetadataBatchRecord {
            title: "研究 first frame".into(),
            metadata: Metadata {
                collections: vec!["case".into(), "Case".into()],
                abstract_text: Some("Unicode αβγ".repeat(100)),
                ..Default::default()
            },
        };
        let id = assigned_id(&op, 0)?;
        old.create_with_metadata_and_id(&r.title, r.metadata.clone(), &id)?;
        new.ingest_metadata_batch(&op, &[r])?;
        for name in [UNIT_META_FILE, UNIT_HEAD_FILE] {
            assert_eq!(
                fs::read(old.unit_path(&id)?.join(name))?,
                fs::read(new.unit_path(&id)?.join(name))?
            );
        }
        old.add_note(&id, "same later note")?;
        new.add_note(&id, "later note")?;
        new.verify_unit(&id)?;
        new.verify_index()?;
        let a = td.path().join("unit.lit");
        new.export_lit(&id, &a)?;
        let mut restored = Library::open(td.path().join("restore"))?;
        restored.import_lit(&a)?;
        assert_eq!(new.load(&id)?, restored.load(&id)?);
        restored.verify_index()?;
        Ok(())
    }
}
