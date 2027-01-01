//! Independently owner-reviewed DOI metadata connector for resident batches.
//! Only canonical DOI reaches the single selected fixed registry. No model
//! request, local files, full text, title/author query, auth or fallback.
use super::*;
use crate::{resident_associations::ResidentAssociationLease,study_project::{StudyProject,StudySnapshot},study_runner::ResidentValidationOffer};
use litshop_capture::{IdentifierProvider,ReviewedDoiRegistryReceipt,resolve_reviewed_doi_registry,literature_search::resolve_literature_route};
use litshop_core::{identifier::normalize_doi,literature_validation::{CitationFields,OfficialCitationEvidence,ResearchValidationActor,ValidationKey}};
use litshop_network::ResolvedRoute;
use std::collections::BTreeMap;
use std::sync::{mpsc,Weak};
const MAX_BATCH:usize=4;
const MAX_LEASE:Duration=Duration::from_secs(30*60);
type Key=(String,u64,String);
fn key(v:&ValidationKey)->Key{(v.unit_id.clone(),v.revision,v.manifest_sha256.clone())}
fn bounded(s:&str)->Option<String>{let s=s.trim();(!s.is_empty()&&s.len()<=512&&!s.chars().any(char::is_control)).then(||s.into())}
fn checked_fields(receipt:&ReviewedDoiRegistryReceipt)->CitationFields{
    let record=receipt.record();let m=&record.metadata;
    let authors=if receipt.complete_authors()&&m.creators.len()<=32&&m.creators.iter().map(|a|a.len()).sum::<usize>()<=2048{m.creators.iter().map(|a|bounded(a)).collect::<Option<Vec<_>>>().unwrap_or_default()}else{vec![]};
    CitationFields{doi:m.doi.as_deref().and_then(normalize_doi),title:bounded(&record.title),authors,year:receipt.exact_year(),publication:m.publication.as_deref().and_then(bounded),url:None}
}
fn official_receipt(key:&ValidationKey,expected_doi:&str,receipt:ReviewedDoiRegistryReceipt)->Result<OfficialCitationEvidence>{
    let fields=checked_fields(&receipt);ensure!(fields.doi.as_deref()==Some(expected_doi),"Official DOI receipt identity differs");
    Ok(OfficialCitationEvidence{key:key.clone(),provider:match receipt.provider(){IdentifierProvider::Crossref=>"Crossref",IdentifierProvider::Datacite=>"DataCite",_=>bail!("Unapproved DOI registry")}.into(),url:receipt.source_url().into(),receipt_sha256:receipt.response_sha256().into(),retrieved_unix_ms:receipt.retrieved_unix_ms(),fields})
}
/// Inert exact connector review shown alongside the resident task scope.
/// This is not a registry response, process launch or permission to search
/// arbitrary additional values. Explicit provider selection has no fallback.
pub struct DoiSourceReview{project:StudyProject,snapshot:StudySnapshot,association:ResidentAssociationLease,actor:ResearchValidationActor,route:ResolvedRoute,provider:IdentifierProvider,dois:BTreeMap<Key,String>,deadline:Instant}
impl DoiSourceReview{
    pub fn prepare(project:&StudyProject,snapshot:&StudySnapshot,reference_ids:&[String],actor:&ResearchValidationActor,provider:IdentifierProvider)->Result<Self>{
        Self::prepare_with_route(project,snapshot,reference_ids,actor,provider,resolve_literature_route()?)
    }
    fn prepare_with_route(project:&StudyProject,snapshot:&StudySnapshot,reference_ids:&[String],actor:&ResearchValidationActor,provider:IdentifierProvider,route:ResolvedRoute)->Result<Self>{
        ensure!(matches!(provider,IdentifierProvider::Crossref|IdentifierProvider::Datacite)&&actor.project_id==snapshot.id&&actor.project_generation==snapshot.generation&&project.try_snapshot()?==*snapshot,"Wrong resident DOI connector scope");
        let association=ResidentAssociationLease::prepare(project,snapshot,reference_ids,true)?;let reader=LibraryReader::open(project.bound_library())?;
        let mut dois=BTreeMap::new();for k in association.approved_keys(){let m=reader.load(&k.unit_id)?;ensure!(m.revision==k.revision&&!m.deleted,"DOI source revision changed");if let Some(doi)=m.metadata.doi.as_deref().and_then(normalize_doi){if doi.len()<=384{dois.insert(key(&k),doi);}}}
        ensure!(association.current(),"DOI scope changed during review");Ok(Self{project:project.clone(),snapshot:snapshot.clone(),association,actor:actor.clone(),route,provider,dois,deadline:Instant::now()+Duration::from_secs(300)})
    }
    pub fn provider(&self)->IdentifierProvider{self.provider}
    pub fn actor(&self)->&ResearchValidationActor{&self.actor}
    pub fn association_revision(&self)->&str{&self.association.revision().association_revision}
    pub fn route_summary(&self)->String{self.route.summary()}
    pub fn disclosure(&self)->&'static str{"Only the listed canonical DOI identifiers are disclosed to the selected registry; no file, title, author, project/task ID, API key or alternative provider is requested. The registry may record requests."}
    pub fn reviewed_dois(&self)->impl Iterator<Item=&str>{self.dois.values().map(String::as_str)}
    pub fn approve(self,approved:bool)->Result<Arc<DoiSourceLease>>{
        ensure!(approved&&Instant::now()<self.deadline&&self.association.current()&&resolve_literature_route().is_ok_and(|r|r==self.route),"Official DOI route or scope approval unavailable");
        Ok(Arc::new(DoiSourceLease{project:self.project,snapshot:self.snapshot,association:self.association,actor:self.actor,route:self.route,provider:self.provider,dois:self.dois,expires:Instant::now()+MAX_LEASE,revoked:AtomicBool::new(false),active:Mutex::new(None),cache:Mutex::new(BTreeMap::new())}))
    }
}
/// One reviewed resident scope and one worker per batch, never one model
/// Agent/Task per DOI. Cache stores trusted projected response or definitive
/// unavailable observation by exact source key; no raw response or secrets.
pub struct DoiSourceLease{project:StudyProject,snapshot:StudySnapshot,association:ResidentAssociationLease,actor:ResearchValidationActor,route:ResolvedRoute,provider:IdentifierProvider,dois:BTreeMap<Key,String>,expires:Instant,revoked:AtomicBool,active:Mutex<Option<Weak<AtomicBool>>>,cache:Mutex<BTreeMap<Key,Option<OfficialCitationEvidence>>>}
impl DoiSourceLease{
    pub fn actor(&self)->&ResearchValidationActor{&self.actor}
    pub fn provider(&self)->IdentifierProvider{self.provider}
    pub fn association_revision(&self)->&str{&self.association.revision().association_revision}
    pub fn current(&self)->bool{!self.revoked.load(Ordering::Acquire)&&Instant::now()<self.expires&&self.association.scope_current()&&self.project.try_snapshot().is_ok_and(|s|s==self.snapshot)&&resolve_literature_route().is_ok_and(|r|r==self.route)}
    pub fn revoke(&self){self.revoked.store(true,Ordering::Release);self.association.revoke();if let Ok(active)=self.active.lock(){if let Some(cancel)=active.as_ref().and_then(Weak::upgrade){cancel.store(true,Ordering::Release)}}}
    /// Prepare a single asynchronous lookup for the exact actor+batch. The
    /// caller may use `current()` as the driver source-route guard. A missing
    /// DOI or selected registry miss returns no evidence, never fabricated
    /// verification. Network is executed only here after explicit approval.
    pub fn start_batch(self:&Arc<Self>,offer:ResidentValidationOffer)->Result<DoiSourceJob>{
        ensure!(self.current()&&offer.actor==self.actor&&!offer.queries.is_empty()&&offer.queries.len()<=MAX_BATCH,"Stale or foreign DOI batch");
        let approved=self.association.approved_keys();let mut seen=BTreeSet::new();
        for q in &offer.queries{let k=key(&q.key);ensure!(approved.contains(&q.key)&&seen.insert(k.clone()),"Unreviewed DOI work item");let doi=q.fields.doi.as_deref().and_then(normalize_doi);ensure!(self.dois.get(&k).is_none_or(|v|doi.as_ref()==Some(v)),"DOI differs from reviewed unit");}
        let cancel=Arc::new(AtomicBool::new(false));let mut active=self.active.lock().map_err(|_|anyhow!("DOI worker unavailable"))?;
        ensure!(active.as_ref().and_then(Weak::upgrade).is_none(),"A DOI batch is already in flight");*active=Some(Arc::downgrade(&cancel));drop(active);
        let worker=self.clone();let worker_cancel=cancel.clone();let(tx,rx)=mpsc::sync_channel(1);let ticket=offer.ticket.clone();
        let join=std::thread::Builder::new().name("reviewed-doi-source".into()).spawn(move||{
            let result=(||->Result<Vec<OfficialCitationEvidence>>{let live=||worker.current()&&!worker_cancel.load(Ordering::Acquire);let mut out=vec![];
                for q in offer.queries{ensure!(live(),"DOI review revoked");let k=key(&q.key);let Some(doi)=worker.dois.get(&k)else{continue};
                    if let Some(cached)=worker.cache.lock().map_err(|_|anyhow!("DOI cache unavailable"))?.get(&k).cloned(){if let Some(v)=cached{out.push(v);}continue;}
                    // Check exact current bytes again before any external query.
                    ensure!(litshop_core::literature_validation::research_validation_key(worker.project.bound_library(),&q.key.unit_id,q.key.revision).is_ok_and(|v|v==q.key)&&live(),"DOI unit changed");
                    let data=resolve_reviewed_doi_registry(doi,worker.provider,&worker.route,&worker_cancel).and_then(|r|official_receipt(&q.key,doi,r)).ok();
                    ensure!(live(),"DOI review revoked during request");worker.cache.lock().map_err(|_|anyhow!("DOI cache unavailable"))?.insert(k,data.clone());if let Some(v)=data{out.push(v);}
                }ensure!(live(),"DOI review revoked before release");Ok(out)})();let _=tx.send(result);
        })?;
        Ok(DoiSourceJob{ticket,lease:self.clone(),cancel,rx,join:Some(join)})
    }
}
/// Nonblocking source-event worker. Dropping or cancelling requests stop;
/// an in-flight blocking HTTPS operation is bounded by transport timeout.
/// A new batch cannot start while the old owned job remains live.
pub struct DoiSourceJob{ticket:String,lease:Arc<DoiSourceLease>,cancel:Arc<AtomicBool>,rx:mpsc::Receiver<Result<Vec<OfficialCitationEvidence>>>,join:Option<std::thread::JoinHandle<()>>}
impl DoiSourceJob{
    pub fn ticket(&self)->&str{&self.ticket}
    pub fn cancel(&self){self.cancel.store(true,Ordering::Release);}
    pub fn poll(&mut self)->Result<Option<Vec<OfficialCitationEvidence>>>{
        if !self.lease.current(){self.cancel();}
        match self.rx.try_recv(){Ok(result)=>{if let Some(j)=self.join.take(){j.join().map_err(|_|anyhow!("DOI source worker unavailable"))?;}
            if let Ok(mut active)=self.lease.active.lock(){if active.as_ref().and_then(Weak::upgrade).is_some_and(|c|Arc::ptr_eq(&c,&self.cancel)){*active=None;}}
            ensure!(self.lease.current()&&!self.cancel.load(Ordering::Acquire),"DOI review revoked before publication");result.map(Some)},Err(mpsc::TryRecvError::Empty)=>Ok(None),Err(mpsc::TryRecvError::Disconnected)=>bail!("DOI source worker unavailable")}
    }
}
impl Drop for DoiSourceJob{fn drop(&mut self){self.cancel();}}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::Metadata;
    use crate::study_project::LiteratureSnapshot;
    #[test]
    fn inert_exact_doi_source_review_rejects_missing_approval_and_foreign_project()->Result<()> {
        let td=tempfile::tempdir()?;let mut library=Library::open(td.path().join("library"))?;let project=StudyProject::create(&td.path().join("studies"),library.root(),"Scope","")?;
        let id=library.create_with_metadata("Fixture",Metadata{doi:Some("10.1234/example".into()),..Default::default()})?;
        let p=project.link(project.snapshot()?.generation,LiteratureSnapshot::from_manifest(&library.load(&id)?)?)?;let ids=vec![p.references[0].id.clone()];let uuid=||uuid::Uuid::new_v4().to_string();
        let actor=ResearchValidationActor{project_id:p.id.clone(),project_generation:p.generation,task_id:uuid(),attempt_id:uuid(),session_epoch:uuid(),coordinator_epoch:uuid()};
        let review=DoiSourceReview::prepare_with_route(&project,&p,&ids,&actor,IdentifierProvider::Crossref,ResolvedRoute::direct())?;
        assert_eq!(review.reviewed_dois().collect::<Vec<_>>(),vec!["10.1234/example"]);assert!(review.approve(false).is_err());
        let mut foreign=actor.clone();foreign.project_id=uuid();assert!(DoiSourceReview::prepare_with_route(&project,&p,&ids,&foreign,IdentifierProvider::Crossref,ResolvedRoute::direct()).is_err());
        assert!(DoiSourceReview::prepare_with_route(&project,&p,&ids,&actor,IdentifierProvider::Pubmed,ResolvedRoute::direct()).is_err());Ok(())
    }
    #[test]
    fn actual_reviewed_worker_missing_doi_returns_no_evidence_without_network()->Result<()>{
        // This source set deliberately contains NO DOI; the real connector
        // cannot create any external URL even if provider config is present.
        let td=tempfile::tempdir()?;let mut library=Library::open(td.path().join("library"))?;
        let project=StudyProject::create(&td.path().join("studies"),library.root(),"Local-only source","")?;
        let id=library.create_with_metadata("Fixture with no DOI",Metadata::default())?;
        let m=library.load(&id)?;let p=project.link(project.snapshot()?.generation,LiteratureSnapshot::from_manifest(&m)?)?;
        let refs=vec![p.references[0].id.clone()];let uuid=||uuid::Uuid::new_v4().to_string();
        let actor=ResearchValidationActor{project_id:p.id.clone(),project_generation:p.generation,task_id:uuid(),attempt_id:uuid(),session_epoch:uuid(),coordinator_epoch:uuid()};
        let review=DoiSourceReview::prepare(&project,&p,&refs,&actor,IdentifierProvider::Datacite)?;
        assert_eq!(review.reviewed_dois().count(),0);let lease=review.approve(true)?;
        let key=litshop_core::literature_validation::research_validation_key(library.root(),&id,m.revision)?;
        let offer=ResidentValidationOffer{ticket:uuid(),actor:actor.clone(),queries:vec![litshop_core::literature_validation::CitationQuery{key,fields:CitationFields::default()}]};
        let mut foreign=offer.clone();foreign.actor.session_epoch=uuid();assert!(lease.start_batch(foreign).is_err());
        let mut job=lease.start_batch(offer.clone())?;assert!(lease.start_batch(offer.clone()).is_err());
        let until=Instant::now()+Duration::from_secs(5);loop{if let Some(evidence)=job.poll()?{assert!(evidence.is_empty());break}ensure!(Instant::now()<until,"Local-only DOI worker did not return");std::thread::sleep(Duration::from_millis(5));}
        lease.revoke();assert!(lease.start_batch(offer).is_err());Ok(())
    }
}
