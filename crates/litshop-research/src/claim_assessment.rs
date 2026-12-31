//! Claim-specific semantic assessment is distinct from DOI registration and
//! original-file integrity. Host-reviewed exact source selections only; no
//! model-authored URLs or digest assertions qualify as evidence.
use anyhow::{ensure,Context,Result};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use litshop_core::{AgentSourceLocator,AgentSourceSelection,LibraryReader,literature_validation::{ValidationKey,ResearchValidationActor,research_validation_key}};
use litshop_plugins::{execution_result_guard::ResultGuard,pdf_region_wire::PdfRegionArgs};
use crate::{study_project::StudyProject,resident_associations::ResidentAssociationLease};
use std::{sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering},mpsc},time::{Duration,Instant}};
use litshop_plugins::acp::OwnedTurnGuard;

const MAX_CLAIM:usize=4096;
const MAX_QUOTE:usize=16384;
const MAX_REASON:usize=4096;
pub(crate) const MAX_RECORDS:usize=1024;
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(tag="kind",rename_all="snake_case",deny_unknown_fields)]
pub enum ClaimSource { Plaintext { selection:AgentSourceSelection }, PdfRegion { selection:PdfRegionArgs } }
impl ClaimSource{
    pub(crate) fn identity(&self)->(&str,u64){match self{Self::Plaintext{selection:s}=>(s.unit_id.as_str(),s.revision),Self::PdfRegion{selection:s}=>(s.id.as_str(),s.expected_revision)}}
    fn validate(&self)->Result<()>{
        match self{
            Self::Plaintext{selection:s}=>{let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}= &s.locator else{anyhow::bail!("An original article attachment is required")};ensure!(id(&s.unit_id)&&s.revision>0&&id(attachment_id)&&*version>0&&is_sha(sha256)&&s.length>0&&s.length as usize<=MAX_QUOTE&&s.offset.checked_add(s.length.into()).is_some(),"Invalid original plaintext claim source");},
            Self::PdfRegion{selection:s}=>{ensure!(litshop_plugins::pdf_region_wire::parse(&serde_json::to_value(s)?)?==*s,"Invalid PDF claim region");}
        }Ok(())
    }
}
pub(crate) fn sha(bytes:&[u8])->String{format!("{:x}",Sha256::digest(bytes))}
pub(crate) fn is_sha(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn id(s:&str)->bool{uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s)}
fn bounded(s:&str,max:usize)->bool{!s.trim().is_empty()&&s.len()<=max&&!s.contains('\0')}

