//! Device-local, derived literature association observations.
//!
//! The retained study reference lineage is the only authoritative relation.
//! This observer never writes the study, changes citation history, grants a
//! candidate library ID, downloads anything, or reads attachment content.
//! A stable clean library generation and unchanged reference set skip identity
//! a new indexed resolution; direct retained-unit witnesses still protect
//! the cached view against an external folder move. An unavailable
//! library/index is not evidence of deletion.
use crate::{
    literature_identity::{
        probe_reference_generation, recheck_cached_identity, resolve_reference_identities, IdentityResolution, IdentityStatus,
        LibraryIdentityGeneration,
    },
    prompt_attachments::{private_dir, regular},
    study_project::{ReferenceStatus, StudyProject, StudySnapshot, MAX_PROJECT_REFERENCES},
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, time::{Duration, SystemTime, UNIX_EPOCH}};
use uuid::Uuid;

const APP_ID: i64 = 0x4c535252; // LSRR
const ROW_LIMIT: usize = 64 * 1024;
const HISTORY_PAGE_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceSyncRow {
    pub reference_id: String,
    pub original_unit_id: String,
    pub original_revision: u64,
    pub reference_status: ReferenceStatus,
    /// Never a read grant or evidence that attachment bytes were restored.
    /// Detached references are omitted from identity resolution. The checked
    /// index generation is in the receipt rather than repeated in every row.
    pub resolution: Option<IdentityResolution>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceSyncChange {
    pub sequence: u64,
    pub project_generation: u64,
    pub checked_at_unix_seconds: u64,
    pub before: Option<ReferenceSyncRow>,
    pub after: Option<ReferenceSyncRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSyncAvailability {
    Ready,
    LibraryUnavailable,
    IndexUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceSyncReceipt {
    pub project_id: String,
    pub project_generation: u64,
    pub availability: ReferenceSyncAvailability,
    pub index_generation: Option<String>,
    /// Whether fresh resolution was required, rather than reusing a
    /// matching persisted lookup plus direct physical witnesses. Cached
    /// rows can be conservatively withheld without a new durable transition.
    /// Not a claim that any association changed.
    pub refreshed: bool,
    /// Durable local event cursor. Multiple observers may consume the same
    /// current rows without racing to consume another observer's delta.
    pub sequence: u64,
    pub rows: Vec<ReferenceSyncRow>,
    pub changes: Vec<ReferenceSyncChange>,
}

fn device_root() -> Result<PathBuf> {
    Ok(litshop_plugins::agent_profiles::default_registry_path()?
        .parent().context("device settings unavailable")?.join("reference-sync"))
}

struct ReviewedProject {
    root: PathBuf,
    identity: (u64, u64),
    snapshot: StudySnapshot,
    key: String,
    fingerprint: String,
}

fn fingerprint(snapshot: &StudySnapshot) -> Result<String> {
    // Only current reference versions participate in the change trigger.
    // The original history is still read/validated by StudyProject, never
    // modified by this cache. Setting changes need not repeat library lookup.
    let mut active = BTreeMap::new();
    for reference in &snapshot.references {
        active.insert(&reference.id, reference.current().context("invalid reference history")?);
    }
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&active)?)))
}

fn reviewed(root: &Path, library: &Path) -> Result<ReviewedProject> {
    ensure!(root.is_absolute() && library.is_absolute(), "reference observation needs host-bound absolute directories");
    // Recovery validates the original path and its storage lock, independently
    // of the availability of the linked library or research workspace.
    let snapshot = StudyProject::recover_snapshot(root)?;
    let root = root.canonicalize()?;
    let identity = crate::identity(&root)?;
    ensure!(crate::identity(&root)? == identity, "study directory changed during reference observation");
    let fingerprint = fingerprint(&snapshot)?;
    // Device-only opaque lookup key; no absolute path or host identity is
    // stored in a reference row, transcript, or portable study archive.
    // Stable across a same-filesystem research move. Imported copies are
    // physically independent, even when their source study UUID is retained.
    let mut digest = Sha256::new();
    digest.update(b"litshop-reference-sync-v1\0");
    digest.update(snapshot.id.as_bytes());
    digest.update(identity.0.to_le_bytes());
    digest.update(identity.1.to_le_bytes());
    digest.update(library.as_os_str().as_encoded_bytes());
    Ok(ReviewedProject {root, identity, snapshot, key: format!("{:x}", digest.finalize()), fingerprint})
}

impl ReviewedProject {
    fn current(&self, guard: &dyn Fn() -> bool) -> Result<()> {
        ensure!(guard(), "reference observation canceled");
        ensure!(crate::identity(&self.root)? == self.identity, "study directory changed");
        let now = StudyProject::recover_snapshot(&self.root)?;
        ensure!(now.id == self.snapshot.id && now.generation == self.snapshot.generation
            && fingerprint(&now)? == self.fingerprint, "study references changed during observation");
        ensure!(guard(), "reference observation canceled");
        Ok(())
    }
}

