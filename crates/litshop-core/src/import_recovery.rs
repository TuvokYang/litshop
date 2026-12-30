//! Device-local initial-import verification intent. Ordinary .lit authorities
//! and metadata indexes never depend on these receipts; only an interrupted
//! local publication is fenced until its exact independently checked bytes
//! are established. A failed/ambiguous receipt is not a trusted source unit.
use super::*;

const JOURNAL: &str = "import-verification";
const ACTIVE: &str = "pending.json";
const QUARANTINED: &str = "quarantined.json";
const UNPUBLISHED: &str = "unpublished.json";
const QUARANTINE_UNIT: &str = "quarantined-unit";
const STAGE_MARKER: &str = "import-identity.json";
const MAX_RECEIPT: u64 = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExpectedAuthority {
    unit_id: String,
    revision: u64,
    manifest_sha256: String,
    logical_sha256: String,
    physical_sha256: String,
    pack_meta: PackIdentity,
    pack_head: PackIdentity,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PackIdentity {
    relative_path:String,
    sha256:String,
    size:u64,
}
impl From<&StoredFile> for PackIdentity{
    fn from(file:&StoredFile)->Self{
        Self{relative_path:file.relative_path.clone(),sha256:file.sha256.clone(),size:file.size}
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    format: u32,
    stage_name: String,
    nonce: String,
    expected: ExpectedAuthority,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StageMarker {
    format: u32,
    unit_id: String,
    nonce: String,
}

/// Read-only owner review of the actual currently present valid authority.
/// The exact combined logical+physical digest is required again to explicitly
/// accept it instead of trusting any damaged or ambiguous local receipt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all="snake_case")]
pub enum ImportRecoveryReceiptKind { Pending, Quarantined }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportRecoveryReview {
    pub unit_id:String,
    pub revision:u64,
    pub inventory_sha256:String,
    pub logical_sha256:String,
    pub physical_sha256:String,
    pub receipt_kind:ImportRecoveryReceiptKind,
    pub receipt_sha256:String,
}

/// Owner-facing, bounded device-local diagnostics. Only canonical UUIDs and
/// fixed status/availability fields are exposed; never raw receipt fields,
/// untrusted stage locators, source paths, credentials, or file contents.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all="snake_case")]
pub enum ImportRecoveryState { Unsafe, Malformed, Pending, Quarantined, Unpublished, Resolved }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportRecoveryItem {
    pub unit_id:String,
    pub state:ImportRecoveryState,
    pub current_present:bool,
    pub current_safe:bool,
    pub quarantine_present:bool,
    pub can_review_current:bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImportRecoverySummary {
    pub items:Vec<ImportRecoveryItem>,
    pub scanned:usize,
    pub unrecognized:usize,
    pub truncated:bool,
    pub unsafe_journal:bool,
}


#[derive(Debug, Default)]
pub(crate) struct RecoveryReport {
    pub affected: Vec<String>,
    pub warnings: Vec<String>,
}

fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind()==io::ErrorKind::NotFound => Ok(false),
        Err(e)=>Err(e.into()),
    }
}

fn safe_digest(value:&str)->bool {
    value.len()==64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl ExpectedAuthority {
    fn validate(&self) -> Result<()> {
        validate_id(&self.unit_id)?;
        ensure!(self.revision>0 && safe_digest(&self.manifest_sha256)
            && safe_digest(&self.logical_sha256) && safe_digest(&self.physical_sha256),
            "invalid import verification authority");
        for (stored,name) in [(&self.pack_meta,unit_pack::UNIT_META_FILE),(&self.pack_head,unit_pack::UNIT_HEAD_FILE)] {
            ensure!(stored.relative_path==name && stored.size>0 && stored.size<=MAX_PACKAGE_BYTES
                && safe_digest(&stored.sha256), "invalid import verification pack identity");
        }
        Ok(())
    }
}

impl Receipt {
    fn validate(&self,id:&str)->Result<()> {
        self.expected.validate()?;
        validate_id(&self.nonce)?;
        ensure!(self.format==1 && self.expected.unit_id==id,
            "import verification receipt identity/format mismatch");
        ensure!(self.stage_name.starts_with("import-") && self.stage_name.len()<=128
            && self.stage_name.len()>7 && self.stage_name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'),
            "invalid private import stage locator");
        Ok(())
    }
    fn stage_marker(&self)->StageMarker {
        StageMarker{format:1,unit_id:self.expected.unit_id.clone(),nonce:self.nonce.clone()}
    }
}

fn read_bounded<T:serde::de::DeserializeOwned>(dir:&Path,name:&str)->Result<T>{
    let path=checked_file(dir,name)?;
    let file=File::open(path)?;
    ensure!(file.metadata()?.len()<=MAX_RECEIPT,"oversized import verification receipt");
    let mut bytes=Vec::new();
    file.take(MAX_RECEIPT+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_RECEIPT,"oversized import verification receipt");
    Ok(serde_json::from_slice(&bytes)?)
}

/// Atomic no-clobber transition on supported native platforms. A failed
/// transition leaves the original source/intent untouched for recovery.
#[cfg(target_os="linux")]
fn move_no_clobber(source:&Path,target:&Path)->Result<()>{
    use std::os::unix::ffi::OsStrExt;
    let source=std::ffi::CString::new(source.as_os_str().as_bytes())?;
    let target=std::ffi::CString::new(target.as_os_str().as_bytes())?;
    // SAFETY: both C strings are owned and valid for this call. NOREPLACE
    // leaves an existing target untouched.
    let rc=unsafe{libc::renameat2(libc::AT_FDCWD,source.as_ptr(),libc::AT_FDCWD,
        target.as_ptr(),libc::RENAME_NOREPLACE)};
    if rc==0{Ok(())}else{Err(io::Error::last_os_error().into())}
}
#[cfg(windows)]
fn move_no_clobber(source:&Path,target:&Path)->Result<()>{
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_WRITE_THROUGH};
    let source:Vec<u16>=source.as_os_str().encode_wide().chain([0]).collect();
    let target:Vec<u16>=target.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL-terminated input remains valid for the call. Deliberately
    // omit REPLACE_EXISTING; WRITE_THROUGH requests durable move completion.
    let rc=unsafe{MoveFileExW(source.as_ptr(),target.as_ptr(),MOVEFILE_WRITE_THROUGH)};
    if rc!=0{Ok(())}else{Err(io::Error::last_os_error().into())}
}
#[cfg(not(any(target_os="linux",windows)))]
fn move_no_clobber(source:&Path,target:&Path)->Result<()>{
    let metadata=fs::symlink_metadata(source)?;
    reject_reparse(&metadata)?;
    ensure!(metadata.is_file(),"atomic directory quarantine unsupported on this platform");
    // A hard link creates the archive name without replacing an existing one.
    // A duplicate after interruption is reconciled only after exact checks.
    fs::hard_link(source,target)?;
    sync_dir(target.parent().context("archive parent missing")?)?;
    fs::remove_file(source)?;
    sync_dir(source.parent().context("intent parent missing")?)
}

fn receipt_raw(path:&Path)->Result<Vec<u8>>{
    let before=index::stat_identity(path,false)?;
    let file=File::open(path)?;
    ensure!(file.metadata()?.len()<=MAX_RECEIPT,"oversized import verification receipt");
    let mut bytes=Vec::new();
    file.take(MAX_RECEIPT+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_RECEIPT && index::stat_identity(path,false)?==before,
        "import verification receipt changed during read");
    Ok(bytes)
}

/// A duplicate exact archive after an interrupted no-clobber file transition
/// is safe to finish only after the caller has revalidated the classification.
fn archive_raw(txn:&Path,source:&str,name:&str)->Result<()>{
    let active=checked_file(txn,source)?;
    let target=txn.join(name);
    if present(&target)?{
        let target=checked_file(txn,name)?;
        ensure!(receipt_raw(&active)?==receipt_raw(&target)?,
            "import verification archive collision; preserve both receipts");
        fs::remove_file(&active)?;
    }else{
        move_no_clobber(&active,&target)?;
    }
    sync_dir(txn)
}

fn journal_path(root:&Path)->PathBuf {root.join("recovery").join(JOURNAL)}
fn txn_path(root:&Path,id:&str)->PathBuf{journal_path(root).join(id)}

fn create_private_dir(path:&Path)->Result<()> {
    let mut builder=fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    checked_dir(path)?;
    sync_dir(path.parent().context("journal directory has no parent")?)
}

fn existing_journal(root:&Path)->Result<Option<PathBuf>>{
    let recovery=root.join("recovery");
    let journal=recovery.join(JOURNAL);
    if !present(&journal)?{return Ok(None);}
    checked_dir(&recovery)?;
    checked_dir(&journal)?;
    Ok(Some(journal))
}

fn ensure_journal(root:&Path)->Result<PathBuf>{
    let recovery=root.join("recovery");
    if !present(&recovery)?{create_private_dir(&recovery)?;}
    checked_dir(&recovery)?;
    let journal=recovery.join(JOURNAL);
    if !present(&journal)?{create_private_dir(&journal)?;}
    checked_dir(&journal)?;
    Ok(journal)
}

/// Compute the physical inventory from the already fully verified logical
/// files. Pack prefixes are hashed; actual physical paths and sizes must
/// match exactly, including no hidden extra files or uncommitted pack tail.
/// This adds no extra scan of ordinary payload SHA bytes.
pub(crate) fn expected_authority(
    unit:&Path, latest:&UnitManifest, logical:&BTreeMap<String,StoredFile>,
)->Result<(ExpectedAuthority,BTreeMap<String,StoredFile>)>{
    ensure!(unit_pack::is_packed(unit),"private import requires packed authority");
    let physical=unit_pack::physical_inventory(unit,logical,true)?;
    require_physical_closure(unit,&physical,true)?;
    let result=ExpectedAuthority{
        unit_id:latest.id.clone(),revision:latest.revision,
        manifest_sha256:logical.get(&revision_path(latest.revision)).context("missing import head")?.sha256.clone(),
        logical_sha256:unit_inventory_digest(&logical.values().cloned().collect::<Vec<_>>())?,
        physical_sha256:unit_pack::unit_pack_inventory_digest(&physical.values().cloned().collect::<Vec<_>>())?,
        pack_meta:physical.get(unit_pack::UNIT_META_FILE).context("missing import metadata pack")?.into(),
        pack_head:physical.get(unit_pack::UNIT_HEAD_FILE).context("missing import head pack")?.into(),
    };
    result.validate()?;
    Ok((result,physical))
}

fn require_physical_closure(unit:&Path,physical:&BTreeMap<String,StoredFile>,strict_empty_roots:bool)->Result<()> {
    // Bound the traversal and avoid following symlinks/reparse points.
    let mut stack=vec![unit.to_path_buf()];
    let mut actual=BTreeSet::new();
    let mut directories=BTreeSet::from([String::new()]);
    let mut expected_dirs=BTreeSet::from([String::new()]);
    for rel in physical.keys() {
        validate_relative(rel)?;
        let mut prefix=String::new();
        let mut components=rel.split('/').peekable();
        while let Some(component)=components.next(){
            if components.peek().is_none(){break;}
            if !prefix.is_empty(){prefix.push('/');}
            prefix.push_str(component);
            expected_dirs.insert(prefix.clone());
        }
    }
    while let Some(dir)=stack.pop(){
        checked_dir(&dir)?;
        for entry in fs::read_dir(&dir)?{
            let entry=entry?;
            let path=entry.path();
            let relative=path.strip_prefix(unit)?.components().map(|c|
                c.as_os_str().to_str().context("private import physical path is not UTF-8"))
                .collect::<Result<Vec<_>>>()?.join("/");
            validate_relative(&relative)?;
            let metadata=fs::symlink_metadata(&path)?;
            reject_reparse(&metadata)?;
            if metadata.is_dir(){
                ensure!(!strict_empty_roots || expected_dirs.contains(&relative)
                    || matches!(relative.as_str(),"attachments"|"notes"|"annotations"|"changes"),
                    "unexpected directory in private import authority");
                ensure!(directories.insert(relative),"duplicate import directory");
                stack.push(path);
            }else{
                ensure!(metadata.is_file() && !metadata.file_type().is_symlink(),
                    "unexpected file type in private import authority");
                let file=physical.get(&relative).context("unexpected file in private import authority")?;
                ensure!(metadata.len()==file.size,"physical import authority size differs");
                ensure!(actual.insert(relative),"duplicate physical import path");
            }
            ensure!(directories.len().saturating_add(actual.len())<=MAX_PACKAGE_ENTRIES,
                "private import physical inventory exceeds limit");
        }
    }
    ensure!(actual==physical.keys().cloned().collect::<BTreeSet<_>>()
        && expected_dirs.iter().all(|rel|directories.contains(rel)),
        "private import physical inventory differs");
    Ok(())
}

pub(crate) fn create_stage_marker(stage:&Path,id:&str)->Result<String>{
    validate_id(id)?;
    checked_dir(stage)?;
    let nonce=Uuid::new_v4().to_string();
    let marker=StageMarker{format:1,unit_id:id.to_owned(),nonce:nonce.clone()};
    write_json_new(&stage.join(STAGE_MARKER),&marker)?;
    sync_dir(stage)?;
    Ok(nonce)
}

pub(crate) fn begin(
    root:&Path,stage:&Path,nonce:&str,expected:&ExpectedAuthority
)->Result<Receipt>{
    let id=&expected.unit_id;
    validate_id(id)?;
    let stage_name=stage.file_name().and_then(|x|x.to_str()).context("invalid stage name")?.to_owned();
    ensure!(stage.parent()==Some(root.join("staging").as_path()),"private import stage root differs");
    checked_dir(&root.join("staging"))?;
    checked_dir(stage)?;
    let receipt=Receipt{format:1,stage_name,nonce:nonce.to_owned(),expected:expected.clone()};
    receipt.validate(id)?;
    ensure!(read_bounded::<StageMarker>(stage,STAGE_MARKER)?==receipt.stage_marker(),
        "private import stage marker differs");
    ensure!(!present(&root.join("units").join(id))?,"import verification destination already exists");
    let journal=ensure_journal(root)?;
    let txn=journal.join(id);
    create_private_dir(&txn)?; // never adopt an existing intent directory
    let temp=txn.join(format!(".intent-{}.tmp",Uuid::new_v4()));
    write_json_new(&temp,&receipt)?;
    ensure!(!present(&txn.join(ACTIVE))?,"import intent already exists");
    move_no_clobber(&temp,&txn.join(ACTIVE))?;
    sync_dir(&txn)?;
    Ok(receipt)
}

fn read_active(root:&Path,id:&str)->Result<Receipt>{
    validate_id(id)?;
    let journal=existing_journal(root)?.context("missing import verification journal")?;
    let txn=journal.join(id);
    checked_dir(&txn)?;
    let receipt:Receipt=read_bounded(&txn,ACTIVE)?;
    receipt.validate(id)?;
    Ok(receipt)
}

fn read_quarantine(root:&Path,id:&str)->Result<Receipt>{
    validate_id(id)?;
    let journal=existing_journal(root)?.context("missing import verification journal")?;
    let txn=journal.join(id);
    checked_dir(&txn)?;
    let receipt:Receipt=read_bounded(&txn,QUARANTINED)?;
    receipt.validate(id)?;
    Ok(receipt)
}

fn quarantine_unresolved(root:&Path,id:&str)->Result<bool>{
    validate_id(id)?;
    let txn=txn_path(root,id);
    if !present(&txn)?{return Ok(false);}
    if existing_journal(root).is_err()||checked_dir(&txn).is_err(){return Ok(true);}
    present(&txn.join(QUARANTINED))
}

/// Before an ordinary explicit verified recover-unit/import-lit reinstalls an
/// exact quarantined authority, verify its expected receipt. Never accept a
/// different version implicitly or overwrite a reappearing canonical path.
pub(crate) fn prepare_quarantine_restore(root:&Path,stage:&Path,latest:&UnitManifest,
    logical:&BTreeMap<String,StoredFile>)->Result<Option<Receipt>> {
    let id=&latest.id;
    if !active_for_id(root,id)?{return Ok(None);}
    ensure!(!pending_active_for_id(root,id)? && quarantine_unresolved(root,id)?,
        "import verification pending; use explicit reviewed recovery");
    ensure!(!present(&root.join("units").join(id))?,
        "unresolved import recovery has existing canonical bytes; repair in place or review current authority");
    let receipt=read_quarantine(root,id)?;
    let (expected,_)=expected_authority(stage,latest,logical)?;
    matches(&receipt,&expected)?;
    Ok(Some(receipt))
}

pub(crate) fn install_exact_restoration(source:&Path,target:&Path)->Result<()>{
    move_no_clobber(source,target)
}

/// The actual renamed restoration must undergo another full independent
/// destination verification before even its archived quarantine is resolved.
pub(crate) fn verify_and_resolve_restoration(root:&Path,receipt:&Receipt)->Result<()>{
    let id=&receipt.expected.unit_id;
    ensure!(read_quarantine(root,id)?==*receipt,"quarantine receipt changed");
    check_destination(root,receipt)?;
    archive_raw(&txn_path(root,id),QUARANTINED,"restored.json")
}

fn record_matches(root:&Path,receipt:&Receipt)->Result<PathBuf>{
    let id=&receipt.expected.unit_id;
    ensure!(read_active(root,id)?==*receipt,"import verification receipt changed");
    Ok(txn_path(root,id))
}

pub(crate) fn matches(receipt:&Receipt,expected:&ExpectedAuthority)->Result<()>{
    ensure!(receipt.expected==*expected,"import destination differs from intended authority");
    Ok(())
}

/// The caller must have performed the independent full destination hash and
/// exact receipt comparison immediately before this durable clearance.
pub(crate) fn clear_verified(root:&Path,receipt:&Receipt)->Result<()>{
    let txn=record_matches(root,receipt)?;
    fs::remove_file(txn.join(ACTIVE))?;
    sync_dir(&txn)?;
    // Only remove the now-empty device-local transaction directory; never
    // remove preserved bytes or foreign entries.
    if fs::read_dir(&txn)?.next().is_none(){
        fs::remove_dir(&txn)?;
        sync_dir(txn.parent().context("journal missing parent")?)?;
    }
    Ok(())
}

fn archive(root:&Path,receipt:&Receipt,name:&str)->Result<()>{
    let txn=record_matches(root,receipt)?;
    archive_raw(&txn,ACTIVE,name)
}

pub(crate) fn abandon_unpublished(root:&Path,receipt:&Receipt)->Result<()>{
    ensure!(!present(&root.join("units").join(&receipt.expected.unit_id))?,
        "cannot abandon published import authority");
    archive(root,receipt,UNPUBLISHED)
}

#[cfg(target_os="linux")]
fn owner_private(path:&Path)->bool{
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m|m.is_dir() && !m.file_type().is_symlink()
        && m.uid()==unsafe{libc::geteuid()} && m.mode() & 0o077==0)
}
#[cfg(not(target_os="linux"))]
fn owner_private(_path:&Path)->bool{false}

fn bound_newly_renamed(root:&Path,receipt:&Receipt,target:&Path)->Result<bool>{
    let journal=existing_journal(root)?.context("missing import verification journal")?;
    let txn=journal.join(&receipt.expected.unit_id);
    let stage=root.join("staging").join(&receipt.stage_name);
    // Exact pack identity plus private local stage marker and absent source
    // unit prove this is this interrupted transaction, not an arbitrary
    // same-ID unit. Unsupported ownership proof leaves the original in place.
    if !owner_private(&journal) || !owner_private(&txn) || !owner_private(&stage){return Ok(false);}
    checked_dir(&root.join("staging"))?;
    checked_dir(&stage)?;
    checked_dir(&stage.join("units"))?;
    if present(&stage.join("units").join(&receipt.expected.unit_id))?
        || read_bounded::<StageMarker>(&stage,STAGE_MARKER)?!=receipt.stage_marker(){
        return Ok(false);
    }
    checked_dir(target)?;
    for expected in [&receipt.expected.pack_meta,&receipt.expected.pack_head] {
        let path=checked_file(target,&expected.relative_path)?;
        if fs::metadata(&path)?.len()!=expected.size{return Ok(false);}
        let actual=hash_file(&path,&expected.relative_path)?;
        if PackIdentity::from(&actual)!=*expected{return Ok(false);}
    }
    Ok(true)
}

/// Isolate only an exactly bound newly renamed unit. Anything ambiguous
/// remains in the original location, guarded from ordinary indexed/read
/// access; no unknown or differently versioned unit is ever moved.
pub(crate) fn isolate_if_bound(root:&Path,receipt:&Receipt)->Result<bool>{
    let txn=record_matches(root,receipt)?;
    let id=&receipt.expected.unit_id;
    let target=root.join("units").join(id);
    let quarantine=txn.join(QUARANTINE_UNIT);
    if present(&quarantine)? || !bound_newly_renamed(root,receipt,&target).unwrap_or(false){
        return Ok(false);
    }
    checked_dir(&root.join("units"))?;
    ensure!(!present(&quarantine)?,"import quarantine already exists");
    move_no_clobber(&target,&quarantine)?;
    sync_dir(&root.join("units"))?;
    sync_dir(&txn)?;
    durability_checkpoint("import_quarantine_renamed")?;
    archive(root,receipt,QUARANTINED)?;
    Ok(true)
}

fn check_destination(root:&Path,receipt:&Receipt)->Result<()>{
    let path=root.join("units").join(&receipt.expected.unit_id);
    let (latest,logical)=verify_directory(&path)?;
    let (expected,_)=expected_authority(&path,&latest,&logical)?;
    matches(receipt,&expected)
}

fn blocked_warning(id:&str)->String{
    format!("{id}: import verification pending; preserve units/{id} and recovery/{JOURNAL}/{id}, repair exact intended bytes then rebuild index")
}
fn quarantine_warning(id:&str)->String{
    format!("{id}: unverified import preserved in recovery/{JOURNAL}/{id}/{QUARANTINE_UNIT}; repair a copy and recover the verified unit")
}
fn unpublished_warning(id:&str)->String{
    format!("{id}: unpublished import receipt retained in recovery/{JOURNAL}/{id}; this transaction published no canonical unit")
}

pub(crate) fn is_nonblocking_notice(warning:&str)->bool{
    warning=="Unrecognized import recovery entry preserved"
        || warning.split_once(':').is_some_and(|(id,_)|validate_id(id).is_ok() && warning==unpublished_warning(id))
}

fn verify_current_review(root:&Path,id:&str,receipt_kind:ImportRecoveryReceiptKind,
    receipt_sha256:String)->Result<ImportRecoveryReview>{
    let unit=root.join("units").join(id);
    let (latest,logical)=verify_directory(&unit)?;
    ensure!(latest.id==id,"current import recovery authority identity differs");
    let physical=if unit_pack::is_packed(&unit){
        unit_pack::physical_inventory(&unit,&logical,true)?
    }else{logical.clone()};
    require_physical_closure(&unit,&physical,false)?;
    let logical_sha256=unit_inventory_digest(&logical.values().cloned().collect::<Vec<_>>())?;
    let physical_sha256=if unit_pack::is_packed(&unit){
        unit_pack::unit_pack_inventory_digest(&physical.values().cloned().collect::<Vec<_>>())?
    }else{unit_inventory_digest(&physical.values().cloned().collect::<Vec<_>>())?};
    let mut digest=Sha256::new();
    digest.update(b"lit-current-import-recovery-v1\0");
    digest.update(logical_sha256.as_bytes());
    digest.update(physical_sha256.as_bytes());
    Ok(ImportRecoveryReview{unit_id:id.to_owned(),revision:latest.revision,
        inventory_sha256:hex::encode(digest.finalize()),logical_sha256,physical_sha256,
        receipt_kind,receipt_sha256})
}

fn safe_active_path(root:&Path,id:&str)->Result<PathBuf>{
    validate_id(id)?;
    let journal=existing_journal(root)?.context("no trusted local import verification journal")?;
    let txn=journal.join(id);
    checked_dir(&txn)?;
    let name=if present(&txn.join(ACTIVE))?{ACTIVE}else{QUARANTINED};
    let path=checked_file(&txn,name)?;
    ensure!(fs::metadata(&path)?.len()<=MAX_RECEIPT,
        "oversized import receipt; preserve it separately before owner repair");
    Ok(path)
}

fn reviewed_current(root:&Path,id:&str)->Result<(ImportRecoveryReview,PathBuf,Vec<u8>)>{
    let active=safe_active_path(root,id)?;
    let before=receipt_raw(&active)?;
    let kind=if active.file_name().and_then(|name|name.to_str())==Some(ACTIVE){
        ImportRecoveryReceiptKind::Pending
    }else{ImportRecoveryReceiptKind::Quarantined};
    let sha=hex::encode(Sha256::digest(&before));
    let current=verify_current_review(root,id,kind,sha)?;
    ensure!(safe_active_path(root,id)?==active && receipt_raw(&active)?==before,
        "pending import receipt changed during owner verification");
    Ok((current,active,before))
}

pub(crate) fn review_current(root:&Path,id:&str)->Result<ImportRecoveryReview>{
    Ok(reviewed_current(root,id)?.0)
}

fn commit_reviewed_current(root:&Path,current:ImportRecoveryReview,active:PathBuf,before:Vec<u8>)
    ->Result<ImportRecoveryReview>{
    ensure!(safe_active_path(root,&current.unit_id)?==active && receipt_raw(&active)?==before,
        "pending import receipt changed before owner acceptance");
    let txn=active.parent().context("missing import receipt directory")?;
    let name=active.file_name().and_then(|n|n.to_str()).context("invalid recovery receipt name")?;
    let archive=if name==ACTIVE{"owner-verified.json"}else{"owner-verified-quarantine.json"};
    archive_raw(txn,name,archive)?;
    Ok(current)
}

/// Existing explicit CLI inventory-digest review remains compatible. Current
/// authority is independently fully rehashed and raw receipt is preserved.
pub(crate) fn accept_current(root:&Path,id:&str,reviewed_sha:&str)->Result<ImportRecoveryReview>{
    ensure!(safe_digest(reviewed_sha),"invalid reviewed inventory SHA");
    let (current,active,before)=reviewed_current(root,id)?;
    ensure!(current.inventory_sha256==reviewed_sha,
        "current verified inventory differs from owner-reviewed SHA");
    commit_reviewed_current(root,current,active,before)
}

/// GUI review additionally binds the exact receipt kind and raw SHA. Neither
/// a changed current authority nor a replaced receipt can ride an old review.
pub(crate) fn accept_exact_review(root:&Path,review:&ImportRecoveryReview)->Result<ImportRecoveryReview>{
    ensure!(safe_digest(&review.inventory_sha256)&&safe_digest(&review.receipt_sha256),
        "invalid exact import recovery review");
    let (current,active,before)=reviewed_current(root,&review.unit_id)?;
    ensure!(current==*review,"import recovery review changed; review the exact current authority again");
    commit_reviewed_current(root,current,active,before)
}


fn pending_active_for_id(root:&Path,id:&str)->Result<bool>{
    validate_id(id)?;
    let txn=txn_path(root,id);
    if !present(&txn)?{return Ok(false);}
    // Do not inspect an unsafe journal path. Its exact named unit is fenced,
    // not all unrelated literature.
    if existing_journal(root).is_err() || checked_dir(&txn).is_err(){return Ok(true);}
    present(&txn.join(ACTIVE))
}

pub(crate) fn active_for_id(root:&Path,id:&str)->Result<bool>{
    Ok(pending_active_for_id(root,id)?||quarantine_unresolved(root,id)?)
}

pub(crate) fn guard_unit(root:&Path,id:&str)->Result<()>{
    ensure!(!active_for_id(root,id)?, "{}",blocked_warning(id));
    Ok(())
}

/// Bounded diagnostics without opening the library as a second writer or
/// trusting any local receipt's contents. Unsafe journal paths never expose
/// external entries; unrecognized entries contribute only a count.
pub(crate) fn summary(root:&Path)->Result<ImportRecoverySummary>{
    const SCAN_LIMIT:usize=4096;
    const RESULT_LIMIT:usize=256;
    let mut result=ImportRecoverySummary::default();
    let journal=match existing_journal(root){
        Ok(Some(journal))=>journal,
        Ok(None)=>return Ok(result),
        Err(_)=>{result.unsafe_journal=true;return Ok(result);}
    };
    for entry in fs::read_dir(journal)?{
        if result.scanned>=SCAN_LIMIT{result.truncated=true;break;}
        result.scanned+=1;
        let entry=entry?;
        let Ok(id)=entry.file_name().into_string() else{result.unrecognized+=1;continue;};
        if validate_id(&id).is_err(){result.unrecognized+=1;continue;}
        let txn=entry.path();
        let safe_txn=checked_dir(&txn).is_ok();
        let current=root.join("units").join(&id);
        let current_present=present(&current).unwrap_or(true);
        let current_safe=current_present&&checked_dir(&current).is_ok();
        let quarantine_present=safe_txn&&checked_dir(&txn.join(QUARANTINE_UNIT)).is_ok();
        let (state,reviewable)=if !safe_txn{
            (ImportRecoveryState::Unsafe,false)
        }else if pending_active_for_id(root,&id)?||quarantine_unresolved(root,&id)?{
            match safe_active_path(root,&id){
                Ok(path)=>{
                    let kind=if path.file_name().and_then(|name|name.to_str())==Some(ACTIVE){
                        ImportRecoveryState::Pending
                    }else{ImportRecoveryState::Quarantined};
                    let receipt=if kind==ImportRecoveryState::Pending{
                        read_active(root,&id)
                    }else{read_quarantine(root,&id)};
                    (if receipt.is_ok(){kind}else{ImportRecoveryState::Malformed},current_safe)
                }
                Err(_)=>(ImportRecoveryState::Unsafe,false),
            }
        }else if present(&txn.join(UNPUBLISHED))?{
            (ImportRecoveryState::Unpublished,false)
        }else if quarantine_present{
            (ImportRecoveryState::Resolved,false)
        }else{
            continue;
        };
        result.items.push(ImportRecoveryItem{unit_id:id,state,current_present,current_safe,
            quarantine_present,can_review_current:reviewable});
    }
    result.items.sort_by(|a,b|a.state.cmp(&b.state).then_with(||a.unit_id.cmp(&b.unit_id)));
    if result.items.len()>RESULT_LIMIT{result.items.truncate(RESULT_LIMIT);result.truncated=true;}
    Ok(result)
}

/// Checked at sync inventory enumeration. A quarantined/ambiguous missing
/// unit must never become an implicit deletion from the remote catalog.
pub(crate) fn guard_sync(root:&Path)->Result<()>{
    let Some(journal)=existing_journal(root)? else{return Ok(());};
    for entry in fs::read_dir(&journal)?{
        let entry=entry?;
        let id=entry.file_name().into_string().map_err(|_|anyhow!("invalid import recovery entry"))?;
        if validate_id(&id).is_err(){continue;}
        if pending_active_for_id(root,&id)?{
            bail!("{}; synchronization paused",blocked_warning(&id));
        }
        if quarantine_unresolved(root,&id)?{
            bail!("{}; synchronization paused until verified unit restored",quarantine_warning(&id));
        }
    }
    Ok(())
}

/// Explicit owner recovery of a pre-rename identity collision. Verify both
/// intact authorities; the exact private stage still exists and therefore
/// belongs to an unpublished transaction. Retain both paths and archive only
/// the device-local pending receipt. Never accept a different corrupted unit.
pub(crate) fn resolve_unpublished_collision(root:&Path,id:&str)->Result<()>{
    let receipt=read_active(root,id)?;
    let stage=root.join("staging").join(&receipt.stage_name);
    checked_dir(&root.join("staging"))?;
    checked_dir(&stage)?;
    ensure!(read_bounded::<StageMarker>(&stage,STAGE_MARKER)?==receipt.stage_marker(),
        "private import collision marker differs");
    let staged=stage.join("units").join(id);
    checked_dir(&stage.join("units"))?;
    let (latest,logical)=verify_directory(&staged)?;
    let (expected,_)=expected_authority(&staged,&latest,&logical)?;
    matches(&receipt,&expected)?;
    let current=root.join("units").join(id);
    let (existing,_)=verify_directory(&current)?;
    ensure!(existing.id==id,"existing collision authority identity differs");
    archive(root,&receipt,UNPUBLISHED)
}

/// Sole-writer startup/explicit index recovery, before projection scans.
pub(crate) fn recover_pending(root:&Path)->Result<RecoveryReport>{
    let mut report=RecoveryReport::default();
    let journal=match existing_journal(root){
        Ok(Some(journal))=>journal,
        Ok(None)=>return Ok(report),
        Err(_)=>{
            report.warnings.push("Import verification journal path unsafe; review recovery/import-verification before synchronization".into());
            return Ok(report);
        }
    };
    for entry in fs::read_dir(&journal)?{
        let entry=entry?;
        let Ok(id)=entry.file_name().into_string() else{
            report.warnings.push("Unrecognized import recovery entry preserved".into());continue;
        };
        if validate_id(&id).is_err(){
            report.warnings.push("Unrecognized import recovery entry preserved".into());continue;
        }
        let txn=entry.path();
        if pending_active_for_id(root,&id)?{
            report.affected.push(id.clone());
            let receipt=match read_active(root,&id){
                Ok(receipt)=>receipt,
                Err(_)=>{report.warnings.push(blocked_warning(&id));continue;}
            };
            let target=root.join("units").join(&id);
            if !present(&target)?{
                let quarantined=present(&txn.join(QUARANTINE_UNIT))?;
                let name=if quarantined{QUARANTINED}else{UNPUBLISHED};
                if archive(root,&receipt,name).is_err(){report.warnings.push(blocked_warning(&id));continue;}
                report.warnings.push(if quarantined{quarantine_warning(&id)}else{unpublished_warning(&id)});
                continue;
            }
            if check_destination(root,&receipt).is_ok(){
                if clear_verified(root,&receipt).is_err(){report.warnings.push(blocked_warning(&id));}
            }else if isolate_if_bound(root,&receipt).unwrap_or(false){
                report.warnings.push(quarantine_warning(&id));
            }else{
                report.warnings.push(blocked_warning(&id));
            }
        }else if quarantine_unresolved(root,&id)?{
            if present(&root.join("units").join(&id))?{
                // A pathname reappearing is not a verified restoration. Only
                // exact intended bytes independently rehashed resolve it;
                // different/corrupt current bytes stay in place and fenced.
                report.affected.push(id.clone());
                let restored=read_quarantine(root,&id)
                    .and_then(|receipt|verify_and_resolve_restoration(root,&receipt));
                if restored.is_err(){report.warnings.push(quarantine_warning(&id));}
            }else{report.warnings.push(quarantine_warning(&id));}
        }else if present(&txn.join(UNPUBLISHED))?{
            report.warnings.push(unpublished_warning(&id));
        }
    }
    Ok(report)
}
