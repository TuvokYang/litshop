//! Bounded, generation-checked native scope witnesses. No private manifest
//! discovery, fallback reconstruction, or content cache across calls.
use super::*;

const MAX_WITNESSES: usize = 100;
const MAX_SCOPE_ITEMS: usize = 100_000;
const MAX_SCOPE_KEYS: usize = 32;
const MAX_SCOPE_KEY_BYTES: usize = 1024;
const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;
const LARGE_PARALLEL_MIN:usize=64;
const WORKERS:usize=4;
const MEDIUM_PARALLEL_MIN:usize=16;
#[cfg(test)]
thread_local! { static TEST_MEDIUM_PARALLEL:std::cell::Cell<Option<bool>>=const { std::cell::Cell::new(None) }; }

/// Medium pages can use two fresh workers instead of four; the global
/// non-queueing slot, exact authority, byte bounds and late guard remain.
fn medium_parallel_enabled()->bool {
    #[cfg(test)]
    if let Some(mode)=TEST_MEDIUM_PARALLEL.with(|v|v.get()){return mode;}
    std::env::var_os("LIT_SCOPE_MEDIUM_GENESIS_BATCH").as_deref()==Some(std::ffi::OsStr::new("1"))
}
fn parallel_min()->usize{if medium_parallel_enabled(){MEDIUM_PARALLEL_MIN}else{LARGE_PARALLEL_MIN}}
fn parallel_workers(count:usize)->usize{ if count<LARGE_PARALLEL_MIN && medium_parallel_enabled(){2}else{WORKERS} }


/// Large-page fresh verification is enabled by default after the v91
/// equivalent-output measurements. An explicit 0 disables it (1 explicitly
/// enables it); unknown/non-Unicode values conservatively disable it.
/// Neither flag can relax scope, bytes, identity, or guard checks.
fn large_parallel_enabled(value:Option<&std::ffi::OsStr>)->bool{
    value.is_none_or(|v|v==std::ffi::OsStr::new("1"))
}
pub(super) fn initial_public_parallel_enabled()->bool{
    large_parallel_enabled(std::env::var_os("LIT_SCOPE_INITIAL_GENESIS_BATCH").as_deref())
}
fn late_parallel_enabled()->bool{
    large_parallel_enabled(std::env::var_os("LIT_SCOPE_LATE_GENESIS_BATCH").as_deref())
}
// One global worker slot covers initial, legacy fallback and late groups.
// A busy slot uses the exact serial verifier rather than queueing.
static PROOF_GROUP_ACTIVE:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
struct ProofGroupSlot;
impl ProofGroupSlot {
    fn acquire()->Option<Self>{
        use std::sync::atomic::Ordering;
        PROOF_GROUP_ACTIVE.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).ok().map(|_|Self)
    }
}
impl Drop for ProofGroupSlot {
    fn drop(&mut self){PROOF_GROUP_ACTIVE.store(false,std::sync::atomic::Ordering::Release);}
}

fn validate_keys(keys: &BTreeSet<String>) -> Result<()> {
    ensure!(
        keys.len() <= MAX_SCOPE_KEYS,
        "too many live collection keys"
    );
    ensure!(
        keys.iter().all(|k| !k.is_empty()
            && k.len() <= MAX_SCOPE_KEY_BYTES
            && !k.chars().any(char::is_control)),
        "invalid live collection key"
    );
    Ok(())
}

/// Bind a single SQLite snapshot to the committed native generation and
/// physical library root. Full-text pending work is not a metadata gap,
/// but an authority warning or unsealed public projection denies use.
fn committed(db: &Connection, root: &Path) -> Result<(String, String)> {
    let g = generation(db)?;
    ensure!(
        !g.dirty && public_metadata::ready(db)?,
        "scope projection unavailable"
    );
    ensure!(
        g.warnings
            .iter()
            .all(|w| is_verified_derived_epub_warning(w)
                || source_coverage::is_verified_derived_warning(w)),
        "scope authority projection requires reconciliation"
    );
    let marker = read_marker(root)?;
    ensure!(
        marker.format == 1
            && marker.generation == g.generation
            && marker.units_identity == stat_identity(&root.join("units"), true)?,
        "scope native generation marker differs"
    );
    Ok((g.generation, stat_identity(root, true)?))
}

/// Read against one snapshot, then obtain a fresh view on the same
/// connection. A commit/dirty transition or directory replacement while
/// native manifests were being read denies the entire prepared result.
/// The caller still must validate current grant/root/organization at
/// release; no filesystem/SQLite read can lock a future response forever.
fn exact_snapshot<T>(root: &Path, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    exact_snapshot_with_identity(root, |db,_| read(db))
}

fn exact_snapshot_with_identity<T>(root: &Path, read: impl FnOnce(&Connection, &str) -> Result<T>) -> Result<T> {
    let db = read_only_db(root)?;
    let (result, before) = with_search_snapshot(&db, |db| {
        let before = committed(db, root)?;
        Ok((read(db, &before.1)?, before))
    })?;
    ensure!(
        committed(&db, root)? == before,
        "scope generation changed during verification"
    );
    Ok(result)
}

