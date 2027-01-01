//! Owner-reviewed search -> opaque hit -> separate PDF stage -> exact staged
//! publish into the sole Library writer -> guarded reference lineage update.
//! No arbitrary URL, credentials, browser/CAPTCHA bypass, or automatic scope.
use anyhow::{ensure,Context,Result};
use crate::study_project::{StudyProject,StudySnapshot,LiteratureSnapshot,ReferenceStatus};
use litshop_capture::{acquisition::{AcquisitionReview as CaptureReview,AcquisitionFinalReview,AcquisitionMode},
    literature_search::{self,LiteratureQuery,LiteratureHit,SearchProvider}};
use litshop_core::{Library,LibraryReader};
use litshop_network::ResolvedRoute;
use litshop_plugins::{acp::OwnedTurnGuard,reference_wire::ReferenceCommitReceipt,acquisition_wire::{self,Invocation,SEARCH,STAGE,COMMIT}};
use serde_json::{json,Value};
use std::{collections::{BTreeMap,BTreeSet},path::Path,sync::{Arc,Mutex,mpsc,atomic::{AtomicBool,AtomicUsize,Ordering}},time::{Duration,Instant}};
use uuid::Uuid;
const MAX_CALLS:usize=24;
const HIT_LIMIT:usize=24;
const STAGE_LIMIT:usize=2;
const TTL:Duration=Duration::from_secs(30*60);
const OBJECT_TTL:Duration=Duration::from_secs(300);
const CALL_TTL:Duration=Duration::from_secs(120);
type Reviewer=dyn Fn(&str,Value,Instant)->Result<bool>+Send+Sync;
type Writer=dyn Fn(AcquisitionCommitRequest)->Result<Value>+Send+Sync;
type Searcher=dyn Fn(&LiteratureQuery,&ResolvedRoute,&AtomicBool)->Result<literature_search::SearchPage>+Send+Sync;
pub struct AcquisitionReview{
    project:StudyProject,snapshot:StudySnapshot,provider:SearchProvider,route:ResolvedRoute,label:String,deadline:Instant,names:Vec<String>,eligibility:BTreeMap<String,bool>,
}
struct Authority{project:StudyProject,snapshot:StudySnapshot,eligible:BTreeMap<String,bool>,deadline:Instant,revoked:AtomicBool}
impl Authority{
    fn live(&self)->bool{!self.revoked.load(Ordering::Acquire)&&Instant::now()<self.deadline}
    fn current(&self)->bool{self.live()&&self.project.revalidate().is_ok()
        && self.project.try_snapshot().is_ok_and(|p|p==self.snapshot)&&self.project.revalidate().is_ok()}
    /// The exact absent UUID observation is rechecked at every use, including
    /// after staging and at the write/association fences. A reappeared source
    /// or unverified volume revokes this old recovery lease, rather than
    /// silently changing bibliographic scope.
    fn source_current(&self,id:&str)->bool{
        let Some(observed_absent)=self.eligible.get(id) else{return false};
        if !*observed_absent{return true;}
        let Some(r)=self.snapshot.references.iter().find(|r|r.id==id).and_then(|r|r.current()) else{return false};
        let confirmed=self.project.revalidate().is_ok()&&LibraryReader::open(self.project.bound_library())
            .and_then(|reader|reader.reference_unit(&r.literature.unit_id)).is_ok_and(|m|m.is_none());
        if !confirmed{self.revoked.store(true,Ordering::Release);}
        confirmed
    }
    fn reference(&self,id:&str)->Result<&LiteratureSnapshot>{
        let r=self.snapshot.references.iter().find(|r|r.id==id).and_then(|r|r.current()).context("Unknown reviewed reference")?;
        ensure!(self.eligible.contains_key(id)&&self.source_current(id),"Reference was not reviewed for recovery or source availability changed");
        Ok(&r.literature)
    }
}
/// Owner-side observations only: these sets are NOT grants and must not be
/// injected into model prompts. In particular, unresolved observations do not
/// mean that an original unit is absent.
#[derive(Debug,Default)]
pub struct ReferenceAvailability{
    pub live_attached_unit_ids:BTreeSet<String>,
    pub absent_attached_unit_ids:BTreeSet<String>,
    pub unavailable_attached_unit_ids:BTreeSet<String>,
    pub recoverable_reference_ids:BTreeSet<String>,
    eligible:BTreeMap<String,bool>,
}
/// Only direct authoritative Ok(None), after root and import-recovery
/// checks, admits a still-attached but physically absent UUID. No index
/// absence, cache miss, corrupt manifest or failed I/O proves missingness.
pub fn probe_reference_availability(project:&StudyProject,snapshot:&StudySnapshot)->Result<ReferenceAvailability>{
    ensure!(project.try_snapshot()?==*snapshot,"Reference availability snapshot changed");
    let reader=LibraryReader::open(project.bound_library());
    let mut result=ReferenceAvailability::default();
    for reference in &snapshot.references{
        let r=reference.current().context("Invalid reference lineage")?;
        if matches!(r.status,ReferenceStatus::Missing|ReferenceStatus::Detached){
            result.eligible.insert(reference.id.clone(),false);
            result.recoverable_reference_ids.insert(reference.id.clone());
            continue
        }
        let m=&r.literature;
        let resolved=reader.as_ref().ok().map(|reader|reader.reference_unit(&m.unit_id));
        match resolved{
            Some(Ok(None))=>{
                result.absent_attached_unit_ids.insert(m.unit_id.clone());
                result.recoverable_reference_ids.insert(reference.id.clone());
                result.eligible.insert(reference.id.clone(),true);
            }
            Some(Ok(Some(current))) if !current.deleted&&current.revision>=m.revision=>{
                // The current UUID must still be the exact retained lineage,
                // or its verified descendant; a divergent UUID is not read authority.
                let exact=if current.revision==m.revision{LiteratureSnapshot::from_manifest(&current).is_ok_and(|s|m.matches_retained(&s))}
                    else{reader.as_ref().ok().and_then(|reader|reader.historical_manifest(&m.unit_id,m.revision).ok())
                        .and_then(|old|LiteratureSnapshot::from_manifest(&old).ok()).is_some_and(|old|m.matches_retained(&old))};
                if exact{result.live_attached_unit_ids.insert(m.unit_id.clone());}
                else{result.unavailable_attached_unit_ids.insert(m.unit_id.clone());}
            }
            _=>{result.unavailable_attached_unit_ids.insert(m.unit_id.clone());}
        }
    }
    // A single divergent attached lineage must not share read authority
    // through another alias of that same UUID.
    result.live_attached_unit_ids.retain(|id|!result.unavailable_attached_unit_ids.contains(id)&&!result.absent_attached_unit_ids.contains(id));
    project.revalidate()?;
    ensure!(project.try_snapshot()?==*snapshot,"Reference availability snapshot changed");
    Ok(result)
}
pub fn provider_tool_names(provider:SearchProvider)->&'static [&'static str]{
    if provider.requires_api_key(){&[]}else if provider==SearchProvider::Arxiv{acquisition_wire::TOOLS}else{&[SEARCH]}
}
fn query_for(old:&LiteratureSnapshot,provider:SearchProvider)->Result<LiteratureQuery>{
    // arXiv's fixed search quotes terms; use preserved title rather than
    // incorrectly treating an arbitrary DOI as a public document URL.
    let text=if provider==SearchProvider::Arxiv{old.title.clone()}
        else{old.doi.as_deref().and_then(litshop_core::identifier::normalize_doi).unwrap_or_else(||old.title.clone())};
    LiteratureQuery::new(provider,text,6)
}
fn candidate(old:&LiteratureSnapshot,record:&litshop_capture::Record)->Result<LiteratureSnapshot>{
    let m=&record.metadata;
    // A comparison-only DTO, never a new unit ID or a storage capability.
    let x=LiteratureSnapshot{unit_id:old.unit_id.clone(),revision:old.revision,title:record.title.clone(),
        doi:m.doi.clone(),url:m.url.clone(),creators:m.creators.clone(),date:m.date.clone(),publication:m.publication.clone(),item_type:m.item_type.clone(),result_seal_sha256:None};
    x.validate()?;Ok(x)
}
fn matches(old:&LiteratureSnapshot,hit:&LiteratureSnapshot)->bool{
    let a=old.doi.as_deref().and_then(litshop_core::identifier::normalize_doi);
    let b=hit.doi.as_deref().and_then(litshop_core::identifier::normalize_doi);
    if old.doi.is_some()!=a.is_some()||hit.doi.is_some()!=b.is_some(){return false;}
    if a.is_some()||b.is_some(){return a.is_some()&&a==b;}
    // Explicit arXiv URL identity may be versioned. Do not treat a different
    // version as an exact replacement unless the normalized identity agrees.
    let arxiv=|x:&LiteratureSnapshot|x.url.as_deref().and_then(litshop_core::identifier::normalize_arxiv);
    let a=arxiv(old);let b=arxiv(hit);
    if a.is_some()&&b.is_some(){return a==b;}
    // Separate normalized citation matcher rather than fuzzy title search.
    crate::literature_identity::bibliographic_identity_match(old,hit).is_some()
}
impl AcquisitionReview{
    pub fn prepare(project:&StudyProject,snapshot:&StudySnapshot,provider:SearchProvider,session_label:&str)->Result<Self>{
        Self::prepare_route(project,snapshot,provider,session_label,literature_search::resolve_literature_route()?)
    }
    fn prepare_route(project:&StudyProject,snapshot:&StudySnapshot,provider:SearchProvider,label:&str,route:ResolvedRoute)->Result<Self>{
        ensure!(!provider.requires_api_key(), "Authenticated provider requires an owner-bound literature credential review");
        ensure!(project.try_snapshot()?==*snapshot&& !label.trim().is_empty()&&label.len()<=128&&!label.chars().any(char::is_control),"Invalid acquisition review scope");
        project.revalidate()?;
        let availability=probe_reference_availability(project,snapshot)?;
        ensure!(!availability.eligible.is_empty(),"No reviewed missing study references");
        Ok(Self{project:project.clone(),snapshot:snapshot.clone(),provider,route,label:label.into(),deadline:Instant::now()+OBJECT_TTL,names:provider_tool_names(provider).iter().map(|s|s.to_string()).collect(),eligibility:availability.eligible})
    }
    /// Owner launch may select search alone. Stage and commit are deliberately
    /// paired; a non-arXiv provider has no PDF tool slots at all.
    pub fn restrict(mut self,selected:&std::collections::BTreeSet<String>)->Result<Self>{
        ensure!(selected.contains(SEARCH)&&selected.iter().all(|s|self.names.contains(s))&&selected.contains(STAGE)==selected.contains(COMMIT),"Invalid acquisition tool ceiling");
        self.names.retain(|name|selected.contains(name));Ok(self)
    }
    pub fn reviewed_reference_ids(&self)->Vec<&str>{self.eligibility.keys().map(String::as_str).collect()}
    pub fn tool_names(&self)->&[String]{&self.names}
    pub fn tool_definitions(&self)->Vec<Value>{self.names.iter().map(|s|acquisition_wire::definition(s).expect("Registered acquisition tool")).collect()}
    pub fn approve(self,approved:bool,reviewer:impl Fn(&str,Value,Instant)->Result<bool>+Send+Sync+'static,writer:impl Fn(AcquisitionCommitRequest)->Result<Value>+Send+Sync+'static)->Result<AcquisitionLease>{
        self.approve_inner(approved,reviewer,writer,literature_search::search_literature)
    }
    fn approve_inner(self,approved:bool,reviewer:impl Fn(&str,Value,Instant)->Result<bool>+Send+Sync+'static,writer:impl Fn(AcquisitionCommitRequest)->Result<Value>+Send+Sync+'static,
        searcher:impl Fn(&LiteratureQuery,&ResolvedRoute,&AtomicBool)->Result<literature_search::SearchPage>+Send+Sync+'static)->Result<AcquisitionLease>{
        ensure!(approved&&Instant::now()<self.deadline&&self.project.try_snapshot()?==self.snapshot,"Acquisition approval stale");
        let observed=probe_reference_availability(&self.project,&self.snapshot)?;
        ensure!(observed.eligible==self.eligibility,"Reference recovery availability changed; review again");
        let defs=self.tool_definitions();let names=self.names;
        Ok(AcquisitionLease{auth:Arc::new(Authority{project:self.project,snapshot:self.snapshot,eligible:self.eligibility,deadline:Instant::now()+TTL,revoked:AtomicBool::new(false)}),
            provider:self.provider,route:self.route,label:self.label,reviewer:Box::new(reviewer),writer:Box::new(writer),searcher:Box::new(searcher),
            hits:Mutex::new(BTreeMap::new()),stages:Mutex::new(BTreeMap::new()),operation:Mutex::new(()),calls:AtomicUsize::new(0),names,defs})
    }
    pub fn provider(&self)->SearchProvider{self.provider}
    pub fn route_summary(&self)->String{self.route.summary()}
}
struct Hit{reference_id:String,typed:LiteratureHit,expires:Instant}
struct Stage{reference_id:String,final_review:AcquisitionFinalReview,expires:Instant}
pub struct AcquisitionLease{auth:Arc<Authority>,provider:SearchProvider,route:ResolvedRoute,label:String,
    reviewer:Box<Reviewer>,writer:Box<Writer>,searcher:Box<Searcher>,hits:Mutex<BTreeMap<String,Hit>>,
    stages:Mutex<BTreeMap<String,Stage>>,operation:Mutex<()>,calls:AtomicUsize,names:Vec<String>,defs:Vec<Value>}