fn connect(dir: &Path, key: &str, create: bool) -> Result<Option<Connection>> {
    if !create && !dir.try_exists()? { return Ok(None); }
    let dir = private_dir(dir)?;
    let path = dir.join(format!("{key}.sqlite3"));
    if regular(&path, false)?.is_none() {
        if !create { return Ok(None); }
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        match options.open(&path) {
            Ok(file) => file.sync_all()?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => { regular(&path,true)?; }
            Err(e) => return Err(e.into()),
        }
    }
    for ext in ["-journal", "-wal", "-shm"] {
        let mut side = path.as_os_str().to_os_string();
        side.push(ext);
        regular(Path::new(&side), false)?;
    }
    let mut db = Connection::open_with_flags(&path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA synchronous=FULL; PRAGMA temp_store=MEMORY;")?;
    let mode: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    ensure!(mode.eq_ignore_ascii_case("delete"), "unexpected reference observer journal mode");
    let app: i64 = db.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if app != APP_ID {
        ensure!(create && app == 0, "unrelated reference observer storage");
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.pragma_query_value(None, "application_id", |row| row.get(0))?;
        if app == 0 {
            ensure!(tx.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_,u64>(0))? == 0,
                "unrelated reference observer storage");
            tx.execute_batch("
                CREATE TABLE observed(singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    fingerprint TEXT NOT NULL, source_stamp TEXT NOT NULL);
                CREATE TABLE relations(reference_id TEXT PRIMARY KEY, payload BLOB NOT NULL);
                CREATE TABLE transitions(
                    seq INTEGER PRIMARY KEY AUTOINCREMENT, project_generation INTEGER NOT NULL,
                    checked_at INTEGER NOT NULL, before BLOB, after BLOB,
                    CHECK(before IS NOT NULL OR after IS NOT NULL));
                PRAGMA user_version=1;
            ")?;
            tx.pragma_update(None,"application_id",APP_ID)?;
        } else {
            ensure!(app == APP_ID, "unrelated reference observer storage");
        }
        tx.commit()?;
    }
    ensure!(db.pragma_query_value(None, "user_version", |r| r.get::<_,i64>(0))? == 1,
        "unsupported reference observer database");
    Ok(Some(db))
}

fn encode(row: &ReferenceSyncRow) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(row)?;
    ensure!(bytes.len() <= ROW_LIMIT, "reference observation exceeds row limit");
    Ok(bytes)
}

fn decode(bytes: Vec<u8>) -> Result<ReferenceSyncRow> {
    ensure!(bytes.len() <= ROW_LIMIT, "reference observation exceeds row limit");
    let row: ReferenceSyncRow = serde_json::from_slice(&bytes)?;
    ensure!(Uuid::parse_str(&row.reference_id)?.to_string() == row.reference_id
        && Uuid::parse_str(&row.original_unit_id)?.to_string() == row.original_unit_id
        && row.original_revision > 0, "invalid reference observation identity");
    if let Some(r)=&row.resolution{
        ensure!(row.reference_status!=ReferenceStatus::Detached && r.index_generation.is_none()
            && r.candidates.len()<=32
            && r.candidates.iter().all(|id|Uuid::parse_str(id).is_ok_and(|u|u.to_string()==*id)),
            "invalid persisted reference resolution");
        let linked=matches!(r.status,IdentityStatus::ExactVersion|IdentityStatus::SameUuidNewer|IdentityStatus::RelocatedIdentity);
        ensure!(if linked{
            r.local_id.as_ref().is_some_and(|id|Uuid::parse_str(id).is_ok_and(|u|u.to_string()==*id))
                && r.local_revision.is_some_and(|revision|revision>0)
        }else{r.local_id.is_none()&&r.local_revision.is_none()},"invalid reference resolution target");
    }else{ensure!(row.reference_status==ReferenceStatus::Detached,"invalid empty reference resolution");}
    Ok(row)
}