#[derive(Debug)]
struct Candidate {
    id: String,
    title: String,
    revision: u64,
    sha: String,
}
fn candidate(row: &rusqlite::Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: row.get(0)?,
        title: row.get(1)?,
        revision: row.get(2)?,
        sha: row.get(3)?,
    })
}
/// Resolve the bounded requested pairs in caller order in one exact sealed
/// snapshot. Both actual paired 10k diagnostics favor the prepared median;
/// the batch tail benefit was not reproduced. Prepared is now default,
/// and batch is only an explicitly selected experiment.
const BATCH_PREFILTER_MIN_IDS:usize=32;
fn exact_candidates(db:&Connection, expected:&[(String,u64)], keys:Option<&BTreeSet<String>>) -> Result<Vec<Candidate>> {
    exact_candidates_mode(db,expected,keys,expected.len()>=BATCH_PREFILTER_MIN_IDS && std::env::var_os("LIT_SCOPE_SQL_BATCH").as_deref()==Some(std::ffi::OsStr::new("1")))
}
fn exact_candidates_mode(db:&Connection, expected:&[(String,u64)], keys:Option<&BTreeSet<String>>, batch:bool) -> Result<Vec<Candidate>> {
    ensure!(expected.len()<=MAX_WITNESSES,"scope witness item limit exceeded");
    let keys=keys.map(serde_json::to_string).transpose()?;
    let mut out=Vec::with_capacity(expected.len());
    let mut bytes=0usize;
    let mut accept=|c:Candidate,id:&str,rev:u64|->Result<()>{
        ensure!(c.id==id && c.revision==rev,"scope witness projection absent or changed");
        bytes=bytes.checked_add(c.title.len()).context("scope witness title count overflow")?;
        ensure!(bytes<=MAX_BATCH_BYTES,"scope witness title limit exceeded");
        out.push(c);
        Ok(())
    };
    if !batch {
        let mut q=db.prepare("SELECT i.id,i.title,i.revision,p.manifest_sha256 FROM items i JOIN public_metadata_items p ON p.unit_id=i.id AND p.revision=i.revision JOIN unit_projection u ON u.id=i.id AND u.revision=i.revision AND u.manifest_sha256=p.manifest_sha256 WHERE i.id=?1 AND i.revision=?2 AND (?3 IS NULL OR EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=p.unit_id AND cm.raw_key IN (SELECT value FROM json_each(?3))))")?;
        for (id,rev) in expected {
            let mut rows=q.query(params![id,rev,keys])?;
            accept(candidate(rows.next()?.context("scope witness projection absent or changed")?)?,id,*rev)?;
            ensure!(rows.next()?.is_none(),"duplicate scope witness projection");
        }
        return Ok(out);
    }
    // CROSS JOIN begins with at-most-100 bounded JSON tuples rather than
    // an unordered scan; exact cardinality and row identities remain checked.
    let pairs=serde_json::to_string(expected)?;
    let mut q=db.prepare("SELECT i.id,i.title,i.revision,p.manifest_sha256 FROM json_each(?1) e CROSS JOIN items i ON i.id=json_extract(e.value,'$[0]') AND i.revision=json_extract(e.value,'$[1]') CROSS JOIN public_metadata_items p ON p.unit_id=i.id AND p.revision=i.revision CROSS JOIN unit_projection u ON u.id=i.id AND u.revision=i.revision AND u.manifest_sha256=p.manifest_sha256 WHERE (?2 IS NULL OR EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=p.unit_id AND cm.raw_key IN (SELECT value FROM json_each(?2)))) ORDER BY CAST(e.key AS INTEGER)")?;
    let mut rows=q.query(params![pairs,keys])?;
    for (id,rev) in expected {
        accept(candidate(rows.next()?.context("scope witness projection absent or changed")?)?,id,*rev)?;
    }
    ensure!(rows.next()?.is_none(),"duplicate scope witness projection");
    Ok(out)
}
fn read_exact(
    root: &Path,
    c: &Candidate,
    keys: Option<&BTreeSet<String>>,
) -> Result<(UnitManifest, usize)> {
    validate_id(&c.id)?;
    import_recovery::guard_unit(root,&c.id)?;
    let unit = root.join("units").join(&c.id);
    // Same authoritative current-head checks as load_current_digest(None).
    // Require exact committed digest before returning any content, and
    // count raw manifest bytes without a second costly serialization.
    let (m, sha, bytes) = if unit_pack::is_packed(&unit) {
        unit_pack::current_manifest(&unit, &c.id)?
    } else {
        ensure!(read_header(&unit)?.id == c.id, "scope unit header mismatch");
        let revision = *revisions(&unit)?.last().context("missing scope revision")?;
        ensure!(revision == c.revision, "scope unit revision changed");
        let bytes = read_unit_bytes(&unit, &revision_path(revision), MAX_JSON_BYTES)?;
        let sha = hex::encode(Sha256::digest(&bytes));
        let m: UnitManifest = serde_json::from_slice(&bytes)?;
        validate_manifest(&m)?;
        (m, sha, bytes.len())
    };
    check_candidate(c, &m, &sha, keys)?;
    Ok((m, bytes))
}

fn check_candidate(c: &Candidate, m: &UnitManifest, sha: &str, keys: Option<&BTreeSet<String>>) -> Result<()> {
    ensure!(sha == c.sha, "scope unit manifest digest differs");
    ensure!(
        m.id == c.id && m.revision == c.revision && m.title == c.title && !m.deleted,
        "scope unit identity changed"
    );
    if let Some(keys) = keys {
        ensure!(
            m.metadata.collections.iter().any(|key| keys.contains(key)),
            "scope membership changed"
        );
    }
    Ok(())
}

/// Fresh, bounded genesis-only proofs in a worker group. All candidates
/// were already resolved against the same authorized SQLite snapshot.
/// No global cache or proof is shared across audit/response boundaries.
/// Non-genesis/large/extra-record/torn-tail packs take the serial reader.
/// The existing initial metadata reader limits each decompressed frame to
/// 4 MiB and validates both opened handles, records and the receipt chain.
fn initial_batch(
    root: &Path, candidates: &[Candidate], keys: Option<&BTreeSet<String>>,
) -> Result<(Vec<Option<unit_pack::InitialMetadataProof>>, usize)> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Legacy optional fallback threshold is unchanged. The visible initial
    // and opaque late paths impose their own measured large-only threshold.
    const MIN_PARALLEL: usize = 16;
    if candidates.iter().filter(|c| c.revision == 1).count() < MIN_PARALLEL {
        return Ok(((0..candidates.len()).map(|_| None).collect(), 0));
    }
    let Some(_slot)=ProofGroupSlot::acquire() else {
        return Ok(((0..candidates.len()).map(|_| None).collect(), 0));
    };
    let total = AtomicUsize::new(0);
    let proofs = std::thread::scope(|scope| -> Result<_> {
        let mut jobs = Vec::new();
        // Contiguous partitions preserve caller order without a sort. At
        // most four fresh bounded frame decodes are in flight simultaneously.
        for chunk in candidates.chunks(candidates.len().div_ceil(parallel_workers(candidates.len()))) {
            let total = &total;
            jobs.push(scope.spawn(move || -> Result<Vec<_>> {
                let mut proofs = Vec::with_capacity(chunk.len());
                for c in chunk {
                    let proof = if c.revision == 1 {
                        let unit = root.join("units").join(&c.id);
                        unit_pack::try_initial_metadata(&unit, &c.id)?
                    } else { None };
                    if let Some(p) = &proof {
                        check_candidate(c, &p.manifest, &p.digest, keys)?;
                        // Bounded atomic reservation; compatible with older supported
                        // Rust versions and newer toolchains alike.
                        let mut old = total.load(Ordering::Acquire);
                        loop {
                            let next = old.checked_add(p.manifest_bytes)
                                .filter(|n| *n <= MAX_BATCH_BYTES)
                                .ok_or_else(|| anyhow!("scope witness byte limit exceeded"))?;
                            match total.compare_exchange_weak(old, next, Ordering::AcqRel, Ordering::Acquire) {
                                Ok(_) => break,
                                Err(actual) => old = actual,
                            }
                        }
                    }
                    proofs.push(proof);
                }
                Ok(proofs)
            }));
        }
        let mut proofs = Vec::with_capacity(candidates.len());
        for j in jobs {
            proofs.extend(j.join().map_err(|_| anyhow!("scope witness worker panicked"))??);
        }
        Ok(proofs)
    })?;
    Ok((proofs, total.into_inner()))
}