/// Exact claim text supplied by the owner. This does not authenticate a
/// separate manuscript position: an editor can retain its own linked locator.
#[derive(Clone,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimRequest{
    pub id:String,pub project_id:String,pub project_generation:u64,pub reference_id:String,
    pub source_key:ValidationKey,pub source:ClaimSource,pub approval_actor:ResearchValidationActor,
    pub claim:String,pub claim_sha256:String,pub quote_sha256:String,
    pub supersedes:Option<String>,
}
impl std::fmt::Debug for ClaimRequest{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("ClaimRequest").field("id",&self.id).field("source_key",&self.source_key).field("claim_sha256",&self.claim_sha256).field("quote_sha256",&self.quote_sha256).finish_non_exhaustive()}}
impl ClaimRequest{
    pub(crate) fn validate(&self)->Result<()> {
        let (unit,rev)=self.source.identity();
        ensure!(id(&self.id)&&id(&self.project_id)&&self.project_generation>0&&id(&self.reference_id)&&id(unit)&&rev>0&&self.source_key.unit_id==unit&&self.source_key.revision==rev&&is_sha(&self.source_key.manifest_sha256)&&is_sha(&self.quote_sha256)&&bounded(&self.claim,MAX_CLAIM)&&self.claim_sha256==sha(self.claim.as_bytes())&&self.supersedes.as_ref().is_none_or(|s|id(s)&&s!=&self.id),"Invalid exact claim identity");
        let a=&self.approval_actor;ensure!(a.project_id==self.project_id&&a.project_generation==self.project_generation&&[&a.task_id,&a.attempt_id,&a.session_epoch,&a.coordinator_epoch].into_iter().all(|s|id(s)),"Claim approval actor missing");
        self.source.validate()
    }
    pub(crate) fn approved_scope(&self,lease:&ResidentAssociationLease)->bool{
        let r=lease.revision();
        self.project_id==r.project_id&&self.project_generation==r.authority_generation&&lease.scope_current()&&r.references.iter().any(|r|r.reference_id==self.reference_id&&r.key==self.source_key)
    }
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,Eq,PartialEq)]
#[serde(rename_all="snake_case")]
pub enum ClaimGrade{Supported,Partial,Contradicted,Insufficient,Unassessed}
#[derive(Clone,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimJudgment{pub claim_id:String,pub grade:ClaimGrade,pub reason:String}
impl std::fmt::Debug for ClaimJudgment{fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{f.debug_struct("ClaimJudgment").field("claim_id",&self.claim_id).field("grade",&self.grade).finish_non_exhaustive()}}
impl ClaimJudgment{
    pub(crate) fn validate(&self,claim_id:&str)->Result<()>{ensure!(self.claim_id==claim_id&&bounded(&self.reason,MAX_REASON),"Invalid or mismatched claim judgment");Ok(())}
    pub(crate) fn parse(text:&str,claim_id:&str,guard:&ResultGuard)->Result<Self>{
        ensure!(text.len()<=8192,"Claim reply exceeds budget");guard.check_bytes(text.as_bytes())?;
        let result:Self=serde_json::from_str(text)?;result.validate(claim_id)?;guard.check_bytes(result.reason.as_bytes())?;Ok(result)
    }
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObservedClaimAssessment{
    pub actor:ResearchValidationActor,pub turn:u64,pub judgment:ClaimJudgment,pub prompt_sha256:String,pub response_sha256:String
}
impl ObservedClaimAssessment{
    pub(crate) fn validate(&self,id:&str)->Result<()>{self.judgment.validate(id)?;ensure!(self.turn>0&&is_sha(&self.prompt_sha256)&&is_sha(&self.response_sha256),"Missing observed turn proof");Ok(())}
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,Eq,PartialEq)]
#[serde(rename_all="snake_case")]
pub enum ClaimUnavailable{SourceUnavailable,OwnerCancelled,DispatchUncertain,InvalidReply}
/// No distinction is collapsed into an invented result. In particular an
/// orphaned admitted request after process crash is Unassessed, not retried.
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case",tag="state",deny_unknown_fields)]
pub enum ClaimAssessmentState{
    Pending,Admitted{actor:ResearchValidationActor,prompt_sha256:String},
    Assessed{assessment:ObservedClaimAssessment},Unassessed{reason:ClaimUnavailable},
}
#[derive(Clone,Debug,Eq,PartialEq,Serialize,Deserialize)]
pub struct ClaimAssessmentRecord{pub request:ClaimRequest,pub state:ClaimAssessmentState,pub admitted_actor:Option<ResearchValidationActor>,pub admitted_prompt_sha256:Option<String>,pub created_seq:u64,pub updated_seq:u64}
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ClaimEffectiveStatus{Pending,Running,Assessed,Unassessed}
impl ClaimAssessmentRecord{
    pub fn grade(&self)->ClaimGrade{match &self.state{ClaimAssessmentState::Assessed{assessment}=>assessment.judgment.grade,_=>ClaimGrade::Unassessed}}
    /// Caller supplies only a freshly observed live actor, never an archived
    /// launch receipt. Orphaned pending/admitted history is unassessed,
    /// not a live spinner after restart or archive import.
    pub fn effective_status(&self,current_actor:Option<&ResearchValidationActor>)->ClaimEffectiveStatus{
        match &self.state{
            ClaimAssessmentState::Pending if current_actor==Some(&self.request.approval_actor)=>ClaimEffectiveStatus::Pending,
            ClaimAssessmentState::Admitted{actor,..} if current_actor==Some(actor)=>ClaimEffectiveStatus::Running,
            ClaimAssessmentState::Assessed{..}=>ClaimEffectiveStatus::Assessed,
            _=>ClaimEffectiveStatus::Unassessed,
        }
    }
}
/// Owner-only inert selection. No worker, tool, or network is started here.
/// UI displays this exact claim and source locator/quote digest before
/// submitting a confirmed request. It is not a model-invokable authorization.
pub struct ClaimReview{pub(crate) request:ClaimRequest}
impl ClaimReview{
    pub(crate) fn prepare(association:&ResidentAssociationLease,approval_actor:ResearchValidationActor,reference_id:&str,source:ClaimSource,selected_quote:&str,claim:String,supersedes:Option<String>,guard:&ResultGuard)->Result<Self>{
        ensure!(bounded(selected_quote,MAX_QUOTE),"Select a bounded original excerpt");
        guard.check_bytes(selected_quote.as_bytes())?;guard.check_bytes(claim.as_bytes())?;
        let r=association.revision();
        let key=r.references.iter().find(|r|r.reference_id==reference_id).context("Reference outside reviewed scope")?.key.clone();
        let request=ClaimRequest{id:uuid::Uuid::new_v4().to_string(),project_id:r.project_id.clone(),project_generation:r.authority_generation,reference_id:reference_id.into(),source_key:key,source,approval_actor,claim_sha256:sha(claim.as_bytes()),claim,quote_sha256:sha(selected_quote.as_bytes()),supersedes};
        request.validate()?;ensure!(request.approved_scope(association),"Claim scope changed");
        Ok(Self{request})
    }
    pub fn request(&self)->&ClaimRequest{&self.request}
}
/// Exactly one background source read at a time for the resident lane. The
/// plaintext helper scans at most its fixed 512 MiB budget; PDF native
/// extraction is bounded by the existing source reader and may be unavailable.
/// Cancellation is cooperative; no result crosses a cancelled source fence.
pub(crate) struct ClaimSourceJob{rx:mpsc::Receiver<Result<String>>,cancel:Arc<AtomicBool>}
impl ClaimSourceJob{
    pub(crate) fn start(project:StudyProject,request:ClaimRequest,guard:ResultGuard)->Result<Self>{
        let cancel=Arc::new(AtomicBool::new(false));let c=cancel.clone();let(tx,rx)=mpsc::sync_channel(1);
        std::thread::Builder::new().name("resident-claim-source".into()).spawn(move||{let result=capture(&project,&request,&guard,&||!c.load(Ordering::Acquire));let _=tx.send(result);})?;
        Ok(Self{rx,cancel})
    }
    pub(crate) fn poll(&self)->Option<Result<String>>{match self.rx.try_recv(){Ok(r)=>Some(r),Err(mpsc::TryRecvError::Empty)=>None,Err(mpsc::TryRecvError::Disconnected)=>Some(Err(anyhow::anyhow!("Original source worker unavailable")))}}
}
impl Drop for ClaimSourceJob{fn drop(&mut self){self.cancel.store(true,Ordering::Release);}}
fn source_current(project:&StudyProject,request:&ClaimRequest)->bool{
    project.try_snapshot().is_ok_and(|p|p.id==request.project_id&&p.generation==request.project_generation&&p.references.iter().find(|r|r.id==request.reference_id).and_then(|r|r.current()).is_some_and(|r|r.status==crate::study_project::ReferenceStatus::Attached&&r.literature.unit_id==request.source_key.unit_id&&r.literature.revision==request.source_key.revision))
        &&research_validation_key(project.bound_library(),&request.source_key.unit_id,request.source_key.revision).is_ok_and(|k|k==request.source_key)
}
pub(crate) fn capture(project:&StudyProject,request:&ClaimRequest,guard:&ResultGuard,cancel:&dyn Fn()->bool)->Result<String>{
    request.validate()?;let current=||cancel()&&source_current(project,request);
    ensure!(current(),"Selected original unavailable or scope changed");
    let reader=LibraryReader::open(project.bound_library())?;
    let quote=match &request.source{
        ClaimSource::Plaintext{selection:s}=>{
            let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=&s.locator else{anyhow::bail!("Original attachment required")};
            let (_,_,valid,bytes)=reader.capture_agent_plaintext_stream_exact(&s.unit_id,s.revision,attachment_id,*version,sha256,Some((s.offset,s.length)),None,None)?;
            ensure!(valid==Some(true)&&bytes.len()==s.length as usize,"Original UTF-8 excerpt unavailable");String::from_utf8(bytes)?
        },
        ClaimSource::PdfRegion{selection:s}=>{
            let snapshot=crate::attachment_source::capture_pdf_region(&reader,s,None,None,&current)?;
            snapshot.verified_text().context("Original PDF native text unavailable")?.to_owned()
        }
    };
    ensure!(bounded(&quote,MAX_QUOTE)&&sha(quote.as_bytes())==request.quote_sha256&&current(),"Selected original excerpt digest or scope differs");
    guard.check_bytes(quote.as_bytes())?;guard.check_bytes(request.claim.as_bytes())?;Ok(quote)
}
pub(crate) fn current(project:&StudyProject,request:&ClaimRequest)->bool{source_current(project,request)}