fn observations(db: &Connection) -> Result<(Option<(String,String)>, BTreeMap<String,ReferenceSyncRow>, u64)> {
    let stamp = db.query_row("SELECT fingerprint,source_stamp FROM observed WHERE singleton=1", [],
        |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
    let mut statement = db.prepare("SELECT reference_id,payload FROM relations ORDER BY reference_id LIMIT ?1")?;
    let mut result = BTreeMap::new();
    for entry in statement.query_map([MAX_PROJECT_REFERENCES + 1], |r| Ok((r.get::<_,String>(0)?,r.get::<_,Vec<u8>>(1)?)))? {
        let (id, bytes) = entry?;
        let row = decode(bytes)?;
        ensure!(row.reference_id == id && result.len() < MAX_PROJECT_REFERENCES,
            "invalid reference observer state");
        result.insert(id,row);
    }
    let sequence = db.query_row("SELECT coalesce(max(seq),0) FROM transitions", [], |r| r.get(0))?;
    Ok((stamp, result, sequence))
}

fn source_state(source: &LibraryIdentityGeneration) -> (String, ReferenceSyncAvailability, Option<String>) {
    match source {
        // Derived lookup policy only: keep the same cache key and history,
        // but refresh old no-DOI observations once even at the same index
        // generation. Canonical citation hashes and project bytes are unchanged.
        LibraryIdentityGeneration::Ready(generation) => (format!("ready:citation-candidates-v2:{generation}"),ReferenceSyncAvailability::Ready,Some(generation.clone())),
        LibraryIdentityGeneration::LibraryUnavailable => ("library-unavailable".into(),ReferenceSyncAvailability::LibraryUnavailable,None),
        LibraryIdentityGeneration::IndexUnavailable => ("index-unavailable".into(),ReferenceSyncAvailability::IndexUnavailable,None),
    }
}

fn valid_cache(project:&ReviewedProject, rows:&BTreeMap<String,ReferenceSyncRow>)->bool{
    rows.len()==project.snapshot.references.len() && project.snapshot.references.iter().all(|reference|
        reference.current().is_some_and(|current|rows.get(&reference.id).is_some_and(|row|
            row.original_unit_id==current.literature.unit_id && row.original_revision==current.literature.revision
                && row.reference_status==current.status)))
}

// Only the retained project UUIDs and a bounded number of previously
// indexed candidate IDs are checked on the fast path. No whole-library pass,
// SQLite mutation or new resolution receipt is fabricated when external
// filesystem moves invalidate the past observation. The persisted lookup
// history remains intact; the rows returned to this reader are current,
// conservative observations.
fn recheck_cached_rows(project:&ReviewedProject,library:&Path,source:&LibraryIdentityGeneration,
    mut rows:BTreeMap<String,ReferenceSyncRow>,guard:&dyn Fn()->bool)->Result<BTreeMap<String,ReferenceSyncRow>>{
    ensure!(guard(),"reference observation canceled");
    if *source==LibraryIdentityGeneration::LibraryUnavailable{return Ok(rows)}
    let reader=litshop_core::LibraryReader::open(library)?;
    let mut budget=MAX_PROJECT_REFERENCES.saturating_mul(2);
    for reference in &project.snapshot.references{
        ensure!(guard(),"reference observation canceled");
        let current=reference.current().context("invalid reference history")?;
        let row=rows.get_mut(&reference.id).context("cached reference missing")?;
        if let Some(cached)=row.resolution.as_ref(){
            row.resolution=Some(recheck_cached_identity(&reader,&current.literature,cached,&mut budget,guard)?);
        }
    }
    Ok(rows)
}

fn resolve(project: &ReviewedProject, library: &Path, source:&LibraryIdentityGeneration, guard: &dyn Fn() -> bool) -> Result<BTreeMap<String,ReferenceSyncRow>> {
    let versions: Vec<_> = project.snapshot.references.iter().map(|reference|
        Ok((&reference.id,reference.current().context("invalid reference history")?))
    ).collect::<Result<_>>()?;
    let inputs = versions.iter().filter(|(_, current)| current.status != ReferenceStatus::Detached)
        .map(|(_,current)| current.literature.clone()).collect::<Vec<_>>();
    let results = if inputs.is_empty() { Vec::new() } else { resolve_reference_identities(library,&inputs,guard)? };
    ensure!(inputs.len() == results.len(), "reference identity result count mismatch");
    let mut results = results.into_iter();
    let mut map = BTreeMap::new();
    for (id,current) in versions {
        let resolution = if current.status == ReferenceStatus::Detached { None } else {
            let mut result = results.next().context("reference identity result missing")?;
            if let LibraryIdentityGeneration::Ready(generation)=source{
                ensure!(result.index_generation.as_ref()==Some(generation),"literature generation changed during identity lookup");
            }
            // Generation changes alone are not relation changes. The one source
            // stamp is preserved in the observation receipt and checkpoint.
            result.index_generation = None;
            Some(result)
        };
        map.insert(id.clone(),ReferenceSyncRow{
            reference_id:id.clone(), original_unit_id:current.literature.unit_id.clone(),
            original_revision:current.literature.revision, reference_status:current.status, resolution
        });
    }
    Ok(map)
}

fn receipt(project:&ReviewedProject, source:&LibraryIdentityGeneration, refreshed:bool, sequence:u64,
    rows:BTreeMap<String,ReferenceSyncRow>, changes:Vec<ReferenceSyncChange>) -> ReferenceSyncReceipt {
    let (_,availability,index_generation)=source_state(source);
    ReferenceSyncReceipt{project_id:project.snapshot.id.clone(),project_generation:project.snapshot.generation,
        availability,index_generation,refreshed,sequence,rows:rows.into_values().collect(),changes}
}

/// Observe the host-selected research and literature library. Call this after
/// index publication or on a research actor's next environment update; it
/// performs no full-library scan and fast paths already observed generations.
/// Offline libraries get an explicit availability state rather than detaching
/// or deleting an original citation. Never pass paths supplied by an Agent.
pub fn observe_reference_sync(root:&Path, library:&Path, guard:&dyn Fn()->bool) -> Result<ReferenceSyncReceipt> {
    observe_at(&device_root()?, root, library, guard)
}

pub(crate) fn observe_at(dir:&Path, root:&Path, library:&Path, guard:&dyn Fn()->bool) -> Result<ReferenceSyncReceipt> {
    ensure!(guard(),"reference observation canceled");
    let project = reviewed(root,library)?;
    let source = probe_reference_generation(library);
    let (stamp,_,_) = source_state(&source);
    let checkpoint=(project.fingerprint.clone(),stamp.clone());
    let mut db=connect(dir,&project.key,true)?.context("reference observer unavailable")?;
    // Read the current cache and cursor in one SQLite snapshot. Avoid writing
    // to the DB even if the study metadata unrelated to references changed.
    {
        let tx=db.transaction()?;
        let (stored,rows,sequence)=observations(&tx)?;
        tx.commit()?;
        if stored.as_ref()==Some(&checkpoint) {
            ensure!(valid_cache(&project,&rows),"cached relation source mismatch");
            let rows=recheck_cached_rows(&project,library,&source,rows,guard)?;
            project.current(guard)?;
            ensure!(probe_reference_generation(library)==source,"literature generation changed during observation");
            return Ok(receipt(&project,&source,false,sequence,rows,Vec::new()));
        }
    }

    // Resolve once per changed source stamp/reference fingerprint, outside the
    // SQLite writer lock. The resolver provides bounded indexed lookups.
    let rows=resolve(&project,library,&source,guard)?;
    project.current(guard)?;
    ensure!(probe_reference_generation(library)==source,"literature generation changed during observation");

    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (stored,old,mut sequence)=observations(&tx)?;
    // Another host observer may have committed the same result while we were
    // doing candidate lookup. Reuse it without duplicating durable changes.
    project.current(guard)?;
    ensure!(probe_reference_generation(library)==source,"literature generation changed before observer commit");
    if stored.as_ref()==Some(&checkpoint) {
        ensure!(valid_cache(&project,&old),"cached relation source mismatch");
        tx.commit()?;
        // Do not probe unit files while holding the observer writer lock.
        let old=recheck_cached_rows(&project,library,&source,old,guard)?;
        project.current(guard)?;
        ensure!(probe_reference_generation(library)==source,"literature generation changed during observation");
        return Ok(receipt(&project,&source,false,sequence,old,Vec::new()));
    }
    let checked_at=SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut changes: Vec<ReferenceSyncChange> = Vec::new();
    let keys: std::collections::BTreeSet<_>=old.keys().chain(rows.keys()).collect();
    for key in keys {
        ensure!(guard(),"reference observation canceled");
        let before=old.get(key);
        let after=rows.get(key);
        if before==after {continue;}
        let before_bytes=before.map(encode).transpose()?;
        let after_bytes=after.map(encode).transpose()?;
        tx.execute("INSERT INTO transitions(project_generation,checked_at,before,after) VALUES (?1,?2,?3,?4)",
            params![project.snapshot.generation,checked_at,before_bytes,after_bytes])?;
        sequence=u64::try_from(tx.last_insert_rowid())?;
        if let Some(bytes)=after_bytes {
            tx.execute("INSERT INTO relations(reference_id,payload) VALUES (?1,?2)
                ON CONFLICT(reference_id) DO UPDATE SET payload=excluded.payload",params![key,bytes])?;
        } else {
            // The original study retains detached references. If a different
            // valid snapshot has fewer rows, keep before in append-only history.
            tx.execute("DELETE FROM relations WHERE reference_id=?1",[key])?;
        }
        changes.push(ReferenceSyncChange{sequence,project_generation:project.snapshot.generation,
            checked_at_unix_seconds:checked_at,before:before.cloned(),after:after.cloned()});
    }
    tx.execute("INSERT INTO observed(singleton,fingerprint,source_stamp) VALUES (1,?1,?2)
        ON CONFLICT(singleton) DO UPDATE SET fingerprint=excluded.fingerprint,source_stamp=excluded.source_stamp",
        params![project.fingerprint,stamp])?;
    project.current(guard)?;
    ensure!(probe_reference_generation(library)==source,"literature generation changed before observer commit");
    tx.commit()?;
    Ok(receipt(&project,&source,true,sequence,rows,changes))
}

/// Replay durable observation changes without modifying, rescanning, or
/// implicitly restoring a reference. A caller independently keeps its cursor.
pub fn reference_sync_changes(root:&Path, library:&Path, after:u64, limit:usize) -> Result<Vec<ReferenceSyncChange>> {
    changes_at(&device_root()?,root,library,after,limit)
}
fn changes_at(dir:&Path,root:&Path,library:&Path,after:u64,limit:usize) -> Result<Vec<ReferenceSyncChange>> {
    ensure!((1..=HISTORY_PAGE_LIMIT).contains(&limit),"invalid reference observer history page");
    let project=reviewed(root,library)?;
    let Some(db)=connect(dir,&project.key,false)? else{return Ok(Vec::new());};
    let mut q=db.prepare("SELECT seq,project_generation,checked_at,before,after FROM transitions WHERE seq>?1 ORDER BY seq LIMIT ?2")?;
    let mut rows=Vec::new();
    for value in q.query_map(params![after,limit],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,
        r.get::<_,Option<Vec<u8>>>(3)?,r.get::<_,Option<Vec<u8>>>(4)?)))? {
        let (sequence,project_generation,checked_at_unix_seconds,before,after)=value?;
        rows.push(ReferenceSyncChange{sequence,project_generation,checked_at_unix_seconds,
            before:before.map(decode).transpose()?,after:after.map(decode).transpose()?});
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::study_project::LiteratureSnapshot;
    use litshop_core::{Library, Metadata};

    fn fixture() -> Result<(tempfile::TempDir,PathBuf,PathBuf,PathBuf)> {
        let temp=tempfile::tempdir()?;
        let base=temp.path().canonicalize()?;
        let library=base.join("library");
        fs::create_dir(&library)?;
        Ok((temp,library,base.join("studies"),base.join("cache")))
    }

    fn status(row:&ReferenceSyncRow)->IdentityStatus {
        row.resolution.as_ref().unwrap().status
    }

    #[test]
    fn reference_observer_generation_events_and_offline_reopen_are_exact() -> Result<()> {
        let (_td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let id=lib.create_with_metadata("Research paper",Metadata{
            doi:Some("10.1234/abc".into()),creators:vec!["Researcher".into()],
            date:Some("2024".into()),..Default::default()
        })?;
        let project=StudyProject::create(&studies,&library,"Study","")?;
        let citation=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        let retained=project.link(1,citation.clone())?;
        let initial=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(initial.availability,ReferenceSyncAvailability::Ready);
        assert!(initial.refreshed);
        assert_eq!(status(&initial.rows[0]),IdentityStatus::ExactVersion);
        assert_eq!(initial.sequence,1);
        assert_eq!(initial.changes.len(),1);
        assert_eq!(initial.rows[0].resolution.as_ref().unwrap().local_id.as_deref(),Some(id.as_str()));

        // Second independent observer reads the durable cache and receives
        // a stable per-reference projection without claiming a new repair.
        let replay=observe_at(&cache,project.root(),&library,&||true)?;
        assert!(!replay.refreshed);
        assert_eq!(initial.index_generation,replay.index_generation);
        assert_eq!(initial.rows,replay.rows);
        assert_eq!(initial.sequence,replay.sequence);
        assert!(replay.changes.is_empty());

        lib.create("Unrelated item")?;
        let unrelated=observe_at(&cache,project.root(),&library,&||true)?;
        assert!(unrelated.refreshed);
        assert_ne!(unrelated.index_generation,replay.index_generation);
        assert_eq!(unrelated.rows,replay.rows);
        assert_eq!(unrelated.sequence,replay.sequence);

        // An actual collection assignment writes a new unit revision. No
        // citation lineage or annotation/attachment restoration is implied.
        let collection=lib.create_collection(0,"Research sources",None)?;
        lib.set_collection_membership(&id,citation.revision,&collection,true)?;
        let classified=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(status(&classified.rows[0]),IdentityStatus::SameUuidNewer);
        assert_eq!(classified.rows[0].original_revision,citation.revision);
        assert_eq!(classified.rows[0].resolution.as_ref().unwrap().local_revision,Some(citation.revision+1));
        assert_eq!(classified.sequence,2);
        assert_eq!(project.snapshot()?,retained);

        // An unavailable library has a separate observation, not a false
        // missing/detached reference; restore the same library path later.
        drop(lib);
        let offline=library.with_file_name("offline-library");
        fs::rename(&library,&offline)?;
        let absent=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(absent.availability,ReferenceSyncAvailability::LibraryUnavailable);
        assert_eq!(status(&absent.rows[0]),IdentityStatus::LibraryUnavailable);
        assert_eq!(absent.sequence,3);
        assert_eq!(StudyProject::recover_snapshot(project.root())?,retained);
        let offline_repeat=observe_at(&cache,project.root(),&library,&||true)?;
        assert!(!offline_repeat.refreshed);
        fs::rename(&offline,&library)?;
        let restored=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(restored.availability,ReferenceSyncAvailability::Ready);
        assert_eq!(status(&restored.rows[0]),IdentityStatus::SameUuidNewer);
        assert_eq!(restored.sequence,4);
        assert_eq!(project.snapshot()?,retained);
        let events=changes_at(&cache,project.root(),&library,1,10)?;
        assert_eq!(events.iter().map(|r|r.sequence).collect::<Vec<_>>(),vec![2,3,4]);
        assert_eq!(events.last().unwrap().after.as_ref(),Some(&restored.rows[0]));

        // A metadata-only study edit does not trigger a library lookup.
        let edited=project.update_metadata(retained.generation,"Renamed","Updated")?;
        let stable=observe_at(&cache,project.root(),&library,&||true)?;
        assert!(!stable.refreshed);
        assert_eq!(stable.project_generation,edited.generation);
        assert_eq!(stable.sequence,4);
        Ok(())
    }

    #[test]
    fn same_index_generation_external_pack_member_move_withholds_cached_link_and_return_restores_it()->Result<()>{
        let (td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let id=lib.create_with_metadata("Retained paper",Metadata{doi:Some("10.1234/retained".into()),
            creators:vec!["First Author".into()],date:Some("2025".into()),..Default::default()})?;
        let project=StudyProject::create(&studies,&library,"Research","")?;
        let retained=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        let saved=project.link(1,retained.clone())?;
        let initial=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(status(&initial.rows[0]),IdentityStatus::ExactVersion);
        let generation=LibraryIdentityGeneration::Ready(initial.index_generation.clone().unwrap());
        drop(lib);
        // Preserve the top-level units directory ctime as well as mtime.
        // A whole unit rename is separately detected by the Core marker.
        // Actual new units are packed V2: leave unit.head in place while
        // the selected immutable data pack is physically unavailable.
        let dir=library.join("units").join(&id);
        let unit=dir.join("unit.meta");
        let head=fs::read(dir.join("unit.head"))?;
        let exact_bytes=fs::read(&unit)?;
        let moved=td.path().join("held-original-meta");
        fs::rename(&unit,&moved)?;
        assert!(!unit.exists());assert_eq!(fs::read(dir.join("unit.head"))?,head);
        // No Litshop writer or index rebuild occurred.
        assert_eq!(probe_reference_generation(&library),generation);
        let absent=observe_at(&cache,project.root(),&library,&||true)?;
        assert!(!absent.refreshed);
        assert_eq!(absent.index_generation,initial.index_generation);
        assert_eq!(absent.sequence,initial.sequence);
        assert!(absent.changes.is_empty());
        assert_eq!(status(&absent.rows[0]),IdentityStatus::UnitUnavailable);
        let withheld=absent.rows[0].resolution.as_ref().unwrap();
        assert!(withheld.local_id.is_none()&&withheld.local_revision.is_none()&&withheld.candidates.is_empty());
        let env=crate::missing_literature_context::collect_receipt(&saved,&library,
            &[litshop_plugins::acquisition_wire::SEARCH.into()],Some(&absent))?.projection()?;
        assert_eq!(env["snapshot"]["issues"][0]["status"],"unit_unverified");
        assert_eq!(env["snapshot"]["issues"][0]["retained"]["doi"],"10.1234/retained");
        assert_eq!(env["snapshot"]["issues"][0]["retained"]["first_author"],"First Author");
        assert_eq!(env["snapshot"]["issues"][0]["retained"]["year"],"2025");
        assert_eq!(env["snapshot"]["recovery_tools"],serde_json::json!([litshop_plugins::acquisition_wire::SEARCH]));
        assert_eq!(project.snapshot()?,saved);
        fs::rename(&moved,&unit)?;
        assert_eq!(fs::read(&unit)?,exact_bytes);assert_eq!(fs::read(dir.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),generation);
        let returned=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(returned.rows,initial.rows);
        assert!(!returned.refreshed&&returned.changes.is_empty());
        assert_eq!(returned.sequence,initial.sequence);
        assert_eq!(probe_reference_generation(&library),generation);
        assert_eq!(changes_at(&cache,project.root(),&library,0,10)?.len(),1);
        assert_eq!(project.snapshot()?.references[0].current().unwrap().literature,retained);
        Ok(())
    }
    #[test]
    fn same_index_generation_vanished_relocation_candidate_is_not_a_verified_match()->Result<()>{
        let (td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let id=lib.create_with_metadata("Ａuthoritative Title",Metadata{
            creators:vec!["First Author".into()],date:Some("2025".into()),..Default::default()})?;
        let mut retained=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        retained.unit_id=Uuid::new_v4().to_string();
        retained.title="authoritative title".into();
        let p=StudyProject::create(&studies,&library,"Portable reference","")?;
        let saved=p.link(1,retained)?;
        let initial=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(status(&initial.rows[0]),IdentityStatus::RelocatedIdentity);
        assert_eq!(initial.rows[0].resolution.as_ref().unwrap().basis,Some(crate::literature_identity::IdentityBasis::CitationSha256));
        drop(lib);
        let dir=library.join("units").join(&id);
        let unit=dir.join("unit.meta");
        let exact_bytes=fs::read(&unit)?;let head=fs::read(dir.join("unit.head"))?;
        let generation=LibraryIdentityGeneration::Ready(initial.index_generation.clone().unwrap());
        let moved=td.path().join("relocated-candidate-meta-away");
        fs::rename(&unit,&moved)?;
        assert!(!unit.exists());assert_eq!(fs::read(dir.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),generation);
        let absent=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(absent.index_generation,initial.index_generation);
        assert_eq!(status(&absent.rows[0]),IdentityStatus::IndexUnavailable);
        assert!(absent.rows[0].resolution.as_ref().unwrap().local_id.is_none());
        assert_eq!(absent.sequence,initial.sequence);
        fs::rename(&moved,&unit)?;
        assert_eq!(fs::read(&unit)?,exact_bytes);assert_eq!(fs::read(dir.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),generation);
        let returned=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(returned.rows,initial.rows);
        assert!(!returned.refreshed);
        assert_eq!(p.snapshot()?,saved);
        Ok(())
    }

    #[test]
    fn doi_enrichment_policy_rechecks_old_same_generation_cache_and_physical_candidate()->Result<()>{
        use crate::literature_identity::IdentityBasis;
        let (td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let md=Metadata{creators:vec!["Author".into()],date:Some("2025".into()),..Default::default()};
        let id=lib.create_with_metadata("Retained citation",md.clone())?;
        let retained=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        let p=StudyProject::create(&studies,&library,"Study","")?;
        let saved=p.link(1,retained)?;
        lib.delete(&id)?;
        let previous=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(status(&previous.rows[0]),IdentityStatus::Deleted);
        assert!(previous.rows[0].resolution.as_ref().unwrap().candidates.is_empty());
        // Emulate the old observer's checkpoint at the same index generation
        // after a DOI-enriched import. Its tombstone row was unchanged.
        let candidate=lib.create_with_metadata("Retained citation",Metadata{doi:Some("10.1000/enriched".into()),..md})?;
        let LibraryIdentityGeneration::Ready(generation)=probe_reference_generation(&library)else{panic!("index not ready")};
        let project=reviewed(p.root(),&library)?;
        let db=connect(&cache,&project.key,true)?.unwrap();
        db.execute("UPDATE observed SET source_stamp=?1 WHERE singleton=1",[format!("ready:{generation}")])?;
        drop(db);
        let updated=observe_at(&cache,p.root(),&library,&||true)?;
        assert!(updated.refreshed);
        assert_eq!(updated.index_generation.as_deref(),Some(generation.as_str()));
        assert_eq!(updated.sequence,previous.sequence+1);
        let r=updated.rows[0].resolution.as_ref().unwrap();
        assert_eq!(r.status,IdentityStatus::Deleted);
        assert_eq!(r.basis,Some(IdentityBasis::CitationCandidate));
        assert_eq!(r.candidates,vec![candidate.clone()]);
        assert!(r.local_id.is_none()&&r.local_revision.is_none());
        let cached=observe_at(&cache,p.root(),&library,&||true)?;
        assert!(!cached.refreshed&&cached.changes.is_empty());assert_eq!(cached.rows,updated.rows);
        drop(lib);
        let dir=library.join("units").join(&candidate);
        let unit=dir.join("unit.meta");let moved=td.path().join("moved-candidate-meta");
        let exact_bytes=fs::read(&unit)?;let head=fs::read(dir.join("unit.head"))?;
        fs::rename(&unit,&moved)?;
        assert!(!unit.exists());assert_eq!(fs::read(dir.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),LibraryIdentityGeneration::Ready(generation.clone()));
        let withheld=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(withheld.index_generation,updated.index_generation);
        let r=withheld.rows[0].resolution.as_ref().unwrap();
        assert_eq!(r.status,IdentityStatus::Deleted);assert!(r.candidates.is_empty()&&r.local_id.is_none());
        fs::rename(&moved,&unit)?;
        assert_eq!(fs::read(&unit)?,exact_bytes);assert_eq!(fs::read(dir.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),LibraryIdentityGeneration::Ready(generation));
        let returned=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(returned.rows,updated.rows);assert_eq!(returned.sequence,updated.sequence);
        assert_eq!(p.snapshot()?,saved);
        Ok(())
    }

    #[test]
    fn ordinary_whole_unit_folder_move_requires_current_index_before_restored_link()->Result<()>{
        let (td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let id=lib.create_with_metadata("Physical move",Metadata{doi:Some("10.1234/move".into()),..Default::default()})?;
        let retained=LiteratureSnapshot::from_manifest(&lib.load(&id)?)?;
        let p=StudyProject::create(&studies,&library,"Study","")?;
        let saved=p.link(1,retained.clone())?;
        let initial=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(status(&initial.rows[0]),IdentityStatus::ExactVersion);
        let generation=LibraryIdentityGeneration::Ready(initial.index_generation.clone().unwrap());
        drop(lib);
        let unit=library.join("units").join(&id);let moved=td.path().join("held-whole-unit");
        let meta=fs::read(unit.join("unit.meta"))?;let head=fs::read(unit.join("unit.head"))?;
        let marker=library.join("index-projection.json");let marker_bytes=fs::read(&marker)?;
        fs::rename(&unit,&moved)?;
        // A genuine top-level folder move changes the index root proof.
        // Read-only observation must not replace the marker or declare a
        // fresh missing/candidate result based on that old derived index.
        assert_eq!(probe_reference_generation(&library),LibraryIdentityGeneration::IndexUnavailable);
        let withheld=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(withheld.availability,ReferenceSyncAvailability::IndexUnavailable);
        assert_eq!(withheld.index_generation,None);
        let row=withheld.rows[0].resolution.as_ref().unwrap();
        assert_eq!(row.status,IdentityStatus::IndexUnavailable);
        assert!(row.local_id.is_none()&&row.local_revision.is_none()&&row.candidates.is_empty());
        assert_eq!(fs::read(&marker)?,marker_bytes);assert_eq!(p.snapshot()?,saved);
        fs::rename(&moved,&unit)?;
        assert_eq!(fs::read(unit.join("unit.meta"))?,meta);assert_eq!(fs::read(unit.join("unit.head"))?,head);
        assert_eq!(probe_reference_generation(&library),LibraryIdentityGeneration::IndexUnavailable);
        // An actual authorized local writer reconciles the dirty projection;
        // the observer itself never rebuilds the index or changes a reference.
        drop(Library::open(&library)?);
        let now=probe_reference_generation(&library);
        assert!(matches!(now,LibraryIdentityGeneration::Ready(_)));assert_ne!(now,generation);
        let restored=observe_at(&cache,p.root(),&library,&||true)?;
        assert_eq!(restored.availability,ReferenceSyncAvailability::Ready);
        assert_eq!(restored.rows,initial.rows);
        assert_eq!(p.snapshot()?,saved);
        assert_eq!(p.snapshot()?.references[0].current().unwrap().literature,retained);
        assert_eq!(fs::read(unit.join("unit.meta"))?,meta);assert_eq!(fs::read(unit.join("unit.head"))?,head);
        Ok(())
    }

    #[test]
    fn reference_observer_reimport_and_detach_preserve_lineage_and_scope() -> Result<()> {
        let (_td,library,studies,cache)=fixture()?;
        let mut lib=Library::open(&library)?;
        let metadata=Metadata{doi:Some("10.8888/reimport".into()),..Default::default()};
        let original=lib.create_with_metadata("Reimported publication",metadata.clone())?;
        let snapshot=LiteratureSnapshot::from_manifest(&lib.load(&original)?)?;
        // Independent source UUID absent on this device: the retained citation
        // is exactly what a portable research import would provide.
        let mut retained=snapshot.clone();
        retained.unit_id=Uuid::new_v4().to_string();
        let project=StudyProject::create(&studies,&library,"Imported study","")?;
        let state=project.link(1,retained.clone())?;
        let first=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(status(&first.rows[0]),IdentityStatus::RelocatedIdentity);
        assert_eq!(first.rows[0].original_unit_id,retained.unit_id);
        assert_eq!(first.rows[0].resolution.as_ref().unwrap().local_id.as_deref(),Some(original.as_str()));
        assert_eq!(project.snapshot()?,state);
        assert_eq!(state.references[0].history.len(),1);

        // With duplicate DOI the latest observation is ambiguous. The original
        // immutable reference and prior observation remain fully readable.
        lib.create_with_metadata("Reimported publication",metadata)?;
        let ambiguous=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(status(&ambiguous.rows[0]),IdentityStatus::Ambiguous);
        assert!(ambiguous.rows[0].resolution.as_ref().unwrap().local_id.is_none());
        assert_eq!(ambiguous.sequence,2);
        assert_eq!(project.snapshot()?,state);

        let detached=project.detach(state.generation,&state.references[0].id)?;
        let stopped=observe_at(&cache,project.root(),&library,&||true)?;
        assert_eq!(stopped.rows[0].reference_status,ReferenceStatus::Detached);
        assert!(stopped.rows[0].resolution.is_none());
        assert_eq!(stopped.sequence,3);
        assert_eq!(project.snapshot()?,detached);
        assert_eq!(detached.references[0].history[0],state.references[0].history[0]);

        assert!(observe_at(&cache,project.root(),&library,&||false).is_err());
        assert_eq!(changes_at(&cache,project.root(),&library,0,10)?.len(),3);
        let second=StudyProject::create(&studies,&library,"Another imported research","")?;
        second.link(1,retained)?;
        let other=observe_at(&cache,second.root(),&library,&||true)?;
        assert_eq!(other.sequence,1);
        assert_ne!(other.project_id,stopped.project_id);
        assert_eq!(changes_at(&cache,project.root(),&library,0,10)?.len(),3);
        Ok(())
    }
}