/// Initial visible-page acceleration uses the same bounded process-wide
/// worker group as release verification. The caller already selected rows
/// from a sealed snapshot and prechecked all requested IDs; this helper
/// independently binds every candidate revision to its exact stored SHA.
/// It returns no content until the caller checks the public payload against
/// the freshly decoded manifest and performs all ordinary physical guards.
pub(super) fn initial_public_batch(db:&Connection,root:&Path,items:&[ItemSummary],keys:Option<&BTreeSet<String>>)
    ->Result<Vec<Option<unit_pack::InitialMetadataProof>>> {
    if items.len()>MAX_WITNESSES+1 || items.iter().filter(|i| i.revision==1).count()<parallel_min()
        || items.iter().try_fold(0usize, |sum,i| sum.checked_add(i.title.len())).is_none_or(|bytes|bytes>MAX_BATCH_BYTES) {
        return Ok(items.iter().map(|_| None).collect());
    }
    let mut q=db.prepare_cached("SELECT manifest_sha256 FROM public_metadata_items WHERE unit_id=?1 AND revision=?2")?;
    let candidates=items.iter().map(|i| {
        validate_id(&i.id)?;
        let sha=q.query_row(params![i.id,i.revision],|r|r.get(0))?;
        Ok(Candidate{id:i.id.clone(),title:i.title.clone(),revision:i.revision,sha})
    }).collect::<Result<Vec<_>>>()?;
    drop(q);
    let (proofs,_bytes)=initial_batch(root,&candidates,keys)?;
    Ok(proofs)
}

/// An opaque proof of a single returned metadata result. Created only
/// after exact visible-payload, authoritative manifest, digest and scope
/// validation. No caller-supplied digest or content can construct it.
pub struct CurrentManifestWitness {
    root: PathBuf,
    root_identity: String,
    id: String,
    revision:u64,
    title:String,
    digest:String,
    manifest_bytes:usize,
    keys:Option<BTreeSet<String>>,
    guard:unit_pack::InitialMetadataGuard,
}
impl CurrentManifestWitness {
    pub(super) fn new(root:&Path,root_identity:&str,m:&UnitManifest,digest:String,manifest_bytes:usize,guard:unit_pack::InitialMetadataGuard,
        keys:Option<&BTreeSet<String>>,approved:Option<&BTreeSet<String>>)->Result<Self>{
        ensure!(keys.is_some()==approved.is_some(),"incomplete witness scope");
        if let Some(keys)=keys{
            validate_keys(keys)?;
            ensure!(approved.unwrap().contains(&m.id) && m.metadata.collections.iter().any(|k|keys.contains(k)),"witness scope differs");
        }
        ensure!(m.revision==1 && !m.deleted,"ineligible metadata witness");
        Ok(Self{root:root.to_owned(),root_identity:root_identity.to_owned(),id:m.id.clone(),revision:m.revision,title:m.title.clone(),digest,manifest_bytes,keys:keys.cloned(),guard})
    }
    pub fn id(&self)->&str{&self.id}
    pub fn revision(&self)->u64{self.revision}
    pub fn title(&self)->&str{&self.title}
    pub(super) fn check_guard(&self)->Result<()>{ self.guard.check() }
}

/// A late proof never trusts the original digest without re-reading the
/// exact physical record and checking the original and fresh identities.
/// The union verifier already bounded all witness bytes plus fallback bytes
/// and bound every expected digest to its sealed current projection.
fn late_witness_group(witnesses:&[CurrentManifestWitness],parallel:bool)
    ->Result<(Vec<unit_pack::InitialMetadataGuard>,bool)>{
    if parallel&&witnesses.len()>=parallel_min() {
        if let Some(_slot)=ProofGroupSlot::acquire(){
            let fresh=std::thread::scope(|scope|->Result<Vec<_>>{
                let mut jobs=Vec::new();
                for chunk in witnesses.chunks(witnesses.len().div_ceil(parallel_workers(witnesses.len()))){
                    jobs.push(scope.spawn(move ||->Result<Vec<_>>{
                        chunk.iter().map(|w|w.guard.revalidate(&w.id,&w.digest)).collect()
                    }));
                }
                let mut fresh=Vec::with_capacity(witnesses.len());
                for j in jobs{fresh.extend(j.join().map_err(|_|anyhow!("scope witness worker panicked"))??);}
                Ok(fresh)
            })?;
            return Ok((fresh,true));
        }
    }
    Ok((witnesses.iter().map(|w|w.guard.revalidate(&w.id,&w.digest)).collect::<Result<Vec<_>>>()?,false))
}

impl LibraryReader {
    /// Resolve the union in one sealed snapshot. Ineligible fallbacks take
    /// the full authoritative parse; eligible proofs freshly hash and
    /// validate the exact original physical record. All candidates must be
    /// authorized before any native reads, and share one aggregate byte cap.
    pub fn revalidate_current_manifest_witnesses_and_fallback(&self,witnesses:&[CurrentManifestWitness],
        fallback:&[(String,u64)],approved_ids:Option<&BTreeSet<String>>,live_collection_keys:Option<&BTreeSet<String>>)->Result<()>{
        self.revalidate_current_manifest_witnesses_and_fallback_mode(witnesses,fallback,approved_ids,live_collection_keys,
            late_parallel_enabled())
    }
    fn revalidate_current_manifest_witnesses_and_fallback_mode(&self,witnesses:&[CurrentManifestWitness],
        fallback:&[(String,u64)],approved_ids:Option<&BTreeSet<String>>,live_collection_keys:Option<&BTreeSet<String>>,
        late_parallel:bool)->Result<()>{
        ensure!(witnesses.len().saturating_add(fallback.len())<=MAX_WITNESSES,"scope witness union limit exceeded");
        if witnesses.is_empty(){return self.load_many_exact(fallback,approved_ids,live_collection_keys).map(|_|())}
        ensure!(approved_ids.is_some()==live_collection_keys.is_some(),"incomplete witness scope");
        if let Some(keys)=live_collection_keys{validate_keys(keys)?;}
        let mut seen=BTreeSet::new();
        let mut expected=Vec::with_capacity(witnesses.len()+fallback.len());
        for (id,rev) in fallback {
            validate_id(id)?;
            ensure!(*rev>0 && seen.insert(id.as_str()) && approved_ids.is_none_or(|ids| ids.contains(id)),"invalid or unapproved fallback ID");
            expected.push((id.clone(),*rev));
        }
        let mut total=0usize;
        for w in witnesses {
            total=total.checked_add(w.manifest_bytes).context("witness byte overflow")?;
            ensure!(total<=MAX_BATCH_BYTES,"scope witness byte limit exceeded");
            ensure!(w.root==self.root && w.keys.as_ref()==live_collection_keys &&
                seen.insert(w.id()) && approved_ids.is_none_or(|ids|ids.contains(&w.id)), "metadata witness scope changed");
            expected.push((w.id.clone(),w.revision));
        }
        exact_snapshot_with_identity(&self.root,|db,root_identity|{
            for w in witnesses {ensure!(w.root_identity==root_identity,"metadata witness root changed");}
            let candidates=exact_candidates(db,&expected,live_collection_keys)?;
            let (fallback_candidates,proof_candidates)=candidates.split_at(fallback.len());
            for (w,c) in witnesses.iter().zip(proof_candidates) {
                ensure!(c.id==w.id && c.revision==w.revision && c.title==w.title && c.sha==w.digest,"witness projection differs");
            }
            // No duplicate full load of the eligible proofs. The already
            // validated raw length is bound by their exact manifest digest.
            let parallel=std::env::var_os("LIT_SCOPE_GENESIS_BATCH").is_some_and(|v| v=="1");
            let (fallback_proofs,parallel_bytes)=if parallel{
                initial_batch(&self.root,fallback_candidates,live_collection_keys)?
            }else{((0..fallback_candidates.len()).map(|_|None).collect(),0)};
            total=total.checked_add(parallel_bytes).context("scope witness byte count overflow")?;
            ensure!(total<=MAX_BATCH_BYTES,"scope witness byte limit exceeded");
            let mut fresh=Vec::with_capacity(expected.len());
            for (c,proof) in fallback_candidates.iter().zip(fallback_proofs) {
                if let Some(p)=proof{fresh.push(p.guard);continue;}
                let (_,bytes)=read_exact(&self.root,c,live_collection_keys)?;
                total=total.checked_add(bytes).context("scope witness byte count overflow")?;
                ensure!(total<=MAX_BATCH_BYTES,"scope witness byte limit exceeded");
            }
            let (late,_parallel_used)=late_witness_group(witnesses,late_parallel)?;
            fresh.extend(late);
            // This runs after all workers and ordinary fallbacks, before the
            // committed generation is freshly checked again.
            for guard in fresh {guard.check()?;}
            Ok(())
        })
    }
    /// Release the original exact manifest SHA and scope in one fresh
    /// committed generation, using the same union verifier without fallback.
    pub fn revalidate_current_manifest_witnesses(&self,witnesses:&[CurrentManifestWitness],
        approved_ids:Option<&BTreeSet<String>>,live_collection_keys:Option<&BTreeSet<String>>)->Result<()>{
        self.revalidate_current_manifest_witnesses_and_fallback(witnesses,&[],approved_ids,live_collection_keys)
    }
}