// No new PDF render/stage, no unbounded original Vec. The existing Core
// original-proof implementations establish the *same* reviewed version/SHA.
// This final proof is once per admitted claim, performed outside scheduler
// and ACP state locks, immediately before the ACP writer queue check.
fn verify_original_for_wire(project:&StudyProject,request:&ClaimRequest,live:&dyn Fn()->bool)->Result<()> {
    ensure!(live(),"Claim disclosure revoked");request.validate()?;
    let reader=LibraryReader::open(project.bound_library())?;
    match &request.source{
        ClaimSource::Plaintext{selection:s}=>{
            let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=&s.locator else{anyhow::bail!("Original attachment required")};
            let (_,_,valid,bytes)=reader.capture_agent_plaintext_stream_exact(&s.unit_id,s.revision,attachment_id,*version,sha256,Some((s.offset,s.length)),None,None)?;
            ensure!(valid==Some(true)&&bytes.len()==s.length as usize&&sha(&bytes)==request.quote_sha256,"Original excerpt differs before dispatch");
        },
        ClaimSource::PdfRegion{selection:s}=>{
            if cfg!(unix){reader.verify_agent_pdf_original_exact(&s.id,s.expected_revision,&s.attachment_id,s.version,&s.sha256,None,None,None,live)?;}
            else{reader.capture_agent_attachment_original_exact(&s.id,s.expected_revision,&s.attachment_id,s.version,&s.sha256,None,None,None)?;}
        },
    }
    ensure!(live(),"Claim disclosure revoked during source verification");Ok(())
}
// The existing 512 MiB plaintext scan has a bounded file size but no
// per-chunk cancellation callback. Never tie up the actual ACP sender
// awaiting a stalled disk indefinitely. A timed-out detached local reader
// retains its process-global slot until it returns; no retry is automatic.
const MAX_WIRE_PROOFS:usize=2;
const WIRE_PROOF_DEADLINE:Duration=Duration::from_secs(15);
static WIRE_PROOFS:AtomicUsize=AtomicUsize::new(0);
struct WireProofSlot;
impl WireProofSlot{fn acquire()->Option<Self>{WIRE_PROOFS.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|(n<MAX_WIRE_PROOFS).then_some(n+1)).ok().map(|_|Self)}}
impl Drop for WireProofSlot{fn drop(&mut self){WIRE_PROOFS.fetch_sub(1,Ordering::AcqRel);}}
/// A separate final worker fence: bounded actual original proof, then
/// recheck the exact live association, selected source, actor, route and
/// disclosure policy. A userspace check cannot eliminate an external OS
/// mutation between the last proof/admission and pipe delivery.
pub(crate) fn wire_original_check(project:&StudyProject,request:&ClaimRequest,association:&ResidentAssociationLease,authority:&OwnedTurnGuard)->bool{
    if !authority(){return false}
    let Some(slot)=WireProofSlot::acquire()else{return false};
    let deadline=Instant::now()+WIRE_PROOF_DEADLINE;
    let cancel=Arc::new(AtomicBool::new(false));let worker_cancel=cancel.clone();
    let project=project.clone();let request=request.clone();let worker_scope=association.clone();
    let (tx,rx)=mpsc::sync_channel(1);
    let spawn=std::thread::Builder::new().name("claim-wire-original-proof".into()).spawn(move||{
        let _slot=slot;
        let live=||!worker_cancel.load(Ordering::Acquire)&&Instant::now()<deadline&&worker_scope.not_revoked();
        let accepted=verify_original_for_wire(&project,&request,&live).is_ok();
        let _=tx.send(accepted);
    });
    let Ok(join)=spawn else{return false};
    // Join only after a terminal receipt. Otherwise drop the handle (the
    // detached read has no sender authority and retains the bounded slot).
    loop{
        if !association.not_revoked()||Instant::now()>=deadline{cancel.store(true,Ordering::Release);return false}
        match rx.recv_timeout(Duration::from_millis(50)){
            Ok(ok)=>{let clean=join.join().is_ok();return ok&&clean&&Instant::now()<deadline&&authority()},
            Err(mpsc::RecvTimeoutError::Timeout)=>{},
            Err(mpsc::RecvTimeoutError::Disconnected)=>return false,
        }
    }
}