impl AcquisitionLease{
    pub fn provider(&self)->SearchProvider{self.provider}
    pub fn tool_names(&self)->&[String]{&self.names}
    pub fn tool_definitions(&self)->&[Value]{&self.defs}
    pub fn is_live(&self)->bool{self.auth.live()}
    pub fn authorized(&self)->bool{self.auth.current()}
    pub fn revoke(&self){self.auth.revoked.store(true,Ordering::Release);if let Ok(mut x)=self.hits.lock(){x.clear();}if let Ok(mut x)=self.stages.lock(){x.clear();}}
    pub fn bound_project_root(&self)->&Path{self.auth.project.root()}
    pub fn bound_library(&self)->&Path{self.auth.project.bound_library()}
    pub fn bound_snapshot(&self)->&StudySnapshot{&self.auth.snapshot}
    fn review(&self,name:&str,value:Value,deadline:Instant,current:&dyn Fn()->bool)->Result<()>{
        ensure!(current()&&Instant::now()<deadline,"Acquisition authority changed");
        ensure!((self.reviewer)(name,json!({"session_label":self.label,"project_id":self.auth.snapshot.id,"generation":self.auth.snapshot.generation,"operation":value}),deadline).unwrap_or(false),"Acquisition not approved");
        ensure!(current()&&Instant::now()<deadline,"Acquisition approval expired");Ok(())
    }
    pub fn call(&self,name:&str,args:&Value,turn:OwnedTurnGuard)->Result<Value>{
        ensure!(self.authorized()&&turn()&&self.names.iter().any(|n|n==name),"Acquisition authority unavailable");
        // Keep one admitted acquisition operation per session, including
        // while the owner is reviewing transfer/commit. Do not queue extra
        // network downloads behind a pending review.
        let _operation=self.operation.try_lock().map_err(|_|anyhow::anyhow!("Acquisition operation already pending"))?;
        let deadline=(Instant::now()+CALL_TTL).min(self.auth.deadline);
        let live=||self.auth.current()&&turn()&&Instant::now()<deadline;
        let call=acquisition_wire::parse(name,args)?;
        let mut count=self.calls.load(Ordering::Acquire);
        loop{ensure!(count<MAX_CALLS,"Acquisition calls exhausted");match self.calls.compare_exchange_weak(count,count+1,Ordering::AcqRel,Ordering::Acquire){Ok(_)=>break,Err(c)=>count=c}}
        match call{
            Invocation::Search{reference_id}=>{
                let reference=reference_id.as_str();let old=self.auth.reference(reference)?;
                let live=||live()&&self.auth.source_current(reference);
                let query=query_for(old,self.provider)?;
                self.review(name,json!({"reference_id":reference,"old":old,"provider":self.provider,"endpoint":self.provider.endpoint(),
                    "query":query.text(),"limit":query.limit(),"route":self.route.summary(),"discloses_query":true}),deadline,&live)?;
                ensure!(literature_search::resolve_literature_route()?==self.route,"Metadata route changed; review again");
                let page=run_cancellable(&live,|cancel|(self.searcher)(&query,&self.route,cancel))?;
                ensure!(live()&&page.hits.len()<=query.limit(),"Search changed");
                let mut hits=self.hits.lock().map_err(|_|anyhow::anyhow!("Acquisition hit cache unavailable"))?;
                hits.retain(|_,h|h.expires>Instant::now());
                let mut out=vec![];
                for hit in page.hits{
                    let projected=candidate(old,hit.record())?;
                    let matched=matches(old,&projected);
                    let downloadable=matched&&hit.public_pdf().is_some()&&hit.provider()==SearchProvider::Arxiv&&self.names.iter().any(|n|n==STAGE)&&hits.len()<HIT_LIMIT;
                    let opaque=downloadable.then(||Uuid::new_v4().to_string());
                    out.push(json!({"candidate":{"title":projected.title,"doi":projected.doi,"url":projected.url,"date":projected.date,"creators":projected.creators},
                        "identity_match":matched,"official_public_pdf":downloadable,"hit_id":opaque,
                        "manual_capture_required":matched&&!downloadable,
                        "manual_capture":(matched&&!downloadable).then_some("Ask the user to select the source in the existing browser capture connector and import the exact article; desktop CUA and arbitrary PDF downloads are unavailable here.")}));
                    if let Some(token)=opaque{hits.insert(token,Hit{reference_id:reference.into(),typed:hit,expires:Instant::now()+OBJECT_TTL});}
                }
                let result=json!({"reference_id":reference,"provider":self.provider,"results":out,"data_is_untrusted":true});
                ensure!(serde_json::to_vec(&result)?.len()<=64*1024,"Acquisition result budget");Ok(result)
            }
            Invocation::Stage{hit_id}=>{
                let token=hit_id.as_str();
                let hit=self.hits.lock().map_err(|_|anyhow::anyhow!("Hit cache unavailable"))?.remove(token).context("Unknown or consumed acquisition hit")?;
                ensure!(Instant::now()<hit.expires,"Acquisition hit expired");
                let old=self.auth.reference(&hit.reference_id)?;
                let live=||live()&&self.auth.source_current(&hit.reference_id);
                ensure!(matches(old,&candidate(old,hit.typed.record())?),"Reference identity changed");
                let reader=LibraryReader::open(self.bound_library())?;
                let review=CaptureReview::prepare_unclassified(&reader,hit.typed,reader.organization()?.revision,AcquisitionMode::PublicPdf)?;
                self.review(name,json!({"reference_id":hit.reference_id,"old":old,"transfer":review.preview(),"no_library_write":true}),deadline,&live)?;
                let final_review=run_cancellable(&live,|cancel|review.stage(true,cancel))?;
                ensure!(live(),"Stage expired");
                let pdf=final_review.preview().pdf.as_ref().context("No staged public PDF")?;
                let answer=json!({"stage_id":Uuid::new_v4().to_string(),"reference_id":hit.reference_id,"sha256":pdf.sha256,"size":pdf.size,"mime":pdf.mime,"published":false});
                let key=answer["stage_id"].as_str().unwrap().to_owned();
                let mut stages=self.stages.lock().map_err(|_|anyhow::anyhow!("Stage cache unavailable"))?;
                stages.retain(|_,s|s.expires>Instant::now());ensure!(stages.len()<STAGE_LIMIT,"Stage cache full");
                stages.insert(key,Stage{reference_id:hit.reference_id,final_review,expires:Instant::now()+OBJECT_TTL});Ok(answer)
            }
            Invocation::Commit{stage_id,reference_id,generation}=>{
                let token=stage_id.as_str();let reference=reference_id.as_str();
                ensure!(generation==self.auth.snapshot.generation,"Wrong acquisition generation");
                let stage=self.stages.lock().map_err(|_|anyhow::anyhow!("Stage cache unavailable"))?.remove(token).context("Unknown or consumed stage")?;
                ensure!(stage.reference_id==reference&&Instant::now()<stage.expires,"Stage identity or expiry changed");
                let old=self.auth.reference(reference)?;
                let review=json!({"action":COMMIT,"reference_id":reference,"expected_project_generation":self.auth.snapshot.generation,"previous":old,"publish":stage.final_review.preview(),
                  "reference_history_preserved":true,"requires_fresh_scope":true,"no_overwrite":true});
                // The sole writer callback presents this exact final review and
                // obtains owner/reviewer approval; do not display a second
                // duplicated confirmation. It must not apply without approval.
                let request=AcquisitionCommitRequest{auth:self.auth.clone(),stage:stage.final_review,reference_id:reference.into(),review,
                    deadline:stage.expires.min(deadline),turn:turn.clone()};
                ensure!(request.is_current(),"Publication request stale");
                let receipt=(self.writer)(request)?;
                ensure!(litshop_plugins::reference_wire::terminal_receipt(COMMIT,args,&receipt).is_some(),"Acquisition writer did not return exact terminal receipt");
                Ok(receipt)
            }
        }
    }
}
fn run_cancellable<T:Send>(current:&dyn Fn()->bool,run:impl FnOnce(&AtomicBool)->Result<T>+Send)->Result<T>{
    let cancelled=AtomicBool::new(false);
    std::thread::scope(|s|{let(tx,rx)=mpsc::sync_channel(1);let flag=&cancelled;
        s.spawn(move||{let _=tx.send(run(flag));});
        loop{if !current(){cancelled.store(true,Ordering::Release);}
            match rx.recv_timeout(Duration::from_millis(50)){Ok(r)=>{ensure!(current(),"Operation cancelled");return r},
              Err(mpsc::RecvTimeoutError::Timeout)=>{},Err(_)=>anyhow::bail!("Acquisition worker failed")}
        }
    })
}
/// Move-only already owner-reviewed staged request. The only application
/// writer consumes it; serializable preview cannot reconstruct its authority.
pub struct AcquisitionCommitRequest{auth:Arc<Authority>,stage:AcquisitionFinalReview,reference_id:String,review:Value,deadline:Instant,turn:OwnedTurnGuard}
impl AcquisitionCommitRequest{
    pub fn review(&self)->&Value{&self.review}
    pub fn is_locally_current(&self)->bool{self.auth.live()&&(self.turn)()&&Instant::now()<self.deadline}
    pub fn is_current(&self)->bool{self.is_locally_current()&&self.auth.current()&&self.auth.source_current(&self.reference_id)}
    pub fn apply_guarded(self,library:&mut Library,guard:&dyn Fn()->bool)->Result<Value>{
        ensure!(self.is_current()&&guard()&&library.root()==self.auth.project.bound_library(),"Acquisition writer authority stale");
        let old=self.auth.reference(&self.reference_id)?.clone();
        let prospective=candidate(&old,&self.stage.preview().record)?;
        ensure!(matches(&old,&prospective),"Bibliographic identity mismatch");
        let expected_pdf=self.stage.preview().pdf.clone().context("No exact PDF digest")?;
        let auth=self.auth;let turn=self.turn;let deadline=self.deadline;let reference=self.reference_id;
        let current=||auth.current()&&auth.source_current(&reference)&&turn()&&guard()&&Instant::now()<deadline;
        let cancel=AtomicBool::new(false);
        // Capture writer repeats actual PDF content identity, no duplicate
        // unit publication and scope check at the actual authority rename.
        let published=self.stage.publish_guarded(library,true,&cancel,&current)?;
        let recovery=||format!("Acquired unit {} retained; reference association not completed. Inspect unit before retry.",published.unit_id);
        let manifest=library.load(&published.unit_id).with_context(recovery)?;
        let exact=LiteratureSnapshot::from_manifest(&manifest).with_context(recovery)?;
        ensure!(matches(&old,&exact)&&manifest.attachments.iter().any(|a|a.sha256==expected_pdf.sha256&&a.size==expected_pdf.size&&a.media_type==expected_pdf.mime), "{}",recovery());
        ensure!(current(),"{}",recovery());
        let edit=auth.project.prepare_reference_edit(&auth.snapshot,Some(&reference),exact).with_context(recovery)?;
        // Inside project lock, never re-enter the project snapshot lock.
        let final_guard=||->Result<()>{ensure!(auth.live()&&auth.source_current(&reference)&&turn()&&guard()&&Instant::now()<deadline,"Acquisition commit expired or original source reappeared");
            ensure!(library.load(&published.unit_id)?==manifest,"Acquired unit changed before association");Ok(())};
        let result=auth.project.apply_reference_edit(edit,&final_guard).with_context(recovery)?;
        auth.revoked.store(true,Ordering::Release);
        ensure!(result.generation==auth.snapshot.generation+1,"Reference commit generation mismatch");
        Ok(serde_json::to_value(ReferenceCommitReceipt{reference_id:reference,generation:result.generation,committed:true,terminal:true,requires_fresh_scope:true})?)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_plugins::acquisition_wire::{SEARCH,STAGE,COMMIT};
    #[test]
    fn missing_scope_exact_query_revoke_and_forged_hit()->Result<()> {
        let tmp=tempfile::tempdir()?;let base=tmp.path().canonicalize()?;
        let lib=Library::open(base.join("library"))?;
        let study=StudyProject::create(&base.join("studies"),lib.root(),"Fixture","")?;
        let old=LiteratureSnapshot{unit_id:Uuid::new_v4().to_string(),revision:1,title:"Retained citation title".into(),
            doi:Some("10.1234/fixture".into()),url:None,creators:vec!["A Author".into()],date:Some("2024".into()),publication:None,item_type:None,result_seal_sha256:None};
        let initial=study.link(1,old.clone())?;let reference=initial.references[0].id.clone();
        assert!(AcquisitionReview::prepare(&study,&initial,SearchProvider::Crossref,"fixture").is_ok());
        let missing=study.mark_missing(initial.generation,&reference)?;
        let count=Arc::new(AtomicUsize::new(0));let seen=count.clone();
        let lease=AcquisitionReview::prepare(&study,&missing,SearchProvider::Crossref,"fixture")?.approve_inner(true,
            move|name,payload,_|{assert_eq!(name,SEARCH);assert_eq!(payload["operation"]["query"],"10.1234/fixture");seen.fetch_add(1,Ordering::AcqRel);Ok(true)},
            |_|panic!("No writer before stage"),|query,_,_|{assert_eq!(query.text(),"10.1234/fixture");Ok(literature_search::SearchPage{hits:vec![],total:Some(0)})})?;
        let guard:OwnedTurnGuard=Arc::new(||true);
        let args=json!({"reference_id":reference});
        assert!(lease.call(SEARCH,&json!({"reference_id":reference,"url":"https://evil.invalid/"}),guard.clone()).is_err());
        assert!(lease.call(SEARCH,&json!({"reference_id":Uuid::new_v4().to_string()}),guard.clone()).is_err());
        assert!(lease.call(STAGE,&json!({"hit_id":Uuid::new_v4().to_string()}),guard.clone()).is_err());
        assert!(lease.call(COMMIT,&json!({"stage_id":Uuid::new_v4().to_string(),"reference_id":reference,"expected_project_generation":missing.generation}),guard.clone()).is_err());
        let out=lease.call(SEARCH,&args,guard.clone())?;
        assert_eq!(out["results"],json!([]));assert_eq!(count.load(Ordering::Acquire),1);
        assert!(lib.list()?.is_empty());
        let _next=study.detach(missing.generation,&reference)?;
        assert!(!lease.authorized());assert!(lease.call(SEARCH,&args,guard).is_err());
        lease.revoke();assert!(!lease.is_live());
        let mut bad=old.clone();bad.doi=Some("10.1234/different".into());assert!(!matches(&old,&bad));
        assert!(matches(&old,&old));Ok(())
    }

    #[test]
    fn attached_physical_absence_admits_search_but_reappearance_revokes()->Result<()>{
        use std::fs;
        let tmp=tempfile::tempdir()?;let base=tmp.path().canonicalize()?;
        let mut lib=Library::open(base.join("library"))?;
        let study=StudyProject::create(&base.join("studies"),lib.root(),"Fixture","")?;
        let unit=lib.create_with_metadata("Existing citation",litshop_core::Metadata{doi:Some("10.1234/physical".into()),..Default::default()})?;
        let retained=LiteratureSnapshot::from_manifest(&lib.load(&unit)?)?;
        let original=study.link(1,retained)?;
        let reference=original.references[0].id.clone();
        let reader=LibraryReader::open(lib.root())?;
        let attached=probe_reference_availability(&study,&original)?;
        assert_eq!(attached.live_attached_unit_ids,BTreeSet::from([unit.clone()]));
        assert!(attached.recoverable_reference_ids.is_empty());
        assert!(AcquisitionReview::prepare(&study,&original,SearchProvider::Crossref,"fixture").is_err());
        // Test fixture only: move the complete unit aside, leave all project
        // reference snapshots untouched and the SQLite index unchanged.
        let path=lib.root().join("units").join(&unit);let parked=base.join("parked-unit");
        fs::rename(&path,&parked)?;
        assert!(reader.reference_unit(&unit)?.is_none());
        let absent=probe_reference_availability(&study,&original)?;
        assert_eq!(absent.absent_attached_unit_ids,BTreeSet::from([unit.clone()]));
        assert_eq!(absent.recoverable_reference_ids,BTreeSet::from([reference.clone()]));
        assert!(absent.live_attached_unit_ids.is_empty());
        let calls=Arc::new(AtomicUsize::new(0));let count=calls.clone();
        let lease=AcquisitionReview::prepare(&study,&original,SearchProvider::Crossref,"fixture")?.approve_inner(true,
            |_,_,_|Ok(true), |_|panic!("No publication for metadata-only search"),move|q,_,_|{
                assert_eq!(q.text(),"10.1234/physical");count.fetch_add(1,Ordering::AcqRel);
                Ok(literature_search::SearchPage{hits:vec![],total:Some(0)})
            })?;
        let args=json!({"reference_id":reference});let guard:OwnedTurnGuard=Arc::new(||true);
        assert_eq!(lease.call(SEARCH,&args,guard.clone())?["results"],json!([]));
        assert_eq!(study.snapshot()?,original);
        assert_eq!(original.references[0].current().unwrap().status,ReferenceStatus::Attached);
        // An unavailable/corrupt present directory is not an absence.
        fs::create_dir(&path)?;
        assert!(reader.reference_unit(&unit).is_err());
        let uncertain=probe_reference_availability(&study,&original)?;
        assert!(uncertain.recoverable_reference_ids.is_empty()&&uncertain.absent_attached_unit_ids.is_empty());
        assert!(uncertain.unavailable_attached_unit_ids.contains(&unit));
        assert!(AcquisitionReview::prepare(&study,&original,SearchProvider::Crossref,"fixture").is_err());
        fs::remove_dir(&path)?;
        fs::rename(&parked,&path)?;
        assert!(lease.call(SEARCH,&args,guard).is_err());
        assert!(!lease.is_live());
        assert_eq!(calls.load(Ordering::Acquire),1);
        assert_eq!(study.snapshot()?,original);
        assert_eq!(probe_reference_availability(&study,&original)?.live_attached_unit_ids,BTreeSet::from([unit]));
        Ok(())
    }

    #[test]
    fn combined_lazy_xml_and_native_reject_cold_and_forged_acquisition()->Result<()>{
        use crate::{ResearchSessionLease,lazy_transport::LazyTransport,study_tools::StudyToolReview};
        use litshop_plugins::{acp::{AcpNativeTools,LazyNativeView},research_xml::parse_tool_call};
        let tmp=tempfile::tempdir()?;let base=tmp.path().canonicalize()?;
        let lib=Library::open(base.join("library"))?;
        let study=StudyProject::create(&base.join("studies"),lib.root(),"Fixture","")?;
        let old=LiteratureSnapshot{unit_id:Uuid::new_v4().to_string(),revision:1,title:"Fixture article".into(),
            doi:Some("10.1234/fixture".into()),url:None,creators:vec![],date:None,publication:None,item_type:None,result_seal_sha256:None};
        let initial=study.link(1,old)?;let reference=initial.references[0].id.clone();
        let missing=study.mark_missing(initial.generation,&reference)?;
        let calls=Arc::new(AtomicUsize::new(0));let seen=calls.clone();
        let acquisition=AcquisitionReview::prepare(&study,&missing,SearchProvider::Crossref,"fixture")?.approve_inner(true,
            |_,_,_|Ok(true), |_|panic!("No writer for metadata-only fixture"),move|_,_,_|{
                seen.fetch_add(1,Ordering::AcqRel);Ok(literature_search::SearchPage{hits:vec![],total:Some(0)})
            })?;
        let scope=StudyToolReview::prepare_scope_only(&study,"fixture")?.approve(true)?;
        // Exact missing-reference provider may be used without granting
        // arbitrary public search or any other data catalogue.
        let lease=Arc::new(ResearchSessionLease::acquisition_only(scope,acquisition)?);
        let lazy=LazyTransport::new(Uuid::parse_str(&missing.id)?,None,lease.tool_definitions(),None)?;
        let names=lazy.xml_names();let allowed=names.iter().map(String::as_str).collect::<Vec<_>>();
        let args=json!({"reference_id":reference});
        let call=parse_tool_call(&format!(r#"<tool_call name="search_missing_reference" id="a"><arguments>{{"reference_id":"{}"}}</arguments></tool_call>"#,reference),&allowed)?.unwrap();
        assert!(lazy.xml_call(&call.name,&call.arguments,||lease.authorized(),||panic!("Cold XML call dispatched")).is_err());
        let load=parse_tool_call(r#"<tool_call name="load" id="l"><arguments>{"name":"search_missing_reference"}</arguments></tool_call>"#,&allowed)?.unwrap();
        assert_eq!(lazy.xml_call(&load.name,&load.arguments,||lease.authorized(),||panic!("Load called dispatcher"))?["tool"]["name"],SEARCH);
        let guard:OwnedTurnGuard=Arc::new(||true);
        assert_eq!(lazy.xml_call(&call.name,&call.arguments,||lease.authorized(),||lease.call_tool_owned_guarded(&call.name,&call.arguments,guard.clone()))?["results"],json!([]));
        assert_eq!(calls.load(Ordering::Acquire),1);
        assert!(parse_tool_call(&format!(r#"<tool_call name="search_missing_reference" id="a"><arguments>{{"reference_id":"{}","url":"https://example.invalid/"}}</arguments></tool_call>"#,reference),&allowed).is_err());
        // Native transport has no capability before explicit load; legacy
        // borrowed/non-owned dispatch cannot be used for these tools.
        assert!(!lease.tool_names().iter().any(|n|matches!(n.as_str(),STAGE|COMMIT)));
        let native_lazy=LazyTransport::new(Uuid::parse_str(&missing.id)?,None,lease.tool_definitions(),None)?;
        let dispatch=lease.clone();
        let _native=native_lazy.native(AcpNativeTools::new_owned_guarded(lease.tool_definitions().to_vec(),move|n,a,g|dispatch.call_tool_owned_guarded(n,a,g))?)?;
        assert!(!native_lazy.is_active(SEARCH));
        #[cfg(target_os="linux")] {
            use litshop_plugins::acp::{AcpClient,AcpConfig,AcpSessionSetup};
            let fixture=std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lazy_acquisition_agent.py");
            let mut cfg=AcpConfig::new("/usr/bin/python3".into(),vec!["-B".into(),fixture.to_string_lossy().into_owned(),reference.clone()]);
            cfg.trusted_external_process=true;cfg.timeout=Duration::from_secs(12);
            let mut client=AcpClient::spawn(cfg)?;client.initialize()?;
            client.set_session_setup(AcpSessionSetup::new(Some(_native),Some("Acquisition fixture".into()))?)?;
            let session=client.new_session()?;
            assert_eq!(client.prompt(&session,"fixture")?.text,"ACQUISITION_NATIVE_VERIFIED");
            assert_eq!(calls.load(Ordering::Acquire),2);
        }
        #[cfg(not(target_os="linux"))]
        {assert!(native_lazy.load(&json!({"name":SEARCH})).is_ok());}
        assert!(lease.call_tool_guarded(SEARCH,&args,&||true).is_err());
        assert!(lease.call_tool_owned_guarded(SEARCH,&args,Arc::new(||false)).is_err());
        assert_eq!(calls.load(Ordering::Acquire),if cfg!(target_os="linux"){2}else{1});Ok(())
    }
}