/// Host-only candidate cursor for the virtual research-result library root.
    /// The position is the last *examined candidate*, not the last accepted
    /// result; sparse pages must still advance. No write/attachment authority.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ResearchResultCandidateCursor {pub generation:String,pub after_id:String}
pub const MAX_RESEARCH_RESULT_CANDIDATES:usize=12;
const RESULT_CANDIDATE_SQL:&str="SELECT d.unit_id,i.title,d.revision,d.manifest_sha256,i.revision,p.revision,p.manifest_sha256,u.revision,u.manifest_sha256 FROM desktop_items d INDEXED BY desktop_type_order LEFT JOIN items i ON i.id=d.unit_id LEFT JOIN public_metadata_items p ON p.unit_id=d.unit_id LEFT JOIN unit_projection u ON u.id=d.unit_id WHERE d.type_missing=0 AND d.type_key=?1 AND d.unit_id>?2 ORDER BY d.unit_id LIMIT ?3";
pub struct ResearchResultCandidates {
    pub generation:String,pub manifests:Vec<UnitManifest>,pub next:Option<ResearchResultCandidateCursor>,
}
impl LibraryReader {
    /// Recheck the same committed metadata epoch before releasing a
    /// domain-validated candidate page. No whole-library reconstruction.
    pub fn research_result_candidate_generation(&self)->Result<String>{
        exact_snapshot(&self.root,|db|Ok(generation(db)?.generation))
    }
    /// The existing exact desktop type index is only a cheap candidate
    /// filter. Every returned manifest is independently checked against the
    /// current committed revision/digest; callers must additionally verify
    /// the complete research-result domain seal before displaying a result.
    pub fn read_research_result_candidates(&self,after:Option<&ResearchResultCandidateCursor>,limit:usize)->Result<ResearchResultCandidates>{
        ensure!((1..=MAX_RESEARCH_RESULT_CANDIDATES).contains(&limit),"Invalid result candidate limit");
        if let Some(c)=after{validate_id(&c.after_id)?;}
        exact_snapshot(&self.root,|db|{
            let g=generation(db)?.generation;
            let kind=RESEARCH_RESULT_ITEM_TYPE.to_lowercase();
            if let Some(c)=after{
                ensure!(c.generation==g,"Result candidate cursor stale");
                let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM desktop_items WHERE unit_id=?1 AND type_missing=0 AND type_key=?2)",params![c.after_id,kind],|row|row.get(0))?;
                ensure!(exists,"Result candidate position differs");
            }
            // LIMIT the indexed candidate stream before interpreting any
            // native manifests. Left joins detect instead of silently losing
            // a candidate whose committed projection witness is incomplete.
            let mut query=db.prepare_cached(RESULT_CANDIDATE_SQL)?;
            let mut rows=query.query(params![kind,after.map(|c|c.after_id.as_str()).unwrap_or(""),limit+1])?;
            let mut candidates=Vec::new();
            while let Some(row)=rows.next()? {
                let c=candidate(row)?;
                ensure!(row.get::<_,Option<u64>>(4)?==Some(c.revision)
                    &&row.get::<_,Option<u64>>(5)?==Some(c.revision)&&row.get::<_,Option<String>>(6)?.as_deref()==Some(c.sha.as_str())
                    &&row.get::<_,Option<u64>>(7)?==Some(c.revision)&&row.get::<_,Option<String>>(8)?.as_deref()==Some(c.sha.as_str()),
                    "Result candidate projection differs");
                candidates.push(c);
            }
            let more=candidates.len()>limit;
            candidates.truncate(limit);
            let next=if more{candidates.last().map(|c|ResearchResultCandidateCursor{generation:g.clone(),after_id:c.id.clone()})}else{None};
            let mut manifests=Vec::with_capacity(candidates.len());let mut total=0usize;
            for c in candidates{
                let (m,bytes)=read_exact(&self.root,&c,None)?;
                ensure!(m.metadata.item_type.as_deref().is_some_and(|x|x.trim().to_lowercase()==kind),"Result candidate type differs");
                total=total.checked_add(bytes).context("Result candidate byte count overflow")?;
                ensure!(total<=MAX_BATCH_BYTES,"Result candidate byte bound exceeded; request smaller page");
                manifests.push(m);
            }
            Ok(ResearchResultCandidates{generation:g,manifests,next})
        })
    }
}

impl LibraryReader {
    /// Already-authorized IDs only, in caller-supplied order. Every ID and
    /// exact expected revision is prevalidated before any native read. For
    /// restricted scope, the approved ID snapshot and current collection
    /// keys are both mandatory; membership is prefiltered in SQLite then
    /// checked in the actual current authoritative manifest.
    pub fn load_many_exact(
        &self,
        expected: &[(String, u64)],
        approved_ids: Option<&BTreeSet<String>>,
        live_collection_keys: Option<&BTreeSet<String>>,
    ) -> Result<Vec<UnitManifest>> {
        self.load_many_exact_mode(expected, approved_ids, live_collection_keys,
            std::env::var_os("LIT_SCOPE_GENESIS_BATCH").is_some_and(|v| v == "1"))
    }