/// A historical assessment is never invalidated or rewritten merely because
/// the current library changed. This owner-facing metadata status is not a
/// fresh original-content verification and does not authorize disclosure.
#[derive(Clone,Copy,Debug,Eq,PartialEq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum ClaimEvidenceAvailability{
    CurrentExactManifest,HistoricalLocatorMetadataOnly,Unresolved,
}
pub fn inspect_claim_evidence(project:&StudyProject,request:&ClaimRequest)->Result<ClaimEvidenceAvailability>{
    request.validate()?;
    let p=project.try_snapshot()?;
    ensure!(p.id==request.project_id,"Claim evidence from another research");
    // Restore preserves original UUID/history. A different UUID or title/DOI
    // match cannot silently satisfy the old original-attachment selection.
    let linked=p.references.iter().find(|r|r.id==request.reference_id).is_some_and(|r|r.history.iter().any(|v|v.literature.unit_id==request.source_key.unit_id&&v.literature.revision==request.source_key.revision));
    if !linked{return Ok(ClaimEvidenceAvailability::Unresolved)}
    let reader=LibraryReader::open(project.bound_library())?;
    let Ok(m)=reader.historical_manifest(&request.source_key.unit_id,request.source_key.revision)else{return Ok(ClaimEvidenceAvailability::Unresolved)};
    let (attachment,version,sha)=match &request.source{
        ClaimSource::Plaintext{selection:s}=>{let AgentSourceLocator::AttachmentUtf8{attachment_id,version,sha256}=&s.locator else{return Ok(ClaimEvidenceAvailability::Unresolved)};(attachment_id,*version,sha256)},
        ClaimSource::PdfRegion{selection:s}=>(&s.attachment_id,s.version,&s.sha256)
    };
    if !m.attachments.iter().any(|a|&a.id==attachment&&a.version==version&&&a.sha256==sha){return Ok(ClaimEvidenceAvailability::Unresolved)}
    // Only the current exact raw manifest digest already has a public Core
    // proof. Historical parsed metadata is not a raw-byte digest proof.
    let Ok(latest)=reader.load(&request.source_key.unit_id)else{return Ok(ClaimEvidenceAvailability::Unresolved)};
    if latest.revision==request.source_key.revision{
        if research_validation_key(reader.root(),&request.source_key.unit_id,request.source_key.revision).is_ok_and(|k|k==request.source_key){
            Ok(ClaimEvidenceAvailability::CurrentExactManifest)
        }else{Ok(ClaimEvidenceAvailability::Unresolved)}
    }else if latest.revision>request.source_key.revision{Ok(ClaimEvidenceAvailability::HistoricalLocatorMetadataOnly)}
    else{Ok(ClaimEvidenceAvailability::Unresolved)}
}


