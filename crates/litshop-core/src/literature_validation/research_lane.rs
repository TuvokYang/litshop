//! Host-driven official verification lane. Local automatic validation never
//! claims these jobs. A project has one bound persistent task, and at most
//! one in-flight batch for that task. No job spawns an agent or network call.
use super::*;
pub(super) const SCHEMA_SQL:&str="CREATE TABLE research_validation_actors(project TEXT PRIMARY KEY,task TEXT NOT NULL,generation INTEGER NOT NULL,attempt TEXT NOT NULL,epoch TEXT NOT NULL,coordinator_epoch TEXT NOT NULL,lease TEXT,until_ms INTEGER,CHECK((lease IS NULL)=(until_ms IS NULL))); CREATE TABLE research_validation_jobs(project TEXT NOT NULL,unit TEXT NOT NULL,revision INTEGER NOT NULL,sha TEXT NOT NULL,state TEXT NOT NULL,attempts INTEGER NOT NULL DEFAULT 0,due_ms INTEGER NOT NULL,lease TEXT,report TEXT,report_actor TEXT,updated_ms INTEGER NOT NULL,PRIMARY KEY(project,unit,revision,sha)); CREATE INDEX research_validation_due ON research_validation_jobs(project,state,due_ms);";
const MAX_ITEMS:usize=256;
const MAX_BATCH:usize=4;
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResearchValidationActor {
    pub project_id:String,pub project_generation:u64,pub task_id:String,pub attempt_id:String,
    pub session_epoch:String,pub coordinator_epoch:String,
}
impl ResearchValidationActor{fn validate(&self)->Result<()>{for id in [&self.project_id,&self.task_id,&self.attempt_id,&self.session_epoch,&self.coordinator_epoch]{validate_id(id)?;}ensure!(self.project_generation>0,"Missing research generation");Ok(())}}
#[derive(Clone,Debug)]
pub struct ResearchValidationItem{pub key:ValidationKey,pub state:ValidationState,pub report:Option<ValidationReport>,pub actor:Option<ResearchValidationActor>}
/// A trusted host implementation receives one batch. If using a model,
/// exactly one turn on the already-bound persistent verifier is allowed by
/// the host; no fresh session, per-item spawn or tool grant is implied.
/// Only independently observed/authorized source receipts may be returned;
/// model-authored URLs, hashes and assertions are not evidence. An absent
/// receipt is a legitimate Unverifiable result. The callback is cooperative.
pub trait ReviewedResearchBatchVerifier{
    fn verify_batch(&mut self,actor:&ResearchValidationActor,queries:&[CitationQuery],current:&dyn Fn()->bool)->Result<Vec<OfficialCitationEvidence>>;
}
/// Check a current exact committed key for use in an owner-reviewed scope.
pub fn research_validation_key(root:&Path,unit_id:&str,revision:u64)->Result<ValidationKey>{
    let reader=LibraryReader::open(root)?;let (m,key)=current_manifest(reader.root(),unit_id)?;
    ensure!(!m.deleted&&!is_sealed_research_result(&m)&&key.revision==revision,"Validation reference revision unavailable");Ok(key)
}
struct ExactReceipt(Option<OfficialCitationEvidence>);
impl ReviewedCitationVerifier for ExactReceipt{
    fn verify(&self,q:&CitationQuery,current:&dyn Fn()->bool)->Result<Option<OfficialCitationEvidence>>{ensure!(current(),"Validation stopped");ensure!(self.0.as_ref().is_none_or(|v|v.key==q.key),"Wrong evidence key");Ok(self.0.clone())}
}
fn actor_current(db:&Connection,a:&ResearchValidationActor,lease:&str,t:i64)->bool{
    db.query_row("SELECT 1 FROM research_validation_actors WHERE project=?1 AND task=?2 AND generation=?3 AND attempt=?4 AND epoch=?5 AND coordinator_epoch=?6 AND lease=?7 AND until_ms>?8",params![a.project_id,a.task_id,a.project_generation,a.attempt_id,a.session_epoch,a.coordinator_epoch,lease,t],|r|r.get::<_,u32>(0)).is_ok()
}
fn release_batch(db:&mut Connection,a:&ResearchValidationActor,lease:&str,failed:bool)->Result<()> {
    let t=now();let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if actor_current(&tx,a,lease,t){
        let paused:bool=tx.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get(0))?;let failed=failed&&!paused;
        if failed{let exhausted=encode_report(&terminal_unverified("reviewed_verifier_retry_limit"))?;tx.execute("UPDATE research_validation_jobs SET state='unverifiable',report=?4,lease=NULL,updated_ms=?3 WHERE project=?1 AND lease=?2 AND attempts>=?5",params![a.project_id,lease,t,exhausted,MAX_ATTEMPTS])?;}
        tx.execute("UPDATE research_validation_jobs SET state='pending',attempts=CASE WHEN ?4 THEN attempts ELSE MAX(0,attempts-1) END,due_ms=?3+CASE WHEN ?4 THEN 2000 ELSE 0 END,updated_ms=?3,lease=NULL WHERE project=?1 AND lease=?2",params![a.project_id,lease,t,failed])?;
        tx.execute("UPDATE research_validation_actors SET lease=NULL,until_ms=NULL WHERE project=?1 AND lease=?2",params![a.project_id,lease])?;
    }tx.commit()?;Ok(())
}
/// Durable local association work notification, independent of a live
/// Verifier. Only a trusted research-domain caller may supply exact attached
/// keys. This records pending work; it neither grants disclosure nor claims a
/// provider turn. A later renewed actor receives only its approved keys.
pub fn enqueue_research_validation(root:&Path,project:&str,keys:&[ValidationKey],current:&dyn Fn()->bool)->Result<usize>{
    validate_id(project)?;ensure!(keys.len()<=MAX_ITEMS&&current(),"Association scope unavailable");
    let root=LibraryReader::open(root)?.root().to_owned();let mut db=open_db(&root,true)?;
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;let t=now();let mut seen=BTreeSet::new();let mut inserted=0;
    for k in keys{validate_id(&k.unit_id)?;ensure!(k.revision>0&&digest(&k.manifest_sha256)&&seen.insert(&k.unit_id),"Invalid association validation key");
        ensure!(current(),"Association scope changed");if !current_key(&root,k){continue;}
        inserted+=tx.execute("INSERT OR IGNORE INTO research_validation_jobs(project,unit,revision,sha,state,due_ms,updated_ms) VALUES(?1,?2,?3,?4,'pending',?5,?5)",params![project,k.unit_id,k.revision,k.manifest_sha256,t])?;}
    ensure!(current(),"Association scope changed");tx.commit()?;Ok(inserted)
}
/// Trusted host port. Call only after an exact Coordinator/Verifier attempt
/// check and explicit owner-approved disclosure/route review. `current`
/// must revalidate that admission throughout; this core cannot grant it.
/// Scope sets contain only exact already linked references, no path or model
/// request. A failed turn is retried with same task; a stale task cannot
/// receive or publish evidence. Returns number durably completed, not claims.
pub fn claim_research_validation(root:&Path,actor:&ResearchValidationActor,approved_keys:&[ValidationKey],current:&dyn Fn()->bool)->Result<Option<ResearchValidationClaim>>{
    actor.validate()?;ensure!(approved_keys.len()<=MAX_ITEMS&&current(),"Unapproved research validation scope");
    let mut unique=BTreeSet::new();for k in approved_keys{ensure!(unique.insert(&k.unit_id)&&k.revision>0&&digest(&k.manifest_sha256),"Invalid or duplicate validation reference");validate_id(&k.unit_id)?;}
    let root=LibraryReader::open(root)?.root().to_owned();let mut db=open_db(&root,true)?;let t=now();let token=Uuid::new_v4().to_string();let mut claimed=vec![];
    {let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let prev=tx.query_row("SELECT task,lease,until_ms FROM research_validation_actors WHERE project=?1",[&actor.project_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<i64>>(2)?))).optional()?;
    if let Some((task,lease,until))=prev{ensure!(task==actor.task_id,"Project already has a different persistent verifier task");if until.is_some_and(|v|v>t){tx.commit()?;return Ok(None)}
        if let Some(old)=lease{let exhausted=encode_report(&terminal_unverified("reviewed_verifier_retry_limit"))?;tx.execute("UPDATE research_validation_jobs SET state='unverifiable',report=?4,lease=NULL,updated_ms=?3 WHERE project=?1 AND lease=?2 AND attempts>=?5",params![actor.project_id,old,t,exhausted,MAX_ATTEMPTS])?;tx.execute("UPDATE research_validation_jobs SET state='pending',lease=NULL,due_ms=?3,updated_ms=?3 WHERE project=?1 AND lease=?2",params![actor.project_id,old,t])?;}
    }
    let paused:bool=tx.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get(0))?;
    if paused{tx.commit()?;return Ok(None)}
    for k in approved_keys{if !current_key(&root,k){continue;}tx.execute("INSERT OR IGNORE INTO research_validation_jobs(project,unit,revision,sha,state,due_ms,updated_ms) VALUES(?1,?2,?3,?4,'pending',?5,?5)",params![actor.project_id,k.unit_id,k.revision,k.manifest_sha256,t])?;
        if claimed.len()<MAX_BATCH{let n=tx.execute("UPDATE research_validation_jobs SET state='running',attempts=attempts+1,lease=?5,updated_ms=?6,report_actor=?7 WHERE project=?1 AND unit=?2 AND revision=?3 AND sha=?4 AND state='pending' AND due_ms<=?6 AND attempts<?8",params![actor.project_id,k.unit_id,k.revision,k.manifest_sha256,token,t,serde_json::to_string(actor)?,MAX_ATTEMPTS])?;if n==1{claimed.push(k.clone());}}
    }
    if claimed.is_empty(){tx.commit()?;return Ok(None)}
    ensure!(current(),"Research verifier revoked before claim");
    tx.execute("INSERT INTO research_validation_actors(project,task,generation,attempt,epoch,coordinator_epoch,lease,until_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(project) DO UPDATE SET generation=excluded.generation,attempt=excluded.attempt,epoch=excluded.epoch,coordinator_epoch=excluded.coordinator_epoch,lease=excluded.lease,until_ms=excluded.until_ms",params![actor.project_id,actor.task_id,actor.project_generation,actor.attempt_id,actor.session_epoch,actor.coordinator_epoch,token,t.saturating_add(LEASE_MS)])?;
    tx.commit()?;}
    let mut claim=ResearchValidationClaim{root,actor:actor.clone(),token,keys:claimed,queries:vec![],released:false,wire_live:Arc::new(AtomicBool::new(true))};
    let result=(||->Result<Vec<CitationQuery>>{let mut queries=vec![];for k in &claim.keys{ensure!(claim.live_db(&db,current),"Research verifier revoked");let(m,key)=current_manifest(&claim.root,&k.unit_id)?;ensure!(!m.deleted&&key==*k,"Validation revision changed");queries.push(CitationQuery{key,fields:local_fields(&m)});}Ok(queries)})();
    match result{Ok(queries)=>{claim.queries=queries;Ok(Some(claim))},Err(e)=>{claim.release(current())?;Err(e)}}
}
/// Opaque durable claim; the scheduler can keep it across nonblocking
/// provider events without holding a SQLite transaction or opening a second
/// agent. Drop cooperatively releases a claim; process crash uses lease expiry.
pub struct ResearchValidationClaim{root:PathBuf,actor:ResearchValidationActor,token:String,keys:Vec<ValidationKey>,queries:Vec<CitationQuery>,released:bool,wire_live:Arc<AtomicBool>}
/// Read-only host witness for the already held exact batch. It cannot claim,
/// release, publish results, keep a dropped claim alive or expose its token.
pub struct ResearchValidationWireFence{
    root:PathBuf,actor:ResearchValidationActor,token:String,keys:Vec<ValidationKey>,live:Arc<AtomicBool>,
}
impl ResearchValidationWireFence{
    pub fn current(&self)->bool{
        self.live.load(Ordering::Acquire)&&open_db(&self.root,false).is_ok_and(|db|
            actor_current(&db,&self.actor,&self.token,now())
            &&db.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get::<_,bool>(0)).is_ok_and(|v|!v)
            &&self.keys.iter().all(|k|db.query_row("SELECT 1 FROM research_validation_jobs WHERE project=?1 AND unit=?2 AND revision=?3 AND sha=?4 AND state='running' AND lease=?5",
                params![self.actor.project_id,k.unit_id,k.revision,k.manifest_sha256,self.token],|r|r.get::<_,u32>(0)).is_ok()))
            &&self.live.load(Ordering::Acquire)
    }
    /// Final bounded physical metadata/manifest proof, at most four exact
    /// claimed keys. No original attachment read, network or SQLite write.
    pub fn sources_current(&self)->bool{
        self.current()&&self.keys.iter().all(|key|current_key(&self.root,key))&&self.current()
    }
}
impl ResearchValidationClaim{
    pub fn actor(&self)->&ResearchValidationActor{&self.actor}
    pub fn queries(&self)->&[CitationQuery]{&self.queries}
    pub fn wire_fence(&self)->ResearchValidationWireFence{
        ResearchValidationWireFence{root:self.root.clone(),actor:self.actor.clone(),token:self.token.clone(),keys:self.keys.clone(),live:self.wire_live.clone()}
    }
    /// Validate host connector receipts before any provider disclosure. An
    /// absent receipt is allowed; source-authentication is the caller's
    /// independently reviewed responsibility, not a model-supplied flag.
    pub fn validate_evidence(&self,evidence:&[OfficialCitationEvidence])->Result<()>{
        ensure!(evidence.len()<=self.keys.len(),"Too many receipts");let mut seen=BTreeSet::new();
        for v in evidence{ensure!(self.keys.contains(&v.key)&&seen.insert(&v.key.unit_id)&&bounded(&v.provider).is_some()&&v.url.len()<=MAX_METADATA_FIELD&&official_url(&v.url)&&digest(&v.receipt_sha256)&&v.retrieved_unix_ms>0&&v.retrieved_unix_ms<=now().saturating_add(60_000)&&checked_fields(&v.fields),"Invalid reviewed source receipt");}Ok(())
    }
    fn live_db(&self,db:&Connection,current:&dyn Fn()->bool)->bool{!self.released&&current()&&actor_current(db,&self.actor,&self.token,now())&&db.query_row("SELECT paused FROM validation_control WHERE singleton=1",[],|r|r.get::<_,bool>(0)).is_ok_and(|v|!v)}
    pub fn current(&self,guard:&dyn Fn()->bool)->bool{open_db(&self.root,false).is_ok_and(|db|self.live_db(&db,guard))}
    fn release(&mut self,failed:bool)->Result<()>{self.wire_live.store(false,Ordering::Release);if !self.released{let mut db=open_db(&self.root,true)?;release_batch(&mut db,&self.actor,&self.token,failed)?;self.released=true;}Ok(())}
    pub fn fail(mut self)->Result<()>{self.release(true)}
    pub fn finish(mut self,evidence:Vec<OfficialCitationEvidence>,current:&dyn Fn()->bool)->Result<usize>{
        self.wire_live.store(false,Ordering::Release);
        let result=(||->Result<usize>{
            self.validate_evidence(&evidence)?;let mut db=open_db(&self.root,true)?;
            let reports={let live=||self.live_db(&db,current);ensure!(live()&&evidence.len()<=self.keys.len(),"Invalid research verifier batch");
                let mut seen=BTreeSet::new();for e in &evidence{ensure!(self.keys.contains(&e.key)&&seen.insert(e.key.unit_id.clone()),"Unsolicited or duplicate receipt");}
                let mut out=vec![];for k in &self.keys{let(m,key)=current_manifest(&self.root,&k.unit_id)?;ensure!(key==*k&&live(),"Validation revision changed");let receipt=ExactReceipt(evidence.iter().find(|e|e.key==key).cloned());out.push((key.clone(),local_report(&self.root,&m,&key,Some(&receipt),&live)?));}out};
            let t=now();let tx=db.transaction_with_behavior(TransactionBehavior::Immediate)?;ensure!(self.live_db(&tx,current),"Research verifier revoked before commit");
            for (key,report) in &reports{ensure!(current_key(&self.root,key),"Validation revision changed before commit");ensure!(tx.execute("UPDATE research_validation_jobs SET state=?6,report=?7,lease=NULL,updated_ms=?8 WHERE project=?1 AND unit=?2 AND revision=?3 AND sha=?4 AND lease=?5 AND state='running'",params![self.actor.project_id,key.unit_id,key.revision,key.manifest_sha256,self.token,report.state.wire(),encode_report(report)?,t])?==1,"Stale research validation claim");}
            ensure!(self.live_db(&tx,current),"Research verifier revoked before commit");tx.execute("UPDATE research_validation_actors SET lease=NULL,until_ms=NULL WHERE project=?1 AND lease=?2",params![self.actor.project_id,self.token])?;tx.commit()?;Ok(reports.len())
        })();
        if result.is_ok(){self.released=true;}else{self.release(current())?;}result
    }
}
impl Drop for ResearchValidationClaim{fn drop(&mut self){let _=self.release(false);}}
/// Synchronous convenience wrapper for reviewed host adapters; the event
/// driven runner uses claim and finish without waiting for the provider.
pub fn drain_research_validation(root:&Path,actor:&ResearchValidationActor,approved_keys:&[ValidationKey],verifier:&mut dyn ReviewedResearchBatchVerifier,current:&dyn Fn()->bool)->Result<usize>{
    let Some(claim)=claim_research_validation(root,actor,approved_keys,current)? else{return Ok(0)};
    let evidence=verifier.verify_batch(actor,claim.queries(),&||claim.current(current));
    match evidence{Ok(evidence)=>claim.finish(evidence,current),Err(error)=>{if current(){claim.fail()?;}Err(error)}}
}
/// Scope-specific result projection, exact current revision only. Owner host
/// must restrict the supplied project and attached reference. No automatic
/// global official-status elevation or transfer to other projects.
pub fn research_validation_status(root:&Path,project:&str,key:&ValidationKey)->Result<Option<ResearchValidationItem>>{
    validate_id(project)?;let root=LibraryReader::open(root)?.root().to_owned();ensure!(current_key(&root,key),"Validation revision changed");
    match fs::symlink_metadata(root.join(DB)){Err(e)if e.kind()==io::ErrorKind::NotFound=>return Ok(None),Err(e)=>return Err(e.into()),Ok(_)=>{}}let db=open_db(&root,false)?;let version:i64=db.pragma_query_value(None,"user_version",|r|r.get(0))?;if version<2{return Ok(None)}
    let row=db.query_row("SELECT state,report,report_actor FROM research_validation_jobs WHERE project=?1 AND unit=?2 AND revision=?3 AND sha=?4",params![project,key.unit_id,key.revision,key.manifest_sha256],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
    let Some((state,report,actor))=row else{return Ok(None)};let state=ValidationState::parse(&state)?;let report=report.map(|s|->Result<ValidationReport>{ensure!(s.len()<=MAX_REPORT_BYTES,"Research validation report too large");let r:ValidationReport=serde_json::from_str(&s)?;ensure!(r.state==state,"Report state changed");Ok(r)}).transpose()?;
    let actor=actor.map(|s|->Result<ResearchValidationActor>{ensure!(s.len()<=1024,"Actor receipt too large");let a:ResearchValidationActor=serde_json::from_str(&s)?;a.validate()?;ensure!(a.project_id==project,"Wrong report actor");Ok(a)}).transpose()?;
    ensure!(current_key(&root,key),"Validation revision changed");Ok(Some(ResearchValidationItem{key:key.clone(),state,report,actor}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id()->String{Uuid::new_v4().to_string()}
    struct Fixture{calls:usize,expected:ResearchValidationActor}
    impl ReviewedResearchBatchVerifier for Fixture{
        fn verify_batch(&mut self,actor:&ResearchValidationActor,queries:&[CitationQuery],current:&dyn Fn()->bool)->Result<Vec<OfficialCitationEvidence>>{
            ensure!(actor==&self.expected&&current()&&queries.len()<=MAX_BATCH,"fixture actor mismatch");self.calls+=1;
            Ok(queries.iter().map(|q|OfficialCitationEvidence{key:q.key.clone(),provider:"trusted test-only source".into(),url:"https://fixture.invalid/article".into(),receipt_sha256:"ab".repeat(32),retrieved_unix_ms:now(),fields:q.fields.clone()}).collect())
        }
    }
    #[test]
    fn actual_batch_wire_fence_checks_exact_claim_pause_source_and_retirement()->Result<()> {
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;drop(lib.validation_worker.take());
        let unit=lib.create_with_metadata("Wire fixture",Metadata{doi:Some("10.1234/wire".into()),..Default::default()})?;
        let key=research_validation_key(lib.root(),&unit,lib.load(&unit)?.revision)?;
        let actor=ResearchValidationActor{project_id:id(),project_generation:1,task_id:id(),attempt_id:id(),session_epoch:id(),coordinator_epoch:id()};
        let claim=claim_research_validation(lib.root(),&actor,&[key.clone()],&||true)?.context("Missing exact batch")?;
        let fence=claim.wire_fence();
        assert!(fence.current()&&fence.sources_current());
        let db=open_db(lib.root(),true)?;
        db.execute("UPDATE validation_control SET paused=1 WHERE singleton=1",[])?;
        assert!(!fence.current()&&!fence.sources_current());
        db.execute("UPDATE validation_control SET paused=0 WHERE singleton=1",[])?;
        assert!(fence.sources_current());drop(db);
        let mut metadata=lib.load(&unit)?.metadata;metadata.publication=Some("Changed local metadata".into());
        lib.set_metadata(&unit,metadata)?;
        assert!(fence.current(),"SQL lease intact, but not source authority");
        assert!(!fence.sources_current());
        drop(claim);
        assert!(!fence.current()&&!fence.sources_current());
        // A fence cannot transfer authority to a fresh claim.
        let next=research_validation_key(lib.root(),&unit,lib.load(&unit)?.revision)?;
        let fresh=claim_research_validation(lib.root(),&actor,&[next],&||true)?.context("Missing fresh batch")?;
        assert!(fresh.wire_fence().sources_current());assert!(!fence.current());Ok(())
    }
    #[test]
    fn actual_shared_library_scope_batch_is_serial_and_same_actor_is_reused()->Result<()> {
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;drop(lib.validation_worker.take());
        let mut keys=vec![];for i in 0..5{let unit=lib.create_with_metadata(&format!("Fixture {i}"),Metadata{doi:Some(format!("10.1234/fixture{i}")),creators:vec!["A Author".into()],date:Some("2024".into()),publication:Some("Fixture Journal".into()),..Default::default()})?;let m=lib.load(&unit)?;keys.push(research_validation_key(lib.root(),&unit,m.revision)?);}
        let a=ResearchValidationActor{project_id:id(),project_generation:1,task_id:id(),attempt_id:id(),session_epoch:id(),coordinator_epoch:id()};
        let mut fixture=Fixture{calls:0,expected:a.clone()};let root=lib.root();assert_eq!(drain_research_validation(root,&a,&keys,&mut fixture,&||true)?,4);assert_eq!(fixture.calls,1);
        // A separate task may not claim the remaining project work.
        let mut other=a.clone();other.task_id=id();assert!(drain_research_validation(root,&other,&keys,&mut fixture,&||true).is_err());assert_eq!(fixture.calls,1);
        assert_eq!(drain_research_validation(root,&a,&keys,&mut fixture,&||true)?,1);assert_eq!(fixture.calls,2);
        assert_eq!(drain_research_validation(root,&a,&keys,&mut fixture,&||true)?,0);
        for key in &keys {let r=research_validation_status(root,&a.project_id,key)?.unwrap();assert_eq!(r.state,ValidationState::Verified);assert_eq!(r.actor,Some(a.clone()));assert!(research_validation_status(root,&id(),key)?.is_none());assert_eq!(lib.validation_status(&key.unit_id)?.unwrap().state,ValidationState::Pending);}
        // Opening another database connection cannot steal a live actor lease.
        let db=open_db(root,true)?;let token=id();db.execute("UPDATE research_validation_actors SET lease=?2,until_ms=?3 WHERE project=?1",params![a.project_id,token,now()+LEASE_MS])?;
        assert_eq!(drain_research_validation(root,&a,&keys,&mut fixture,&||true)?,0);assert_eq!(fixture.calls,2);
        Ok(())
    }
}