    fn load_many_exact_mode(
        &self,
        expected: &[(String, u64)],
        approved_ids: Option<&BTreeSet<String>>,
        live_collection_keys: Option<&BTreeSet<String>>,
        parallel: bool,
    ) -> Result<Vec<UnitManifest>> {
        ensure!(
            expected.len() <= MAX_WITNESSES,
            "scope witness item limit exceeded"
        );
        ensure!(
            approved_ids.is_some() == live_collection_keys.is_some(),
            "scope witness needs both approved IDs and live keys"
        );
        if let Some(keys) = live_collection_keys {
            validate_keys(keys)?;
        }
        let mut seen = BTreeSet::new();
        for (id, rev) in expected {
            validate_id(id)?;
            ensure!(
                *rev > 0 && seen.insert(id),
                "invalid or duplicate scope witness"
            );
            ensure!(
                approved_ids.is_none_or(|ids| ids.contains(id)),
                "scope witness ID not approved"
            );
        }
        if expected.is_empty() {
            return Ok(Vec::new());
        }
        exact_snapshot(&self.root, |db| {
            let candidates=exact_candidates(db,expected,live_collection_keys)?;
            let (proofs, mut total) = if parallel {
                initial_batch(&self.root, &candidates, live_collection_keys)?
            } else {
                ((0..candidates.len()).map(|_| None).collect(), 0)
            };
            let mut manifests = Vec::with_capacity(candidates.len());
            let mut guards = Vec::new();
            for (c, proof) in candidates.into_iter().zip(proofs) {
                if let Some(proof) = proof {
                    guards.push(proof.guard);
                    manifests.push(proof.manifest);
                    continue;
                }
                let (m, bytes) = read_exact(&self.root, &c, live_collection_keys)?;
                total = total
                    .checked_add(bytes)
                    .context("scope witness byte count overflow")?;
                ensure!(
                    total <= MAX_BATCH_BYTES,
                    "scope witness byte limit exceeded"
                );
                manifests.push(m);
            }
            // Recheck every parallel result after any serial fallbacks; a
            // replacement/append during the batch invalidates the response.
            for guard in guards { guard.check()?; }
            Ok(manifests)
        })
    }

    /// Privileged native-consent snapshot only: never disclose a result to
    /// a remote client before approval. No transient index reconstruction.
    pub fn collection_approval_ids(
        &self,
        live_keys: &BTreeSet<String>,
        max_items: usize,
    ) -> Result<BTreeSet<String>> {
        self.collection_approval_ids_with_progress(live_keys, max_items, |_, _| Ok(()))
    }