#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn actual_original_excerpt_hash_and_structured_reply_are_exact()->Result<()>{
        use litshop_core::{Library,Metadata};
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let project=StudyProject::create(&td.path().join("studies"),lib.root(),"Claim source","")?;
        let id=lib.create_with_metadata("Fixture",Metadata::default())?;
        let body="前文。原始证据：测量值为42。后文。";
        let quote="原始证据：测量值为42。";
        let file=td.path().join("source.txt");std::fs::write(&file,body)?;lib.add_attachment(&id,&file)?;
        let manifest=lib.load(&id)?;let a=&manifest.attachments[0];
        let p=project.link(project.snapshot()?.generation,crate::study_project::LiteratureSnapshot::from_manifest(&manifest)?)?;
        let reference=p.references[0].id.clone();let lease=ResidentAssociationLease::prepare(&project,&p,&[reference.clone()],true)?;
        let actor=ResearchValidationActor{project_id:p.id.clone(),project_generation:p.generation,task_id:uuid::Uuid::new_v4().to_string(),attempt_id:uuid::Uuid::new_v4().to_string(),session_epoch:uuid::Uuid::new_v4().to_string(),coordinator_epoch:uuid::Uuid::new_v4().to_string()};
        let source=ClaimSource::Plaintext{selection:AgentSourceSelection{unit_id:id.clone(),revision:manifest.revision,locator:AgentSourceLocator::AttachmentUtf8{attachment_id:a.id.clone(),version:a.version,sha256:a.sha256.clone()},offset:"前文。".len() as u64,length:quote.len() as u32}};
        let guard=ResultGuard::default();
        let review=ClaimReview::prepare(&lease,actor.clone(),&reference,source.clone(),quote,"测量值为42".into(),None,&guard)?;
        let r=review.request();assert_eq!(capture(&project,r,&guard,&||true)?,quote);assert_eq!(inspect_claim_evidence(&project,r)?,ClaimEvidenceAvailability::CurrentExactManifest);
        assert!(capture(&project,r,&guard,&||false).is_err());
        let authority:OwnedTurnGuard=Arc::new(||true);
        assert!(wire_original_check(&project,r,&lease,&authority));
        // Test the actual stored fixture, not its import source. Metadata and
        // selected quote unchanged, but a same-size out-of-band edit outside
        // the selection must still fail the final full-original fence.
        let original=lib.verified_attachment_path(&id,&a.id)?;
        let bytes=std::fs::read(&original)?;let mut corrupt=bytes.clone();corrupt[0]^=1;
        // Only this disposable fixture is modified, restore the original mode.
        let permissions=std::fs::metadata(&original)?.permissions();
        #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;let mut writable=permissions.clone();writable.set_mode(writable.mode()|0o200);std::fs::set_permissions(&original,writable)?;}
        #[cfg(windows)]{let mut writable=permissions.clone();writable.set_readonly(false);std::fs::set_permissions(&original,writable)?;}
        std::fs::write(&original,&corrupt)?;assert!(current(&project,r));
        assert!(!wire_original_check(&project,r,&lease,&authority));
        std::fs::write(&original,&bytes)?;std::fs::set_permissions(&original,permissions)?;assert!(wire_original_check(&project,r,&lease,&authority));
        let deny:OwnedTurnGuard=Arc::new(||false);assert!(!wire_original_check(&project,r,&lease,&deny));
        let wrong=ClaimReview::prepare(&lease,actor,&reference,source,"伪造了原文","测量值为42".into(),None,&guard)?;
        assert!(capture(&project,wrong.request(),&guard,&||true).is_err());
        let response=serde_json::json!({"claim_id":r.id,"grade":"partial","reason":"仅限已选原文"}).to_string();
        assert_eq!(ClaimJudgment::parse(&response,&r.id,&guard)?.grade,ClaimGrade::Partial);
        assert!(ClaimJudgment::parse(&response,&uuid::Uuid::new_v4().to_string(),&guard).is_err());
        assert!(ClaimJudgment::parse(&format!("Text {response}"),&r.id,&guard).is_err());
        assert!(ClaimJudgment::parse(&format!("{{\"claim_id\":\"{}\",\"grade\":\"supported\",\"grade\":\"partial\",\"reason\":\"duplicate\"}}",r.id),&r.id,&guard).is_err());
        // Revision change is a hard fence even though old original bytes
        // may remain recoverable in the immutable literature unit history.
        std::fs::write(td.path().join("another.txt"),"New attachment")?;lib.add_attachment(&id,&td.path().join("another.txt"))?;
        assert!(capture(&project,r,&guard,&||true).is_err());let stale_authority:OwnedTurnGuard=Arc::new({let p=project.clone();let q=r.clone();move||current(&p,&q)});assert!(!wire_original_check(&project,r,&lease,&stale_authority));assert_eq!(inspect_claim_evidence(&project,r)?,ClaimEvidenceAvailability::HistoricalLocatorMetadataOnly);
        Ok(())
    }
}