    /// Callback receives (verified, total) before any native candidate
    /// reads and after at most 100 candidates. An error cancels all work
    /// with no returned partial approval. Counts are native-only.
    pub fn collection_approval_ids_with_progress(
        &self,
        live_keys: &BTreeSet<String>,
        max_items: usize,
        mut progress: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<BTreeSet<String>> {
        validate_keys(live_keys)?;
        ensure!(
            (1..=MAX_SCOPE_ITEMS).contains(&max_items),
            "invalid collection approval item limit"
        );
        let keys = serde_json::to_string(live_keys)?;
        exact_snapshot(&self.root, |db| {
            // Count only up to the budget; use the same exact sealed
            // membership predicate for count and streaming query. Never
            // accumulate arbitrary-sized titles/manifests for the scope.
            const MEMBERSHIP: &str = "FROM (SELECT DISTINCT cm.unit_id FROM json_each(?1) k CROSS JOIN public_metadata_membership cm ON cm.raw_key=k.value) matched CROSS JOIN public_metadata_items p ON p.unit_id=matched.unit_id CROSS JOIN items i ON i.id=p.unit_id AND i.revision=p.revision CROSS JOIN unit_projection u ON u.id=i.id AND u.revision=i.revision AND u.manifest_sha256=p.manifest_sha256";
            let count_sql = format!("SELECT count(*) FROM (SELECT i.id {MEMBERSHIP} LIMIT ?2)");
            let total: usize =
                db.query_row(&count_sql, params![keys, max_items + 1], |r| r.get(0))?;
            ensure!(
                total <= max_items,
                "collection approval exceeds item budget"
            );
            progress(0, total)?;
            let sql = format!("SELECT i.id,i.title,i.revision,p.manifest_sha256 {MEMBERSHIP} ORDER BY i.id LIMIT ?2");
            let mut q = db.prepare(&sql)?;
            let mut rows = q.query(params![keys, max_items + 1])?;
            let mut result = BTreeSet::new();
            while let Some(row) = rows.next()? {
                let c = candidate(row)?;
                let (m, _) = read_exact(&self.root, &c, Some(live_keys))?;
                ensure!(
                    result.insert(m.id),
                    "duplicate collection approval candidate"
                );
                let verified = result.len();
                ensure!(verified <= total, "collection approval snapshot differs");
                if verified % 100 == 0 || verified == total {
                    progress(verified, total)?;
                }
            }
            ensure!(
                result.len() == total,
                "collection approval snapshot differs"
            );
            Ok(result)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn result_candidate_page_uses_type_index_exact_cursor_and_no_ordinary_scan()->Result<()>{
        let td=tempfile::tempdir()?;let root=td.path().join("library");let mut lib=Library::open(&root)?;
        for _ in 0..5{lib.create_with_metadata("Ordinary noncandidate",Metadata::default())?;}
        let mut expected=Vec::new();
        for _ in 0..3{expected.push(lib.create_with_metadata("Same title",Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),..Default::default()})?);}
        expected.sort();let reader=LibraryReader::open(&root)?;
        let first=reader.read_research_result_candidates(None,1)?;assert_eq!(first.manifests[0].id,expected[0]);assert!(!is_sealed_research_result(&first.manifests[0]));
        let after=first.next.context("candidate cursor")?;
        let second=reader.read_research_result_candidates(Some(&after),1)?;assert_eq!(second.manifests[0].id,expected[1]);
        let last=reader.read_research_result_candidates(second.next.as_ref(),1)?;assert_eq!(last.manifests[0].id,expected[2]);assert!(last.next.is_none());
        let db=read_only_db(&root)?;
        let mut stmt=db.prepare(&format!("EXPLAIN QUERY PLAN {RESULT_CANDIDATE_SQL}"))?;
        let plan=stmt.query_map(params!["researchresult","",2],|r|r.get::<_,String>(3))?.collect::<rusqlite::Result<Vec<_>>>()?;
        assert!(plan.iter().any(|x|x.contains("SEARCH d USING INDEX desktop_type_order")), "{plan:?}");
        assert!(!plan.iter().any(|x|x.contains("SCAN d")), "{plan:?}");drop(stmt);drop(db);
        let mut wrong=after.clone();wrong.after_id=Uuid::new_v4().to_string();assert!(reader.read_research_result_candidates(Some(&wrong),1).is_err());
        lib.create_with_metadata("Generation changed",Metadata::default())?;
        assert_ne!(reader.research_result_candidate_generation()?,after.generation);assert!(reader.read_research_result_candidates(Some(&after),1).is_err());
        assert!(reader.read_research_result_candidates(None,MAX_RESEARCH_RESULT_CANDIDATES+1).is_err());
        Ok(())
    }


    #[test]
    fn current_manifest_witness_exact_release_and_replacement_faults()->Result<()>{
        let td=tempfile::tempdir()?;
        let root=td.path().join("library");
        let mut lib=Library::open(&root)?;
        let a=lib.create_with_metadata("Witness alpha",meta("Live"))?;
        let b=lib.create_with_metadata("Witness beta",meta("Live"))?;
        let c=lib.create_with_metadata("Witness gamma",meta("Live"))?;
        lib.add_note(&c,"full reader fallback")?;
        let reader=LibraryReader::open(&root)?;
        let approved=BTreeSet::from([a.clone(),b.clone(),c.clone()]);
        let keys=BTreeSet::from(["Live".to_owned()]);
        let ids=approved.iter().cloned().collect::<Vec<_>>();
        let live=keys.iter().cloned().collect::<Vec<_>>();
        let get=||->Result<Vec<CurrentManifestWitness>>{
            let (page,map)=reader.search_page_visible_metadata_scoped_with_witness("Witness",None,100,Some(&live),Some(&ids))?;
            assert_eq!(page.items.len(),3);
            assert_eq!(map.len(),2);
            assert!(!map.contains_key(&c));
            Ok(map.into_values().collect())
        };
        let w=get()?;
        let check=|w:&[CurrentManifestWitness]|reader.revalidate_current_manifest_witnesses(w,Some(&approved),Some(&keys));
        check(&w)?;
        reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(c.clone(),2)],Some(&approved),Some(&keys))?;
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(a.clone(),1)],Some(&approved),Some(&keys)).is_err());
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(c.clone(),1)],Some(&approved),Some(&keys)).is_err());
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(c.clone(),2)],Some(&BTreeSet::from([a.clone(),b.clone()])),Some(&keys)).is_err());
        // Same single union cap includes actual fallback bytes, even where
        // every proof fits individually. Mutate only the private test witness.
        let mut oversized=get()?;
        let others=oversized.iter().skip(1).map(|w|w.manifest_bytes).sum::<usize>();
        oversized[0].manifest_bytes=MAX_BATCH_BYTES-others;
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&oversized,&[(c.clone(),2)],Some(&approved),Some(&keys)).unwrap_err().to_string().contains("byte limit exceeded"));
        assert!(reader.revalidate_current_manifest_witnesses(&w,Some(&BTreeSet::from([a.clone()])),Some(&keys)).is_err());
        assert!(reader.revalidate_current_manifest_witnesses(&w,Some(&approved),Some(&BTreeSet::from(["Other".into()]))).is_err());
        assert!(reader.revalidate_current_manifest_witnesses(&w,None,None).is_err());
        let unit=root.join("units").join(&a);
        let pack=unit.join(unit_pack::UNIT_META_FILE);
        let head=unit.join(unit_pack::UNIT_HEAD_FILE);
        let original=fs::read(&pack)?;
        let original_head=fs::read(&head)?;
        let mut damaged=original.clone();let n=damaged.len()-1;damaged[n]^=1;
        fs::write(&pack,damaged)?;
        assert!(check(&w).is_err());
        fs::write(&pack,&original)?;
        let w=get()?;
        fs::copy(root.join("units").join(&b).join(unit_pack::UNIT_META_FILE),&pack)?;
        fs::copy(root.join("units").join(&b).join(unit_pack::UNIT_HEAD_FILE),&head)?;
        assert!(check(&w).is_err());
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(c.clone(),2)],Some(&approved),Some(&keys)).is_err());
        fs::write(&pack,&original)?;fs::write(&head,&original_head)?;
        let w=get()?;
        // Valid same-ID same-revision coherent rewrite, not only corrupt
        // checksum or another ID. Even a freshly read changed guard cannot
        // validate the earlier digest.
        let replacement=td.path().join("replacement");fs::create_dir(&replacement)?;
        let old_sha=unit_pack::try_initial_metadata(&unit,&a)?.unwrap().digest;
        let mut changed=reader.load(&a)?;changed.title="Different same revision".into();
        unit_pack::initialize_metadata_first(&replacement,&changed,unit_pack::serialize_manifest(&changed)?)?;
        fs::copy(replacement.join(unit_pack::UNIT_META_FILE),&pack)?;
        fs::copy(replacement.join(unit_pack::UNIT_HEAD_FILE),&head)?;
        let changed_proof=unit_pack::try_initial_metadata(&unit,&a)?.unwrap();
        assert_eq!(changed_proof.manifest,changed);
        assert!(changed_proof.guard.revalidate(&a,&old_sha).is_err());
        assert!(check(&w).is_err());
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback(&w,&[(c.clone(),2)],Some(&approved),Some(&keys)).is_err());
        fs::write(&pack,&original)?;fs::write(&head,&original_head)?;
        let w=get()?;
        #[cfg(unix)]
        {
            let renamed=unit.join("meta.saved");fs::rename(&pack,&renamed)?;
            std::os::unix::fs::symlink(&renamed,&pack)?;
            assert!(check(&w).is_err());
            fs::remove_file(&pack)?;fs::rename(&renamed,&pack)?;
        }
        let w=get()?;
        lib.set_metadata(&a,meta("Other"))?;
        assert!(check(&w).is_err());
        Ok(())
    }
    #[test]
    fn large_parallel_setting_defaults_on_and_has_explicit_disable() {
        use std::ffi::OsStr;
        // Test configuration parsing without mutating the process-wide
        // environment while other verification tests run concurrently.
        assert!(large_parallel_enabled(None));
        assert!(large_parallel_enabled(Some(OsStr::new("1"))));
        for invalid_or_disabled in ["0","", "false","yes"," 1"] {
            assert!(!large_parallel_enabled(Some(OsStr::new(invalid_or_disabled))));
        }
    }
    #[test]
    fn bounded_parallel_genesis_exact_order_and_fail_closed() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let mut expected = Vec::new();
        for i in 0..70 {
            let id = lib.create_with_metadata(&format!("parallel fixture {i:02}"), meta("Live"))?;
            expected.push((id, 1));
        }
        lib.add_note(&expected[69].0, "serial fallback revision two")?;
        expected[69].1 = 2;
        expected.reverse(); // caller order deliberately not title order
        let approved = expected.iter().map(|(id, _)| id.clone()).collect::<BTreeSet<_>>();
        let keys = BTreeSet::from(["Live".to_owned()]);
        let reader = LibraryReader::open(&root)?;
        let serial = || reader.load_many_exact_mode(&expected, Some(&approved), Some(&keys), false);
        let parallel = || reader.load_many_exact_mode(&expected, Some(&approved), Some(&keys), true);
        let exact = serial()?;
        assert_eq!(parallel()?, exact);
        assert_eq!(parallel()?, serial()?);
        // Observe the actual eligible branch, byte count and fallback, not
        // just an identical serial response when parallelism was disabled.
        let db = read_only_db(&root)?;
        let candidates = expected.iter().map(|(id, rev)| -> Result<Candidate> {
            Ok(db.query_row("SELECT i.id,i.title,i.revision,p.manifest_sha256 FROM items i JOIN public_metadata_items p ON p.unit_id=i.id WHERE i.id=?1 AND i.revision=?2", params![id, rev], candidate)?)
        }).collect::<Result<Vec<_>>>()?;
        // Compare both raw plans and adaptive selection with exact scoped
        // digest/title/revision identity in reversed caller order, on both
        // sides of the threshold. Neither plan may return a partial batch.
        let tuple=|v:Vec<Candidate>|v.into_iter().map(|c|(c.id,c.revision,c.title,c.sha)).collect::<Vec<_>>();
        for n in [11,31,32,40,63,64,70] {
            let pairs=&expected[..n];
            let old=tuple(exact_candidates_mode(&db,pairs,Some(&keys),false)?);
            let new=tuple(exact_candidates_mode(&db,pairs,Some(&keys),true)?);
            assert_eq!(old,new);
            assert_eq!(tuple(exact_candidates(&db,pairs,Some(&keys))?),old);
            assert_eq!(reader.load_many_exact_mode(pairs,Some(&approved),Some(&keys),false)?,exact[..n]);
            let mut changed=pairs.to_vec();changed[n-1].1+=1;
            for batch in [false,true] {
                assert!(exact_candidates_mode(&db,&changed,Some(&keys),batch).is_err());
                assert!(exact_candidates_mode(&db,pairs,Some(&BTreeSet::from(["Other".into()])),batch).is_err());
            }
        }
        // Other tests now may exercise default-on large page verification.
        // A busy group always falls back correctly, but this specific test
        // must eventually observe the actual parallel implementation.
        fn retry_group(mut check:impl FnMut()->Result<bool>)->Result<()> {
            let deadline=std::time::Instant::now()+std::time::Duration::from_secs(10);
            while !check()? {
                ensure!(std::time::Instant::now()<deadline,"test worker slot stayed occupied");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(())
        }
        let mut observed=None;
        retry_group(|| {
            let result=initial_batch(&root,&candidates,Some(&keys))?;
            if result.0.iter().any(|p|p.is_some()) {observed=Some(result);Ok(true)} else {Ok(false)}
        })?;
        let (proofs,bytes)=observed.context("test never observed parallel initial group")?;
        assert_eq!(proofs.iter().filter(|p| p.is_some()).count(), 69);
        assert_eq!(bytes, proofs.iter().flatten().map(|p| p.manifest_bytes).sum::<usize>());
        assert!(proofs[0].is_none());
        for (c, p) in candidates.iter().zip(proofs) {
            if let Some(p) = p { p.guard.check()?; assert_eq!(read_exact(&root,c,Some(&keys))?, (p.manifest,p.manifest_bytes)); }
        }
        let approved_vec=approved.iter().cloned().collect::<Vec<_>>();
        let keys_vec=keys.iter().cloned().collect::<Vec<_>>();
        let initial=|parallel|public_metadata::search_with_witness_mode(&db,&root,"parallel fixture",None,69,Some(&keys_vec),Some(&approved_vec),true,parallel);
        let (serial_page,serial_proofs)=initial(false)?;
        let (parallel_page,parallel_proofs)=initial(true)?;
        let tuples=|p:ItemPage|p.items.into_iter().map(|i|(i.id,i.title,i.revision)).collect::<Vec<_>>();
        assert_eq!(tuples(serial_page),tuples(parallel_page));
        assert_eq!(serial_proofs.keys().collect::<Vec<_>>(),parallel_proofs.keys().collect::<Vec<_>>());
        assert_eq!(parallel_proofs.len(),69);
        let initial_candidates=reader.list_page_indexed_only(None,70)?.items;
        let mut observed=None;
        retry_group(|| {
            let result=initial_public_batch(&db,&root,&initial_candidates,Some(&keys))?;
            if result.iter().any(|p|p.is_some()) {observed=Some(result);Ok(true)} else {Ok(false)}
        })?;
        let actual=observed.context("test never observed parallel public group")?;
        assert_eq!(actual.iter().flatten().count(),69);
        for (i,p) in initial_candidates.iter().zip(actual) {
            if let Some(p)=p {assert_eq!(p.manifest.id,i.id);p.guard.check()?;}
        }
        // Below-threshold initial and late groups retain serial path. At
        // 69 witnesses the late group returns guards in caller order.
        TEST_MEDIUM_PARALLEL.with(|v|v.set(Some(false)));
        let small=initial_public_batch(&db,&root,&initial_candidates[..19],Some(&keys))?;
        assert!(small.iter().all(|p|p.is_none()));
        let witnesses=parallel_proofs.into_values().collect::<Vec<_>>();
        let (_,used)=late_witness_group(&witnesses[..63],true)?;
        assert!(!used);
        TEST_MEDIUM_PARALLEL.with(|v|v.set(Some(true)));
        let mut medium_initial=None;
        retry_group(|| {
            let p=initial_public_batch(&db,&root,&initial_candidates[..19],Some(&keys))?;
            if p.iter().any(|p|p.is_some()){medium_initial=Some(p);Ok(true)}else{Ok(false)}
        })?;
        let actual=medium_initial.context("expected actual medium initial group")?;
        assert!(actual.iter().flatten().count()>=18);
        for (i,p) in initial_candidates[..19].iter().zip(actual) {
            if let Some(p)=p{assert_eq!(p.manifest.id,i.id);p.guard.check()?;}
        }
        let mut medium=None;
        retry_group(|| {let (fresh,used)=late_witness_group(&witnesses[..19],true)?; if used {medium=Some(fresh);Ok(true)}else{Ok(false)}})?;
        for guard in medium.context("expected actual medium worker branch")?{guard.check()?;}
        TEST_MEDIUM_PARALLEL.with(|v|v.set(None));
        let mut observed=None;
        retry_group(|| {
            let (fresh,used)=late_witness_group(&witnesses,true)?;
            if used {observed=Some(fresh);Ok(true)} else {Ok(false)}
        })?;
        let fresh=observed.context("test never observed parallel late group")?;
        assert!(fresh.iter().zip(&witnesses).all(|(g,w)|g.signature_parts()==w.guard.signature_parts()));
        for g in fresh{g.check()?;}
        let late=||reader.revalidate_current_manifest_witnesses_and_fallback_mode(
            &witnesses,&[expected[0].clone()],Some(&approved),Some(&keys),true);
        late()?;
        let unauthorized=approved.iter().filter(|id|id.as_str()!=expected[1].0.as_str()).cloned().collect();
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback_mode(&witnesses,&[expected[0].clone()],Some(&unauthorized),Some(&keys),true).is_err());
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback_mode(&witnesses,&[expected[0].clone()],Some(&approved),Some(&BTreeSet::from(["Other".into()])),true).is_err());
        // Nested/concurrent optional groups use the same slot and take the
        // exact serial path while any group is active.
        {let mut slot=None;
         retry_group(||{slot=ProofGroupSlot::acquire();Ok(slot.is_some())})?;
         let _busy=slot.context("test could not acquire group slot")?;
         assert!(!late_witness_group(&witnesses,true)?.1);
         assert!(initial_public_batch(&db,&root,&initial_candidates,Some(&keys))?.iter().all(|p|p.is_none()));
        }
        let id = &expected[1].0;
        let unit = root.join("units").join(id);
        let path = unit.join(unit_pack::UNIT_META_FILE);
        let original = fs::read(&path)?;
        let mut damaged = original.clone();
        let last = damaged.len()-1;
        damaged[last] ^= 1;
        fs::write(&path, damaged)?;
        assert!(late().is_err());
        assert!(parallel().is_err());
        assert!(serial().is_err());
        assert!(initial(true).is_err());
        assert!(initial(false).is_err());
        fs::write(&path, &original)?;
        assert_eq!(parallel()?, exact);
        let fresh_witnesses=initial(true)?.1.into_values().collect::<Vec<_>>();
        let check_fresh=||reader.revalidate_current_manifest_witnesses_and_fallback_mode(
            &fresh_witnesses,&[expected[0].clone()],Some(&approved),Some(&keys),true);
        check_fresh()?;
        // Replace same-revision files by another valid unit: exact digest
        // and unit identity fail closed even though both packs decode.
        let other = root.join("units").join(&expected[2].0);
        let head = unit.join(unit_pack::UNIT_HEAD_FILE);
        let original_head = fs::read(&head)?;
        fs::copy(other.join(unit_pack::UNIT_META_FILE), &path)?;
        fs::copy(other.join(unit_pack::UNIT_HEAD_FILE), &head)?;
        assert!(check_fresh().is_err());
        assert!(parallel().is_err());
        fs::write(&path, &original)?;
        fs::write(&head, &original_head)?;
        assert_eq!(parallel()?, exact);
        // A valid same-identity, same-revision replacement must also fail.
        let fresh_witnesses=initial(true)?.1.into_values().collect::<Vec<_>>();
        let check_fresh=||reader.revalidate_current_manifest_witnesses_and_fallback_mode(
            &fresh_witnesses,&[expected[0].clone()],Some(&approved),Some(&keys),true);
        check_fresh()?;
        let replacement=td.path().join("replacement");fs::create_dir(&replacement)?;
        let mut changed=reader.load(id)?;changed.title="Different same revision".into();
        unit_pack::initialize_metadata_first(&replacement,&changed,unit_pack::serialize_manifest(&changed)?)?;
        fs::copy(replacement.join(unit_pack::UNIT_META_FILE),&path)?;
        fs::copy(replacement.join(unit_pack::UNIT_HEAD_FILE),&head)?;
        assert!(check_fresh().is_err());
        fs::write(&path,&original)?;fs::write(&head,&original_head)?;
        let fresh_witnesses=initial(true)?.1.into_values().collect::<Vec<_>>();
        lib.set_metadata(id, meta("Moved"))?;
        assert!(reader.revalidate_current_manifest_witnesses_and_fallback_mode(
            &fresh_witnesses,&[expected[0].clone()],Some(&approved),Some(&keys),true).is_err());
        assert!(parallel().is_err());
        assert!(serial().is_err());
        Ok(())
    }
    fn meta(collection: &str) -> Metadata {
        Metadata {
            collections: vec![collection.into()],
            ..Default::default()
        }
    }

    #[test]
    fn exact_batch_consent_native_scope_faults_and_concurrent_generation() -> Result<()> {
        let td = tempfile::tempdir()?;
        let mut source = Library::open(td.path().join("source"))?;
        let packed = source.create_with_metadata("研究 α", meta("Allowed"))?;
        let legacy = source.create_with_metadata("Legacy β", meta("Allowed"))?;
        let private = source.create_with_metadata("Private", meta("Other"))?;
        let legacy_dir = td.path().join("legacy");
        source.export_unit_directory(&legacy, &legacy_dir)?;
        let packed_archive = td.path().join("packed.lit");
        source.export_lit(&packed, &packed_archive)?;
        let private_archive = td.path().join("private.lit");
        source.export_lit(&private, &private_archive)?;
        let mut lib = Library::open(td.path().join("root"))?;
        lib.recover_unit(&legacy_dir)?;
        lib.import_lit(&packed_archive)?;
        lib.import_lit(&private_archive)?;
        assert!(!lib.is_unit_packed(&legacy)?);
        assert!(lib.is_unit_packed(&packed)?);
        let reader = LibraryReader::open(lib.root())?;
        let keys = BTreeSet::from(["Allowed".into()]);
        let approved = BTreeSet::from([legacy.clone(), packed.clone()]);
        let expected = vec![(packed.clone(), 1), (legacy.clone(), 1)];
        // Make unrelated authority unreadable without changing the units
        // directory identity. Scope enumeration must not touch it.
        let path = lib.unit_path(&private)?.join(UNIT_META_FILE);
        let original = fs::read(&path)?;
        fs::write(&path, b"not a valid native pack")?;
        let mut progress = vec![];
        assert_eq!(
            reader.collection_approval_ids_with_progress(&keys, 2, |done, total| {
                progress.push((done, total));
                Ok(())
            })?,
            approved
        );
        assert_eq!(progress, vec![(0, 2), (2, 2)]);
        let results = reader.load_many_exact(&expected, Some(&approved), Some(&keys))?;
        assert_eq!(
            results.iter().map(|m| m.id.clone()).collect::<Vec<_>>(),
            vec![packed.clone(), legacy.clone()]
        );
        assert_eq!(results[1], reader.load(&legacy)?);
        let unauthorized = vec![(packed.clone(), 1), (private.clone(), 1)];
        assert!(reader
            .load_many_exact(&unauthorized, Some(&approved), Some(&keys))
            .unwrap_err()
            .to_string()
            .contains("not approved"));
        let wider = BTreeSet::from([packed.clone(), legacy.clone(), private.clone()]);
        assert!(reader
            .load_many_exact(&unauthorized, Some(&wider), Some(&keys))
            .unwrap_err()
            .to_string()
            .contains("projection absent"));
        assert!(reader.collection_approval_ids(&keys, 1).is_err());
        assert!(reader
            .collection_approval_ids_with_progress(&keys, 2, |_, _| bail!("cancelled"))
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
        fs::write(&path, original)?;
        // Concurrent commit after the native witnesses are read cannot
        // release a stale batch/scope result from the old WAL snapshot.
        let changed = reader.collection_approval_ids_with_progress(&keys, 2, |done, _| {
            if done == 2 {
                lib.set_metadata(&legacy, meta("Moved"))?;
            }
            Ok(())
        });
        assert!(changed.is_err());
        assert!(reader
            .load_many_exact(&expected, Some(&approved), Some(&keys))
            .is_err());
        assert_eq!(
            reader.collection_approval_ids(&keys, 2)?,
            BTreeSet::from([packed.clone()])
        );
        assert!(reader
            .load_many_exact(&[(legacy.clone(), 2)], Some(&approved), Some(&keys))
            .is_err());
        // Dirty, forged membership, deleted units and dropped triggers fail closed.
        lib.db.execute(
            "UPDATE public_metadata_items SET collections_json='[]' WHERE unit_id=?1",
            [&packed],
        )?;
        assert!(reader.collection_approval_ids(&keys, 2).is_err());
        assert!(reader
            .load_many_exact(&[(packed.clone(), 1)], None, None)
            .is_err());
        lib.refresh_projection(true)?;
        assert_eq!(
            reader.collection_approval_ids(&keys, 2)?,
            BTreeSet::from([packed.clone()])
        );
        lib.delete(&packed)?;
        assert!(reader
            .load_many_exact(&[(packed.clone(), 1)], None, None)
            .is_err());
        assert!(reader.collection_approval_ids(&keys, 2)?.is_empty());
        lib.db
            .execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
        assert!(reader.collection_approval_ids(&keys, 2).is_err());
        Ok(())
    }

}
