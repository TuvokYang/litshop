//! Owner-facing application service for sealed research result literature.
//! It delegates publication and recovery proof to the existing Core writer
//! and the staged ResearchArchiveReview. No API/Agent capability is issued
//! here. An application handler must authenticate its owner before calling
//! a method with owner_approved=true; JSON identities/digests are not grants.
use crate::{
    research_result::{ArchivePreview, ArchivedFile, ResearchArchiveReview, ResearchResultManifest,
        ResultFileRole, ResultFileSelection, WorkspaceSnapshotRef},
    study_project::StudyProject,
    study_scheduler::StudyStore,
    study_workspace::{WorkspaceRights,WorkspaceLease,EntryKind,RelativePath},
};
use anyhow::{ensure,Context,Result};
use litshop_core::{Library,LibraryReader,ResearchResultCandidateCursor,MAX_RESEARCH_RESULT_CANDIDATES,RESEARCH_RESULT_ITEM_TYPE};
use serde::{Deserialize,Serialize};

const MAX_PAGE:usize=128;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveRequest{
    pub title:String,pub selected:Vec<ArchiveFileRequest>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub remote_snapshot:Option<WorkspaceSnapshotRef>,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveFileRequest{pub path:String,pub role:ResultFileRole}

#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ArchiveReviewView{
    pub preview:ArchivePreview,
    pub review_sha256:String,
}
/// An opaque, nonserializable, one-shot stage owned by the application. An
/// owner modal may keep this object privately and show only ArchiveReviewView.
pub struct PendingArchive{
    review:ResearchArchiveReview,
    view:ArchiveReviewView,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveConfirmation{
    pub candidate_unit_id:String,pub review_sha256:String,pub approved:bool,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultSummary{
    pub unit_id:String,pub revision:u64,pub title:String,
    pub project_id:String,pub project_generation:u64,pub schedule_revision:u64,
    pub report_path:String,pub file_count:usize,pub total_bytes:u64,
    pub owner_confirmed_ms:u64,pub review_sha256:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultPage{
    /// A validated manifest projection, not a payload verification receipt.
    pub items:Vec<ResultSummary>,pub total:usize,pub next_offset:Option<usize>,
}
/// Read-only, bounded published library projection. Type-only legacy rows
/// are not publications. A valid manifest seal does not itself certify the
/// original attachment bytes, which are checked only on explicit selection.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct SealedResultListRow{
    pub summary:ResultSummary,
    pub attached_refs:usize,pub missing_refs:usize,pub detached_refs:usize,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct SealedResultPage{
    pub generation:String,pub items:Vec<SealedResultListRow>,pub next:Option<ResearchResultCandidateCursor>,
    pub examined:usize,pub legacy_unsealed:usize,pub unverified:usize,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct ResultSelection{
    pub summary:ResultSummary,pub manifest:ResearchResultManifest,
    /// UI selects this stable native library record (not a name or path).
    pub selected_unit_id:String,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
#[serde(tag="status",rename_all="snake_case")]
pub enum ArchiveCommitOutcome{
    Published{selection:ResultSelection},
    Denied{candidate_unit_id:String},
    /// A failure/late cancellation may follow the canonical rename.
    /// Never automatically retry: inspect this candidate ID or explicitly
    /// rebuild the index, which remains derivable from .lit units.
    NeedsInspection{candidate_unit_id:String,expected_review_sha256:String},
}

fn summary(m:&ResearchResultManifest)->Result<ResultSummary>{
    let c=&m.contents;
    let report=c.files.iter().find(|f|f.role==ResultFileRole::FinalReport).context("Archive report missing")?;
    let bytes=c.files.iter().try_fold(0u64,|n,f|n.checked_add(f.size)).context("Archive size overflow")?;
    Ok(ResultSummary{unit_id:m.unit_id.clone(),revision:m.unit_revision,title:c.title.clone(),project_id:c.project_id.clone(),
        project_generation:c.project_generation,schedule_revision:c.schedule_revision,report_path:report.path.clone(),file_count:c.files.len(),
        total_bytes:bytes,owner_confirmed_ms:m.owner_confirmed_ms,review_sha256:m.reviewed_sha256.clone()})
}
pub fn prepare_archive(library:&Library,project:&StudyProject,store:&StudyStore,request:ArchiveRequest,owner_approved:bool,current:&dyn Fn()->bool)->Result<PendingArchive>{
    let review=ResearchArchiveReview::prepare_with_snapshot(library,project,store,&request.title,
        request.selected.into_iter().map(|f|ResultFileSelection{path:f.path,role:f.role}).collect(),
        request.remote_snapshot,owner_approved,current)?;
    let view=ArchiveReviewView{preview:review.preview().clone(),review_sha256:review.preview().review_sha256()?};
    Ok(PendingArchive{review,view})
}
impl PendingArchive{
    pub fn view(&self)->&ArchiveReviewView{&self.view}
    pub(crate) fn bind_proposal(self,id:&str)->Result<Self>{
        let review=self.review.bind_proposal(id)?;
        let view=ArchiveReviewView{preview:review.preview().clone(),review_sha256:review.preview().review_sha256()?};
        Ok(Self{review,view})
    }
    /// Optional owner-only evidence preview. Only previously selected bytes
    /// matching the same review digest can be shown; not an arbitrary read.
    pub fn read_selected_file(&self,relative:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<Vec<u8>>{
        self.review.review_selected_file(relative,owner_approved,current)
    }
    pub fn cancel(self)->ArchiveCommitOutcome{
        ArchiveCommitOutcome::Denied{candidate_unit_id:self.view.preview.unit_id.clone()}
    }
    /// Consumes the one-shot stage even on failure. Approval must match the
    /// actual displayed candidate ID and digest and the current owner scope.
    pub fn confirm(self,library:&mut Library,project:&StudyProject,store:&StudyStore,confirmation:ArchiveConfirmation,current:&dyn Fn()->bool)->Result<ArchiveCommitOutcome>{
        let id=self.view.preview.unit_id.clone();let hash=self.view.review_sha256.clone();
        if !confirmation.approved||!current(){return Ok(self.cancel());}
        ensure!(confirmation.candidate_unit_id==id&&confirmation.review_sha256==hash,"Confirmation does not match the exact archive preview");
        if let Some(proposal_id)=&self.view.preview.contents.proposal_id{
            // Return a definite AlreadyPublished denial (with the actual
            // canonical result ID) before any attempt to publish this
            // candidate. The archive core repeats the guard at commit.
            crate::research_result_tools::ensure_proposal_unpublished(library,&self.view.preview.contents.project_id,proposal_id,current)?;
            let p=crate::research_result_tools::proposal_current(project,store,proposal_id)?;
            ensure!(crate::research_result_tools::proposal_matches(&p,&self.view.preview),"Result proposal changed after review");
        }
        let result=self.review.archive(library,project,store,&hash,true,current);
        // If the canonical unit exists despite a late failure, only return a
        // usable selection after verifying it and the exact reviewed seal.
        // A canceled caller receives a recoverable inspection receipt.
        if current(){
            if let Ok(selection)=select_result(library,&id,true,current){
                if selection.summary.review_sha256==hash&&(result.as_ref().is_ok_and(|r|r==&id)||result.is_err()){
                    return Ok(ArchiveCommitOutcome::Published{selection});
                }
            }
        }
        Ok(ArchiveCommitOutcome::NeedsInspection{candidate_unit_id:id,expected_review_sha256:hash})
    }
}
/// Use the same committed type-index candidates and domain seal as the
/// native RPC published-result folder. Cursor progress is based on examined
/// candidates, including unsealed legacy and failed domain verification.
/// A corrupt canonical/index witness fails the page closed rather than
/// inventing a cursor over an unreadable physical record.
pub fn list_sealed_results(reader:&LibraryReader,after:Option<&ResearchResultCandidateCursor>,limit:usize,current:&dyn Fn()->bool)->Result<SealedResultPage>{
    ensure!((1..=MAX_RESEARCH_RESULT_CANDIDATES).contains(&limit)&&current(),"Invalid or canceled sealed result page");
    let found=reader.read_research_result_candidates(after,limit)?;
    let examined=found.manifests.len();let mut items=Vec::new();let mut legacy_unsealed=0;let mut unverified=0;
    for m in found.manifests{
        ensure!(current(),"Sealed result list canceled");
        if !litshop_core::is_sealed_research_result(&m){legacy_unsealed+=1;continue}
        let verified=(||->Result<SealedResultListRow>{
            use crate::study_project::ReferenceStatus;
            let manifest=ResearchResultManifest::from_unit(&m)?;
            let (mut attached_refs,mut missing_refs,mut detached_refs)=(0,0,0);
            for r in &manifest.contents.references{
                match r.current().context("Missing archived literature version")?.status{
                    ReferenceStatus::Attached=>attached_refs+=1,ReferenceStatus::Missing=>missing_refs+=1,ReferenceStatus::Detached=>detached_refs+=1,
                }
            }
            Ok(SealedResultListRow{summary:summary(&manifest)?,attached_refs,missing_refs,detached_refs})
        })();
        match verified{Ok(row)=>items.push(row),Err(_)=>unverified+=1}
    }
    ensure!(current()&&reader.research_result_candidate_generation()?==found.generation&&current(),"Sealed result page changed; reload library");
    ensure!(items.len()+legacy_unsealed+unverified==examined,"Incomplete sealed result disposition");
    Ok(SealedResultPage{generation:found.generation,items,next:found.next,examined,legacy_unsealed,unverified})
}
/// Full verification on an explicitly selected current published row. Exact
/// indexed identity and seal are rechecked before and after payload hashing;
/// unlike the legacy selection path, this does not enumerate ordinary units.
pub fn select_listed_sealed_result(library:&Library,generation:&str,expected:&ResultSummary,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultSelection>{
    ensure!(owner_approved&&current(),"Explicit current result selection required");
    let reader=LibraryReader::open(library.root())?;
    let check=||->Result<litshop_core::UnitManifest>{
        ensure!(current()&&reader.research_result_candidate_generation()?==generation,"Sealed result page changed; reload library");
        let mut rows=reader.load_many_exact(&[(expected.unit_id.clone(),expected.revision)],None,None)?;
        let m=rows.pop().context("Exact sealed result unavailable")?;
        ensure!(litshop_core::is_sealed_research_result(&m),"Result is not sealed");
        Ok(m)
    };
    let before=check()?;let manifest=ResearchResultManifest::from_unit(&before)?;
    ensure!(summary(&manifest)?==*expected,"Sealed result review changed");
    library.verify_unit(&expected.unit_id)?;
    ensure!(check()?==before&&reader.research_result_candidate_generation()?==generation&&current(),"Result changed during verification");
    Ok(ResultSelection{summary:expected.clone(),manifest,selected_unit_id:expected.unit_id.clone()})
}
/// Explicit owner action on a previously verified detail item: use a fresh
/// committed index generation but require the exact selected summary/seal.
/// Unrelated literature updates do not silently retarget the selected unit.
fn verify_current_sealed_selection(library:&Library,expected:&ResultSummary,owner_approved:bool,current:&dyn Fn()->bool)->Result<(LibraryReader,String,ResultSelection)>{
    ensure!(owner_approved&&current(),"Explicit selected result required");
    let reader=LibraryReader::open(library.root())?;let generation=reader.research_result_candidate_generation()?;
    let selected=select_listed_sealed_result(library,&generation,expected,true,current)?;
    Ok((reader,generation,selected))
}
/// Exact selected archive file preview. The bound manifest provides the only
/// permitted relative name and size. No original workspace or arbitrary
/// path access, and no payload delivery after the selected seal changed.
pub fn read_selected_sealed_result_file(library:&Library,expected:&ResultSummary,path:&str,max_bytes:u64,owner_approved:bool,current:&dyn Fn()->bool)->Result<Vec<u8>>{
    ensure!(max_bytes>0&&max_bytes<=crate::research_result::MAX_RESULT_FILE_BYTES as u64,"Invalid archived file limit");
    let (reader,generation,selected)=verify_current_sealed_selection(library,expected,owner_approved,current)?;
    let file=selected.manifest.contents.files.iter().find(|f|f.path==path).context("Archive file not in selected result")?;
    ensure!(file.size<=max_bytes&&current(),"Selected archive file exceeds preview limit");
    let bytes=crate::research_result::read_archived_file(library,&expected.unit_id,path,true)?;
    ensure!(current()&&reader.research_result_candidate_generation()?==generation,"Selected result changed during preview");
    let mut rows=reader.load_many_exact(&[(expected.unit_id.clone(),expected.revision)],None,None)?;
    let manifest=ResearchResultManifest::from_unit(&rows.pop().context("Selected result unavailable")?)?;
    use sha2::{Digest,Sha256};
    ensure!(manifest==selected.manifest&&summary(&manifest)?==*expected&&bytes.len() as u64==file.size&&format!("{:x}",Sha256::digest(&bytes))==file.sha256&&reader.research_result_candidate_generation()?==generation&&current(),"Selected result changed during preview");
    Ok(bytes)
}
/// Exact completed-attempt identity present in a verified immutable result.
/// This is an identity, never authorization. The project generation is that
/// of the published group archive, NOT a guessed task launch generation.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ArchivedAttemptIdentity{
    pub project_id:String,pub project_generation:u64,pub task_id:String,pub task_revision:u64,
    pub attempt_id:String,pub ended_ms:u64,pub result_sha256:String,
}
impl ArchivedAttemptIdentity{
    /// Projection from a selected result, not a lookup by model text/name.
    /// Invalidated/service/non-success rows are not completed result owners.
    pub fn from_selection(selected:&ResultSelection,task_id:&str,attempt_id:&str)->Result<Self>{
        ensure!(selected.selected_unit_id==selected.summary.unit_id&&summary(&selected.manifest)?==selected.summary,
            "Selected archive identity mismatch");
        let c=&selected.manifest.contents;
        let t=c.tasks.iter().find(|t|t.id==task_id&&t.run_id.as_deref()==Some(attempt_id)&&t.status==crate::study_scheduler::TaskStatus::Succeeded)
            .context("Exact completed attempt not in this archive")?;
        let ended_ms=t.ended_ms.filter(|ms|*ms>0).context("Archived attempt completion unavailable")?;
        let result_sha256=t.result_sha256.as_ref().context("Archived attempt result unavailable")?.clone();
        ensure!(t.revision>0&&!attempt_id.is_empty()&&result_sha256.len()==64&&result_sha256.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)),
            "Archived attempt receipt mismatch");
        Ok(Self{project_id:c.project_id.clone(),project_generation:c.project_generation,task_id:t.id.clone(),
            task_revision:t.revision,attempt_id:attempt_id.into(),ended_ms,result_sha256})
    }
}
/// Existing archive schema contains a group file list, not task→file
/// provenance. A selected attempt is a navigation context only. A caller may
/// present these as the research's archived evidence, never as files produced
/// by this individual task or as a replacement for actual task artifacts.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ArchivedEvidenceScope{
    ResearchGroup,
    /// Exact same original path+digest is proven by this completed
    /// attempt's immutable local receipt. This does not assert exclusive
    /// authorship, or recover unsealed/earlier bytes.
    TaskAttempt,
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ArchivedAttemptEvidenceChoice{
    pub choice_id:String,pub display_path:String,pub role:ResultFileRole,pub size:u64,
    pub scope:ArchivedEvidenceScope,
}
struct HeldArchivedEvidenceChoice{offer:ArchivedAttemptEvidenceChoice,file:ArchivedFile}
/// Private application owner state for a verified selected .lit result.
/// No serialization, provider/tool capability, active lease, or workspace
/// access. The application must supply its actual authenticated current
/// owner guard and a genuine explicit action at admission and every read.
pub struct ArchivedAttemptEvidenceOwner{
    library_root:std::path::PathBuf,expected:ResultSummary,attempt:ArchivedAttemptIdentity,
    choices:Vec<HeldArchivedEvidenceChoice>,retired:bool,
}
pub struct ArchivedAttemptEvidenceRead{
    pub attempt:ArchivedAttemptIdentity,pub offer:ArchivedAttemptEvidenceChoice,pub bytes:Vec<u8>,
}
/// This deliberately does not search for every result associated with a task.
/// The caller already selected the exact published result and actual
/// archived attempt. Fresh verify_current_sealed_selection provides the
/// authoritative manifest and unit digest before any alias is issued.
pub fn prepare_archived_attempt_evidence(library:&Library,expected:&ResultSummary,attempt:&ArchivedAttemptIdentity,
    owner_approved:bool,current:&dyn Fn()->bool)->Result<ArchivedAttemptEvidenceOwner>{
    let (_,_,selected)=verify_current_sealed_selection(library,expected,owner_approved,current)?;
    ensure!(ArchivedAttemptIdentity::from_selection(&selected,&attempt.task_id,&attempt.attempt_id)?==*attempt&&current(),
        "Archived attempt identity changed");
    let choices=selected.manifest.contents.files.into_iter().map(|file|HeldArchivedEvidenceChoice{
        offer:ArchivedAttemptEvidenceChoice{choice_id:uuid::Uuid::new_v4().to_string(),display_path:file.path.clone(),
            role:file.role,size:file.size,scope:ArchivedEvidenceScope::ResearchGroup},file
    }).collect::<Vec<_>>();
    ensure!(!choices.is_empty()&&choices.len()<=crate::research_result::MAX_RESULT_FILES&&current(),
        "Archived evidence selection unavailable");
    // Aliases cannot be ambiguous even on an improbable RNG collision.
    let distinct=choices.iter().map(|c|c.offer.choice_id.as_str()).collect::<std::collections::BTreeSet<_>>();
    ensure!(distinct.len()==choices.len(),"Duplicate archived evidence choice");
    Ok(ArchivedAttemptEvidenceOwner{library_root:library.root().to_path_buf(),expected:expected.clone(),attempt:attempt.clone(),
        choices,retired:false})
}
impl ArchivedAttemptEvidenceOwner{
    pub fn attempt(&self)->&ArchivedAttemptIdentity{&self.attempt}
    pub fn choices(&self)->impl Iterator<Item=&ArchivedAttemptEvidenceChoice>{self.choices.iter().map(|c|&c.offer)}
    pub fn retire(&mut self){self.retired=true;self.choices.clear();}
    /// Consume one exact issued choice before reading. Unknown aliases are
    /// not filesystem paths. A denial, changed library/current scope, or
    /// failed actual content check retires the whole owner. No retries or
    /// automatic discovery of an unreviewed alternative.
    pub fn read_choice(&mut self,library:&Library,choice_id:&str,max_bytes:u64,owner_approved:bool,current:&dyn Fn()->bool)
        ->Result<ArchivedAttemptEvidenceRead>{
        if self.retired||!owner_approved||library.root()!=self.library_root||!current(){
            self.retire();anyhow::bail!("Archived evidence owner unavailable");
        }
        let index=self.choices.iter().position(|c|c.offer.choice_id==choice_id).context("Unknown or consumed archived evidence choice")?;
        let held=self.choices.remove(index);
        let bytes=read_selected_sealed_result_file(library,&self.expected,&held.file.path,max_bytes,true,current);
        // Existing reader rechecks the complete exact selected seal, exact
        // manifest membership, attachment size and SHA-256, and current
        // index/owner before returning. No second path-based byte reader.
        if !current()||bytes.is_err(){self.retire();}
        let bytes=bytes?;
        ensure!(!self.retired,"Archived evidence owner retired");
        Ok(ArchivedAttemptEvidenceRead{attempt:self.attempt.clone(),offer:held.offer,bytes})
    }
}
use crate::study_project::StudySnapshot as ProjectSnapshot;
use crate::study_scheduler::CompletedAttemptArtifactProvenance;

/// Exact local journal receipt and the immutable archive must agree on the
/// actual completion, not merely the task's UUID or a matching filename.
fn verify_sealed_task_provenance(attempt:&ArchivedAttemptIdentity,proof:&CompletedAttemptArtifactProvenance)->Result<()>{
    ensure!(proof.project_id==attempt.project_id&&proof.project_generation>0&&proof.project_generation<=attempt.project_generation
        &&proof.task_id==attempt.task_id&&proof.attempt_id==attempt.attempt_id
        &&proof.claim_revision>0&&proof.claim_revision<proof.finish_revision&&proof.finish_revision==attempt.task_revision
        &&proof.committed_ms==attempt.ended_ms&&proof.result_sha256==attempt.result_sha256,
        "Sealed archive and actual completed attempt differ");
    Ok(())
}
fn sealed_file_has_task_receipt(file:&ArchivedFile,proof:&CompletedAttemptArtifactProvenance)->bool{
    // Deliberately case-exact and no basename/normalized path/hash-only
    // matching. Multiple genuine receipts for the same path and bytes
    // still select the single actual sealed attachment; no exclusive
    // authorship or restoration of intermediate versions is asserted.
    proof.receipts.iter().any(|receipt|receipt.project_id==proof.project_id
        &&receipt.generation==proof.project_generation&&receipt.path==file.path&&receipt.sha256==file.sha256)
}
/// Selected result read-only owner, restricted to files for which this exact
/// successful attempt has a durable committed mutation receipt. Local
/// provenance is not portable in a legacy .lit: no corresponding verified
/// local journal means unavailable, never group evidence fallback.
/// This wraps the existing exact sealed-file read admission, not a second
/// byte reader or an old workspace lease.
pub struct SealedTaskArtifactOwner{
    inner:ArchivedAttemptEvidenceOwner,project:StudyProject,expected_project:ProjectSnapshot,
    proof:CompletedAttemptArtifactProvenance,
}
/// Called only after an explicit current application owner selected the
/// already-published archive and actual task/attempt. Returns None for
/// missing receipts or no exact matching archived files. No write/export,
/// provider access, original workspace read, or permission grant.
pub fn prepare_sealed_task_artifacts(library:&Library,project:&StudyProject,expected_project:&ProjectSnapshot,
    expected:&ResultSummary,attempt:&ArchivedAttemptIdentity,owner_approved:bool,current:&dyn Fn()->bool)
    ->Result<Option<SealedTaskArtifactOwner>>{
    ensure!(owner_approved&&current()&&project.bound_library()==library.root()
        &&expected_project.id==attempt.project_id&&attempt.project_generation<=expected_project.generation,
        "Explicit current task artifact selection required");
    let (_,_,selected)=verify_current_sealed_selection(library,expected,true,current)?;
    ensure!(ArchivedAttemptIdentity::from_selection(&selected,&attempt.task_id,&attempt.attempt_id)?==*attempt,
        "Archived attempt identity changed");
    let Some(proof)=crate::study_scheduler::resolve_archived_attempt_artifact_provenance(project,expected_project,
        attempt.project_generation,&attempt.task_id,&attempt.attempt_id,attempt.task_revision,true,current)? else{return Ok(None)};
    verify_sealed_task_provenance(attempt,&proof)?;
    let choices=selected.manifest.contents.files.into_iter().filter(|file|sealed_file_has_task_receipt(file,&proof))
        .map(|file|HeldArchivedEvidenceChoice{
            offer:ArchivedAttemptEvidenceChoice{choice_id:uuid::Uuid::new_v4().to_string(),display_path:file.path.clone(),
                role:file.role,size:file.size,scope:ArchivedEvidenceScope::TaskAttempt},file
        }).collect::<Vec<_>>();
    if choices.is_empty(){return Ok(None)}
    ensure!(current()&&choices.len()<=crate::research_result::MAX_RESULT_FILES,"Task artifact selection unavailable");
    let distinct=choices.iter().map(|c|c.offer.choice_id.as_str()).collect::<std::collections::BTreeSet<_>>();
    ensure!(distinct.len()==choices.len(),"Duplicate task artifact choice");
    let inner=ArchivedAttemptEvidenceOwner{library_root:library.root().to_path_buf(),expected:expected.clone(),
        attempt:attempt.clone(),choices,retired:false};
    Ok(Some(SealedTaskArtifactOwner{inner,project:project.clone(),expected_project:expected_project.clone(),proof}))
}
impl SealedTaskArtifactOwner{
    pub fn attempt(&self)->&ArchivedAttemptIdentity{self.inner.attempt()}
    pub fn choices(&self)->impl Iterator<Item=&ArchivedAttemptEvidenceChoice>{self.inner.choices()}
    /// Whether the bounded original capture omitted receipts. Even true
    /// does not claim that all produced files were selected for publication.
    pub fn capture_complete(&self)->bool{self.proof.capture_complete}
    pub fn retire(&mut self){self.inner.retire();}
    fn revalidate(&self,library:&Library,current:&dyn Fn()->bool)->Result<()>{
        ensure!(!self.inner.retired&&current()&&self.project.bound_library()==library.root()
            &&library.root()==self.inner.library_root,"Task artifact owner unavailable");
        let attempt=self.inner.attempt();
        let actual=crate::study_scheduler::resolve_archived_attempt_artifact_provenance(&self.project,&self.expected_project,
            attempt.project_generation,&attempt.task_id,&attempt.attempt_id,attempt.task_revision,true,current)?
            .context("Actual completed artifact provenance unavailable")?;
        verify_sealed_task_provenance(attempt,&actual)?;
        ensure!(actual==self.proof&&current(),"Task artifact provenance changed");
        Ok(())
    }
    pub fn read_choice(&mut self,library:&Library,choice_id:&str,max_bytes:u64,owner_approved:bool,current:&dyn Fn()->bool)
        ->Result<ArchivedAttemptEvidenceRead>{
        let result=(||{
            ensure!(owner_approved&&current(),"Explicit current task artifact read required");
            ensure!(self.inner.choices.iter().any(|c|c.offer.choice_id==choice_id
                &&c.offer.scope==ArchivedEvidenceScope::TaskAttempt&&sealed_file_has_task_receipt(&c.file,&self.proof)),
                "Unknown or consumed task artifact choice");
            self.revalidate(library,current)?;
            // Byte proof remains on the existing immutable .lit service.
            // Consume exact owner alias; no filesystem or content fallback.
            let read=self.inner.read_choice(library,choice_id,max_bytes,true,current)?;
            self.revalidate(library,current)?;
            ensure!(read.offer.scope==ArchivedEvidenceScope::TaskAttempt,"Task artifact scope changed");
            Ok(read)
        })();
        if result.is_err(){self.retire();}
        result
    }
}
#[cfg(test)]
#[test]
fn task_artifact_matcher_requires_exact_completion_path_and_digest()->Result<()>{
    use litshop_plugins::acp::{WorkspaceArtifactReceipt,WorkspaceArtifactKind};
    let id=||uuid::Uuid::new_v4().to_string();
    let attempt=ArchivedAttemptIdentity{project_id:id(),project_generation:3,task_id:id(),task_revision:7,
        attempt_id:id(),ended_ms:123,result_sha256:"a".repeat(64)};
    let correct=WorkspaceArtifactReceipt{project_id:attempt.project_id.clone(),generation:2,receipt_id:id(),
        path:"report/result.md".into(),sha256:"b".repeat(64),before_sha256:None,kind:WorkspaceArtifactKind::Create};
    let proof=CompletedAttemptArtifactProvenance{project_id:attempt.project_id.clone(),project_generation:2,task_id:attempt.task_id.clone(),
        attempt_id:attempt.attempt_id.clone(),claim_revision:4,finish_revision:7,committed_ms:123,actor_sha256:"c".repeat(64),
        result_sha256:attempt.result_sha256.clone(),capture_complete:true,receipts:vec![correct.clone()]};
    verify_sealed_task_provenance(&attempt,&proof)?;
    let file=ArchivedFile{path:correct.path,sha256:correct.sha256,attachment_id:id(),role:ResultFileRole::FinalReport,size:1};
    assert!(sealed_file_has_task_receipt(&file,&proof));
    assert!(!sealed_file_has_task_receipt(&ArchivedFile{path:"other/result.md".into(),..file.clone()},&proof));
    assert!(!sealed_file_has_task_receipt(&ArchivedFile{path:"Report/result.md".into(),..file.clone()},&proof));
    assert!(!sealed_file_has_task_receipt(&ArchivedFile{sha256:"d".repeat(64),..file},&proof));
    for changed in [CompletedAttemptArtifactProvenance{task_id:id(),..proof.clone()},
        CompletedAttemptArtifactProvenance{attempt_id:id(),..proof.clone()},
        CompletedAttemptArtifactProvenance{project_id:id(),..proof.clone()},
        CompletedAttemptArtifactProvenance{project_generation:4,..proof.clone()},
        CompletedAttemptArtifactProvenance{finish_revision:8,..proof.clone()},
        CompletedAttemptArtifactProvenance{committed_ms:124,..proof.clone()},
        CompletedAttemptArtifactProvenance{result_sha256:"d".repeat(64),..proof.clone()}]{
        assert!(verify_sealed_task_provenance(&attempt,&changed).is_err());
    }
    Ok(())
}
/// Legacy compatibility query. This older offset/total API performs a
/// complete native-library scan and rejects incomplete claimed results.
/// Do not use it for the interactive sealed-result root.
pub fn list_results(library:&Library,project_id:Option<&str>,offset:usize,limit:usize,current:&dyn Fn()->bool)->Result<ResultPage>{
    ensure!((1..=MAX_PAGE).contains(&limit)&&current(),"Invalid or canceled archive page");
    let mut items=Vec::new();let mut total=0usize;
    // Stable ID ordering (Core's list_unit_ids is ordered by exact UUID).
    // Apply the filter before paging; unrelated ordinary literature remains untouched.
    for id in library.list_unit_ids()?{
        ensure!(current(),"Archive list canceled");
        let m=library.load(&id)?;
        if m.deleted||m.metadata.item_type.as_deref()!=Some(RESEARCH_RESULT_ITEM_TYPE){continue;}
        let manifest=ResearchResultManifest::from_unit(&m)?;
        if project_id.is_some_and(|p|p!=manifest.contents.project_id){continue;}
        if total>=offset&&items.len()<limit{items.push(summary(&manifest)?);}
        total=total.checked_add(1).context("Archive page count overflow")?;
    }
    ensure!(current(),"Archive list canceled");
    let next_offset=offset.checked_add(items.len()).filter(|n|*n<total&&!items.is_empty());
    Ok(ResultPage{items,total,next_offset})
}
/// Explicit selection verifies the canonical unit and all payloads. Never
/// return a damaged package as verified merely because the index lists it.
pub fn select_result(library:&Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultSelection>{
    ensure!(owner_approved&&current(),"Explicit current result selection required");
    let m=library.load(id)?;
    let manifest=ResearchResultManifest::from_unit(&m)?;
    library.verify_unit(id)?;
    ensure!(current()&&library.load(id)?==m,"Result changed during selection");
    // Index may be stale after an interrupted post-rename projection. Do not
    // return a selectable item until the ordinary local library can see it.
    ensure!(library.list()?.iter().any(|item|item.id==id&&item.revision==m.revision),"Result index requires reconciliation");
    let summary=summary(&manifest)?;
    Ok(ResultSelection{summary,manifest,selected_unit_id:id.to_owned()})
}
/// Rebuild only derived local indexes with explicit owner approval; never
/// delete/replace a literature unit or re-run the archiving transaction.
pub fn rebuild_result_index(library:&mut Library,owner_approved:bool,current:&dyn Fn()->bool)->Result<()>{
    ensure!(owner_approved&&current(),"Explicit current index recovery required");
    library.rebuild_index()?;
    ensure!(current(),"Index rebuild completed; selection canceled");
    Ok(())
}
pub fn rebuild_and_select(library:&mut Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultSelection>{
    rebuild_result_index(library,owner_approved,current)?;
    select_result(library,id,owner_approved,current)
}

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRestorePlan{
    pub result_unit_id:String,pub result_revision:u64,pub review_sha256:String,
    pub original_project_id:String,pub original_workspace_id:String,
    pub preferred_remote_snapshot:Option<WorkspaceSnapshotRef>,
    /// A portable reference is not a verified remote snapshot.
    pub remote_snapshot_verified:bool,
    pub exact_archived_files:Vec<ArchivedFile>,
    pub unknown_unarchived_workspace_state:bool,
    pub new_workspace_required:bool,
    pub execution_authorized:bool,
}
pub fn plan_restore(library:&Library,id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultRestorePlan>{
    Ok(restore_inspection(select_result(library,id,owner_approved,current)?))
}
/// Exact already-selected sealed result, not authorization to restore or
/// execute. Same inspection receipt as the legacy plan, without a scan.
pub fn plan_selected_sealed_restore(library:&Library,expected:&ResultSummary,owner_approved:bool,current:&dyn Fn()->bool)->Result<ResultRestorePlan>{
    let (reader,generation,selected)=verify_current_sealed_selection(library,expected,owner_approved,current)?;
    ensure!(reader.research_result_candidate_generation()?==generation&&current(),"Selected result changed during inspection");
    Ok(restore_inspection(selected))
}
fn restore_inspection(selected:ResultSelection)->ResultRestorePlan{
    let recovery=selected.manifest.recovery_plan();
    ResultRestorePlan{result_unit_id:selected.selected_unit_id,result_revision:selected.summary.revision,review_sha256:selected.summary.review_sha256,
        original_project_id:recovery.project_id,original_workspace_id:recovery.workspace_id,preferred_remote_snapshot:recovery.preferred_remote_snapshot,
        remote_snapshot_verified:false,exact_archived_files:recovery.exact_archived_files,
        unknown_unarchived_workspace_state:true,new_workspace_required:true,execution_authorized:false}
}
/// An inspection receipt, not write/execute authority. Any later restoration
/// must take a fresh owner-reviewed writer and revalidate the exact directory.
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
pub struct RestoreDestinationInspection{
    pub plan:ResultRestorePlan,pub destination_project_id:String,pub destination_generation:u64,pub checked_empty:bool,
    pub restore_authorized:bool,
}
// StudyProject now creates workspace/tmp for every new project. Only that
// exact empty directory is part of a fresh destination. Never skip hidden,
// uninspectable, nonempty, alias or dependency state during this review.
fn fresh_restore_workspace(lease:&WorkspaceLease)->Result<bool>{
    let safe=|list:&crate::study_workspace::WorkspaceList|
        !list.truncated&&list.skipped_unsafe==0&&list.skipped_sensitive==0&&list.dependency_links.is_empty();
    let entries=lease.portable_list_after(None,None,2)?;
    if !safe(&entries){return Ok(false)}
    match entries.entries.as_slice(){
        []=>Ok(true),
        [entry] if entry.path=="tmp"&&entry.kind==EntryKind::Directory=>{
            let path=RelativePath::new("tmp")?;
            let children=lease.portable_list_after(Some(&path),None,1)?;
            Ok(safe(&children)&&children.entries.is_empty())
        }
        _=>Ok(false),
    }
}
/// Accept only a newly created independent managed project directory, with
/// no previous task state, data, aliases, or inaccessible files. No original
/// workspace is recreated or populated by this service.
pub fn validate_restore_destination(library:&Library,target:&StudyProject,plan:&ResultRestorePlan,owner_approved:bool,current:&dyn Fn()->bool)->Result<RestoreDestinationInspection>{
    ensure!(owner_approved&&current()&&target.bound_library()==library.root(),"Explicit destination inspection required");
    ensure!(*plan==plan_restore(library,&plan.result_unit_id,true,current)?,"Restore plan changed; review again");
    let snapshot=target.snapshot()?;
    ensure!(snapshot.id!=plan.original_project_id&&snapshot.id!=plan.original_workspace_id&&snapshot.generation==1&&snapshot.references.is_empty()&&snapshot.agent_bindings.is_empty(),"Restore requires a fresh independent managed study");
    // symlink_metadata also rejects a broken symlink instead of treating it
    // as an empty/missing scheduler directory.
    match std::fs::symlink_metadata(target.root().join("schedule")){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},_=>anyhow::bail!("Destination already has research task state"),
    }
    let lease=target.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    ensure!(fresh_restore_workspace(&lease)?,"Destination workspace is not empty or contains unknown entries");
    lease.check_current()?;
    ensure!(fresh_restore_workspace(&lease)?
        &&std::fs::symlink_metadata(target.root().join("schedule")).is_err_and(|e|e.kind()==std::io::ErrorKind::NotFound)
        &&target.snapshot()?==snapshot&&current(),"Destination changed during inspection");
    Ok(RestoreDestinationInspection{plan:plan.clone(),destination_project_id:snapshot.id,destination_generation:snapshot.generation,checked_empty:true,restore_authorized:false})
}

#[cfg(all(test,target_os="linux"))]
mod application_tests{
    use super::*;
    use crate::study_scheduler::{TaskSpec,TaskStatus,TodoStatus};
    use std::{collections::BTreeMap,fs};
    fn setup()->Result<(tempfile::TempDir,Library,StudyProject,StudyStore)>{
        let root=std::env::var_os("LITSHOP_TEST_ARCHIVE_EXT_ROOT").context("Use a test-only supported filesystem")?;
        let dir=tempfile::tempdir_in(root)?;
        let library=Library::open(dir.path().join("library"))?;
        let project=StudyProject::create(&dir.path().join("projects"),library.root(),"Service fixture","")?;
        fs::create_dir(project.root().join("schedule"))?;
        let store=StudyStore::create(&project.root().join("schedule"),"Fixture","Local synthetic evidence")?;
        fs::write(project.workspace().join("report.md"),b"# Final report\nOwner evidence")?;
        fs::write(project.workspace().join("reproduce.py"),b"assert 2 + 2 == 4\n")?;
        fs::write(project.workspace().join("unselected.txt"),b"Not included")?;
        Ok((dir,library,project,store))
    }
    fn complete(store:&mut StudyStore)->Result<()>{
        let id=store.add_task(TaskSpec{prompt_config:None, title:"Verify fixture".into(),prompt:"Synthetic".into(),dependencies:vec![],parent_id:None})?;
        let snap=store.snapshot()?;let task=snap.tasks.iter().find(|t|t.id==id).unwrap();
        let todo=store.add_todo(snap.revision,&id,task.revision,None,"Inspect evidence",&||true)?;
        let run=store.claim_ready(1,&BTreeMap::from([(id.clone(),task.revision)]))?.remove(0).run_id;
        store.mark_running(&id,&run)?;
        let dash=store.dashboard()?;let rev=dash.schedule.tasks.iter().find(|t|t.id==id).unwrap().revision;
        let todo_rev=dash.todos.iter().find(|t|t.id==todo).unwrap().revision;
        store.set_todo_status(dash.schedule.revision,&id,rev,Some(run.clone()),&todo,todo_rev,TodoStatus::Running,"Owner start",&||true)?;
        let dash=store.dashboard()?;let todo_rev=dash.todos.iter().find(|t|t.id==todo).unwrap().revision;
        store.set_todo_status(dash.schedule.revision,&id,rev,Some(run.clone()),&todo,todo_rev,TodoStatus::Done,"Owner checked",&||true)?;
        store.finish(&id,&run,TaskStatus::Succeeded,"Fixture result")
    }
    fn request()->ArchiveRequest{ArchiveRequest{title:"Service Result".into(),selected:vec![
        ArchiveFileRequest{path:"report.md".into(),role:ResultFileRole::FinalReport},
        ArchiveFileRequest{path:"reproduce.py".into(),role:ResultFileRole::Script}],remote_snapshot:None}}
    fn confirm(p:&PendingArchive,approved:bool)->ArchiveConfirmation{ArchiveConfirmation{candidate_unit_id:p.view().preview.unit_id.clone(),review_sha256:p.view().review_sha256.clone(),approved}}

    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn actual_sealed_task_artifact_mapper_matches_only_exact_completed_receipts()->Result<()>{
        use crate::{research_session::ResearchSessionLease,study_tools::StudyToolReview,study_workspace_tools::StudyWorkspaceToolReview};
        use crate::study_scheduler::{AttemptAgentReceipt,AttemptRoleReceipt};
        use litshop_plugins::acp::WorkspaceArtifactReceipt;
        use sha2::{Digest,Sha256};
        let (_dir,mut library,project,mut store)=setup()?;
        let ps=project.declare_agent(project.snapshot()?.generation,crate::study_project::StudyAgentRole::Executor,
            "Fixture executor","fixture-worker","Fixture worker")?;
        let role=ps.agent_bindings[0].clone();
        let task=store.add_task(TaskSpec{prompt_config:None,title:"Artifact producer".into(),prompt:"Fixture".into(),dependencies:vec![],parent_id:None})?;
        let initial=store.snapshot()?.tasks.into_iter().find(|t|t.id==task).unwrap();
        let claim=store.claim_ready(1,&BTreeMap::from([(task.clone(),initial.revision)]))?.remove(0);
        store.mark_running_with_agent(&task,&claim.run_id,Some(AttemptAgentReceipt{profile_id:"fixture-worker".into(),profile_revision:1,
            profile_name:"Fixture worker".into(),executable_sha256:"a".repeat(64),prompt_sha256:"b".repeat(64),prompt_graph:None,
            role:Some(AttemptRoleReceipt{project_id:ps.id.clone(),project_generation:ps.generation,binding_id:role.id.clone(),
                binding_revision:role.revision,role:role.role,name:role.name.clone()})}))?;
        // Actual reviewed workspace mutations and committed tool responses.
        // This backend fixture supplies the trusted receipts to the private
        // scheduler seam; the scheduled provider capture is tested separately.
        let names=std::collections::BTreeSet::from(["read_workspace_file".to_string(),"write_workspace_file".to_string()]);
        let scope=StudyToolReview::prepare_scope_only(&project,"sealed fixture")?.approve(true)?;
        let workspace=StudyWorkspaceToolReview::prepare(&project,"sealed fixture",&names)?.approve(true,|_|Ok(true))?;
        let lease=ResearchSessionLease::with_workspace(None,Some(scope),Some(workspace))?;
        let actual_text="# Owner-reviewed artifact bytes";
        let previous=format!("{:x}",Sha256::digest(b"# Final report\nOwner evidence"));
        let write=|path:&str,expected:&str,data:&str|->Result<WorkspaceArtifactReceipt>{
            WorkspaceArtifactReceipt::from_committed_result("write_workspace_file",&lease.call_tool("write_workspace_file",
                &serde_json::json!({"path":path,"expected_sha256":expected,"encoding":"utf8","data":data}))?)
                .context("Actual committed tool receipt missing")
        };
        let correct=write("report.md",&previous,actual_text)?;
        let wrong_path=write("unselected-producer.md","missing",actual_text)?;
        let old=write("changed.md","missing","old bytes")?;
        let batch=store.prepare_completed_attempt_artifacts(&task,&claim.run_id,claim.task.revision,vec![correct.clone(),wrong_path,old],true)?;
        lease.revoke()?;drop(lease);
        assert!(store.finish_success_guarded_with_artifacts(&task,&claim.run_id,"Actual fixture success",Some(batch),&||true)?);
        complete(&mut store)?; // genuine success but no receipt: group-only
        fs::write(project.workspace().join("duplicate.md"),actual_text)?;
        fs::write(project.workspace().join("changed.md"),b"later owner bytes")?;
        let mut request=request();
        for path in ["duplicate.md","changed.md"]{request.selected.push(ArchiveFileRequest{path:path.into(),role:ResultFileRole::Evidence});}
        let pending=prepare_archive(&library,&project,&store,request,true,&||true)?;
        let confirmation=confirm(&pending,true);
        let ArchiveCommitOutcome::Published{selection}=pending.confirm(&mut library,&project,&store,confirmation,&||true)? else{
            anyhow::bail!("Fixture archive not published")
        };
        let attempt=ArchivedAttemptIdentity::from_selection(&selection,&task,&claim.run_id)?;
        let other=selection.manifest.contents.tasks.iter().find(|t|t.id!=task).unwrap();
        let legacy=ArchivedAttemptIdentity::from_selection(&selection,&other.id,other.run_id.as_deref().unwrap())?;
        let current=project.snapshot()?;
        assert!(prepare_sealed_task_artifacts(&library,&project,&current,&selection.summary,&legacy,true,&||true)?.is_none());
        assert_eq!(prepare_archived_attempt_evidence(&library,&selection.summary,&attempt,true,&||true)?.choices().count(),4);
        assert!(prepare_sealed_task_artifacts(&library,&project,&current,&selection.summary,&attempt,false,&||true).is_err());
        let mut corrupt=attempt.clone();corrupt.result_sha256="d".repeat(64);
        assert!(prepare_sealed_task_artifacts(&library,&project,&current,&selection.summary,&corrupt,true,&||true).is_err());
        let open=||prepare_sealed_task_artifacts(&library,&project,&current,&selection.summary,&attempt,true,&||true);
        let mut owner=open()?.context("Verified task artifacts unavailable")?;
        assert!(owner.capture_complete());assert_eq!(owner.choices().count(),1);
        let offer=owner.choices().next().unwrap().clone();
        assert_eq!(offer.scope,ArchivedEvidenceScope::TaskAttempt);assert_eq!(offer.display_path,"report.md");
        // Original workspace can change after publication; only immutable
        // .lit attachment is read, never those later workspace bytes.
        fs::write(project.workspace().join("report.md"),b"later unrelated workspace version")?;
        let read=owner.read_choice(&library,&offer.choice_id,4096,true,&||true)?;
        assert_eq!(read.bytes,actual_text.as_bytes());assert_eq!(read.attempt,attempt);
        assert!(owner.read_choice(&library,&offer.choice_id,4096,true,&||true).is_err());
        let mut stale=open()?.unwrap();let choice=stale.choices().next().unwrap().choice_id.clone();
        assert!(stale.read_choice(&library,&choice,4096,true,&||false).is_err());
        assert!(stale.read_choice(&library,&choice,4096,true,&||true).is_err());
        let mut owner=open()?.unwrap();let choice=owner.choices().next().unwrap().choice_id.clone();
        let f=selection.manifest.contents.files.iter().find(|f|f.path=="report.md").unwrap();
        assert_eq!(f.sha256,correct.sha256);
        fs::write(library.verified_attachment_path(&selection.summary.unit_id,&f.attachment_id)?,b"tampered fixture archive")?;
        assert!(owner.read_choice(&library,&choice,4096,true,&||true).is_err());assert_eq!(owner.choices().count(),0);
        Ok(())
    }

    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn owner_service_roundtrip_list_select_rebuild_and_new_destination_plan()->Result<()>{
        let(dir,mut lib,project,mut store)=setup()?;complete(&mut store)?;
        let ordinary=lib.create("Ordinary unrelated literature")?;
        let initial=lib.list()?.len();
        let mut req=request();let project_id=project.snapshot()?.id;
        req.remote_snapshot=Some(WorkspaceSnapshotRef{workspace_id:project_id.clone(),revision_id:uuid::Uuid::new_v4().to_string(),manifest_sha256:"a".repeat(64)});
        let p=prepare_archive(&lib,&project,&store,req,true,&||true)?;
        assert_eq!(p.view().preview.contents.todos.len(),1);
        assert_eq!(p.view().preview.contents.todos[0].status,TodoStatus::Done);
        assert_eq!(lib.list()?.len(),initial);
        assert_eq!(p.read_selected_file("report.md",true,&||true)?,b"# Final report\nOwner evidence");
        assert!(p.read_selected_file("unselected.txt",true,&||true).is_err());
        assert!(p.read_selected_file("report.md",false,&||true).is_err());
        let proof=confirm(&p,true);let id=proof.candidate_unit_id.clone();
        let ArchiveCommitOutcome::Published{selection}=p.confirm(&mut lib,&project,&store,proof,&||true)?else{panic!("Verified archive not published")};
        assert_eq!(selection.selected_unit_id,id);assert_eq!(selection.summary.project_id,project_id);
        assert_eq!(selection.summary.report_path,"report.md");assert_eq!(selection.summary.file_count,2);
        assert_eq!(list_results(&lib,None,0,1,&||true)?.items,vec![selection.summary.clone()]);
        assert_eq!(list_results(&lib,Some(&project_id),1,1,&||true)?.total,1);
        assert_eq!(list_results(&lib,Some("different project"),0,10,&||true)?.total,0);
        assert!(list_results(&lib,None,0,0,&||true).is_err());
        assert!(select_result(&lib,&ordinary,false,&||true).is_err());
        assert!(select_result(&lib,&ordinary,true,&||true).is_err());
        assert!(rebuild_and_select(&mut lib,&id,false,&||true).is_err());
        assert_eq!(rebuild_and_select(&mut lib,&id,true,&||true)?,selection);
        // The archived bytes are independent of further source changes.
        fs::write(project.workspace().join("report.md"),b"Later workspace version")?;
        assert_eq!(crate::research_result::read_archived_file(&lib,&id,"report.md",true)?,b"# Final report\nOwner evidence");
        let plan=plan_restore(&lib,&id,true,&||true)?;
        assert!(plan.preferred_remote_snapshot.is_some()&&!plan.remote_snapshot_verified&&!plan.execution_authorized&&plan.unknown_unarchived_workspace_state&&plan.new_workspace_required);
        assert!(validate_restore_destination(&lib,&project,&plan,true,&||true).is_err());
        let fresh=StudyProject::create(&dir.path().join("recoveries"),lib.root(),"Recovered draft","")?;
        let check=validate_restore_destination(&lib,&fresh,&plan,true,&||true)?;
        assert!(check.checked_empty&&!check.restore_authorized);
        assert_ne!(check.destination_project_id,project_id);
        let tmp=fresh.workspace().join("tmp").join("existing.tmp");
        fs::write(&tmp,b"Do not overwrite temporary state")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        assert_eq!(fs::read(&tmp)?,b"Do not overwrite temporary state");
        fs::remove_file(&tmp)?;
        let hidden=fresh.workspace().join(".env");
        fs::write(&hidden,b"PRIVATE_TEST_VALUE=not-a-real-key")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        fs::remove_file(&hidden)?;
        assert!(!fresh.workspace().join("report.md").exists(),"Planning must not restore or execute");
        let mut forged=plan.clone();forged.execution_authorized=true;
        assert!(validate_restore_destination(&lib,&fresh,&forged,true,&||true).is_err());
        fs::write(fresh.workspace().join("existing.txt"),b"Do not replace")?;
        assert!(validate_restore_destination(&lib,&fresh,&plan,true,&||true).is_err());
        assert_eq!(fs::read(fresh.workspace().join("existing.txt"))?,b"Do not replace");
        assert_eq!(fs::read(project.workspace().join("report.md"))?,b"Later workspace version");
        Ok(())
    }
    #[test]
    #[ignore="Requires explicitly selected verified local workspace test filesystem"]
    fn service_denial_stale_preview_and_cancel_never_publish_or_replace_workspace()->Result<()>{
        let(_dir,mut lib,project,mut store)=setup()?;
        assert!(prepare_archive(&lib,&project,&store,request(),true,&||true).is_err());
        complete(&mut store)?;
        assert!(prepare_archive(&lib,&project,&store,request(),false,&||true).is_err());
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        assert!(matches!(p.cancel(),ArchiveCommitOutcome::Denied{..}));
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        let mut bad=confirm(&p,true);bad.review_sha256="0".repeat(64);
        assert!(p.confirm(&mut lib,&project,&store,bad,&||true).is_err());
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        let proof=confirm(&p,true);
        assert!(matches!(p.confirm(&mut lib,&project,&store,proof,&||false)?,ArchiveCommitOutcome::Denied{..}));
        let p=prepare_archive(&lib,&project,&store,request(),true,&||true)?;
        fs::write(project.workspace().join("report.md"),b"Changed since review")?;
        assert!(p.read_selected_file("report.md",true,&||true).is_err());
        let proof=confirm(&p,true);let id=proof.candidate_unit_id.clone();
        let outcome=p.confirm(&mut lib,&project,&store,proof,&||true)?;
        assert!(matches!(outcome,ArchiveCommitOutcome::NeedsInspection{candidate_unit_id,..} if candidate_unit_id==id));
        assert_eq!(list_results(&lib,None,0,10,&||true)?.total,0);
        assert_eq!(fs::read(project.workspace().join("report.md"))?,b"Changed since review");
        assert_eq!(fs::read(project.workspace().join("reproduce.py"))?,b"assert 2 + 2 == 4\n");
        Ok(())
    }
}

#[cfg(test)]
mod sealed_result_read_tests{
    use super::*;
    use crate::{research_result::{ArchiveContents,ArchivedTask},study_project::{LiteratureSnapshot,StudyReference,ReferenceEvent,ReferenceVersion,ReferenceStatus},study_scheduler::TaskStatus};
    use litshop_core::{Metadata,RESEARCH_RESULT_MANIFEST_KEY,RESEARCH_RESULT_DIGEST_KEY};
    use sha2::{Digest,Sha256};
    use std::collections::BTreeMap;
    fn id()->String{uuid::Uuid::new_v4().to_string()}
    /// Controlled fixture exercises actual .lit unit publication and index
    /// reads. Core's shallow seal accepts the deliberately forged scientific
    /// task state; the full research domain seal must exclude that candidate.
    fn staged_result(lib:&mut Library,report:&std::path::Path,forged:bool)->Result<String>{
        let title=if forged{"Forged result"}else{"Published result"};
        let mut stage=lib.begin_import_unit(title)?;stage.add_attachment(report)?;let m=stage.load()?;
        let project=id();let reference=|status|{
            let v=LiteratureSnapshot{unit_id:id(),revision:1,title:"Retained source".into(),doi:None,url:None,creators:vec![],date:None,publication:None,item_type:None,result_seal_sha256:None};
            let mut history=vec![ReferenceVersion{generation:1,status:ReferenceStatus::Attached,event:ReferenceEvent::Link,literature:v.clone()}];
            if status!=ReferenceStatus::Attached{history.push(ReferenceVersion{generation:2,status,event:if status==ReferenceStatus::Missing{ReferenceEvent::MarkMissing}else{ReferenceEvent::Detach},literature:v});}
            StudyReference{id:id(),history}
        };
        let f=m.attachments.first().context("Missing fixture attachment")?;
        let task=ArchivedTask{id:id(),title:"Fixture completed task".into(),revision:2,dependencies:vec![],
            status:if forged{TaskStatus::Running}else{TaskStatus::Succeeded},run_id:Some(id()),ended_ms:Some(1),result_sha256:Some("a".repeat(64))};
        let preview=ArchivePreview{schema:1,unit_id:m.id.clone(),unit_revision:m.revision+1,contents:ArchiveContents{title:title.into(),project_id:project.clone(),workspace_id:project,project_generation:2,schedule_revision:3,
            references:vec![reference(ReferenceStatus::Attached),reference(ReferenceStatus::Missing),reference(ReferenceStatus::Detached)],tasks:vec![task],todos:vec![],remote_workspace_snapshot:None,
            files:vec![ArchivedFile{path:f.file_name.clone(),role:ResultFileRole::FinalReport,attachment_id:f.id.clone(),size:f.size,sha256:f.sha256.clone()}],proposal_id:None,resident_service:None}};
        let reviewed_sha256=preview.review_sha256()?;
        let sealed=ResearchResultManifest{schema:preview.schema,unit_id:preview.unit_id,unit_revision:preview.unit_revision,contents:preview.contents,reviewed_sha256:reviewed_sha256.clone(),owner_confirmed_ms:1};
        let raw=serde_json::to_string(&sealed)?;let digest=format!("{:x}",Sha256::digest(raw.as_bytes()));
        let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:BTreeMap::from([(RESEARCH_RESULT_MANIFEST_KEY.into(),raw),(RESEARCH_RESULT_DIGEST_KEY.into(),digest)]),..Default::default()};
        lib.publish_reviewed_research_result_checked(stage,metadata,&reviewed_sha256,true,&||Ok(()))
    }
    #[test]
    fn actual_indexed_published_results_sparse_legacy_forged_and_stale_selection()->Result<()>{
        let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
        let report=dir.path().join("report.md");std::fs::write(&report,b"# Reviewed fixture report")?;
        for i in 0..15{lib.create(&format!("Ordinary unrelated document {i}"))?;}
        let real=staged_result(&mut lib,&report,false)?;let forged=staged_result(&mut lib,&report,true)?;
        assert!(ResearchResultManifest::from_unit(&lib.load(&real)?).is_ok());assert!(ResearchResultManifest::from_unit(&lib.load(&forged)?).is_err());
        let legacy=lib.create("Legacy research-result label")?;lib.set_metadata(&legacy,Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),..Default::default()})?;
        let reader=LibraryReader::open(lib.root())?;let before=reader.research_result_candidate_generation()?;let before_items=lib.list()?;
        let first=list_sealed_results(&reader,None,1,&||true)?;let original_cursor=first.next.clone().context("Expected sparse next page")?;
        let mut all=vec![];let (mut examined,mut unsealed,mut unverified)=(0,0,0);let mut page=first;
        loop{
            assert_eq!(page.generation,before);assert!(page.examined<=1);examined+=page.examined;unsealed+=page.legacy_unsealed;unverified+=page.unverified;all.extend(page.items);
            let Some(next)=page.next else{break};page=list_sealed_results(&reader,Some(&next),1,&||true)?;
        }
        assert_eq!((examined,unsealed,unverified,all.len()),(3,1,1,1));
        let row=&all[0];assert_eq!(&row.summary.unit_id,&real);assert_eq!((row.attached_refs,row.missing_refs,row.detached_refs),(1,1,1));
        let selected=select_listed_sealed_result(&lib,&before,&row.summary,true,&||true)?;
        assert_eq!(selected.summary,row.summary);assert!(select_listed_sealed_result(&lib,&before,&row.summary,false,&||true).is_err());
        let plan=plan_selected_sealed_restore(&lib,&row.summary,true,&||true)?;
        assert_eq!(plan.result_unit_id,real);assert!(!plan.execution_authorized&&!plan.remote_snapshot_verified&&plan.new_workspace_required);
        assert_eq!(read_selected_sealed_result_file(&lib,&row.summary,"report.md",4096,true,&||true)?,b"# Reviewed fixture report");
        assert!(read_selected_sealed_result_file(&lib,&row.summary,"report.md",1,true,&||true).is_err());
        assert!(read_selected_sealed_result_file(&lib,&row.summary,"../report.md",4096,true,&||true).is_err());
        assert!(plan_selected_sealed_restore(&lib,&row.summary,false,&||true).is_err());
        let mut mismatched=row.summary.clone();mismatched.review_sha256="b".repeat(64);assert!(select_listed_sealed_result(&lib,&before,&mismatched,true,&||true).is_err());
        assert!(plan_selected_sealed_restore(&lib,&mismatched,true,&||true).is_err());assert!(read_selected_sealed_result_file(&lib,&mismatched,"report.md",4096,true,&||true).is_err());
        assert!(list_sealed_results(&reader,None,0,&||true).is_err());assert!(list_sealed_results(&reader,None,1,&||false).is_err());
        assert_eq!(reader.research_result_candidate_generation()?,before);assert_eq!(lib.list()?,before_items); // no publication/mutation during read
        lib.create("Later ordinary document")?;
        assert!(list_sealed_results(&reader,Some(&original_cursor),1,&||true).is_err());
        assert!(select_listed_sealed_result(&lib,&before,&row.summary,true,&||true).is_err());
        assert_eq!(plan_selected_sealed_restore(&lib,&row.summary,true,&||true)?,plan); // exact detail remains, now with fresh index witness
        let fresh=list_sealed_results(&reader,None,MAX_RESEARCH_RESULT_CANDIDATES,&||true)?;
        assert_ne!(fresh.generation,before);assert_eq!(fresh.items.len(),1);assert_eq!(fresh.items[0],*row);
        Ok(())
    }
    #[test]
    fn actual_archived_attempt_evidence_admission_is_exact_one_use_and_group_scoped()->Result<()>{
        let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
        let report=dir.path().join("report.md");std::fs::write(&report,b"# Reviewed immutable evidence")?;
        let id=staged_result(&mut lib,&report,false)?;
        let reader=LibraryReader::open(lib.root())?;
        let page=list_sealed_results(&reader,None,MAX_RESEARCH_RESULT_CANDIDATES,&||true)?;
        let expected=&page.items.iter().find(|r|r.summary.unit_id==id).context("Published fixture absent")?.summary;
        let selected=select_listed_sealed_result(&lib,&page.generation,expected,true,&||true)?;
        let task=&selected.manifest.contents.tasks[0];
        let attempt=ArchivedAttemptIdentity::from_selection(&selected,&task.id,task.run_id.as_deref().unwrap())?;
        assert!(ArchivedAttemptIdentity::from_selection(&selected,&task.id,&id).is_err());
        for wrong in [ArchivedAttemptIdentity{attempt_id:uuid::Uuid::new_v4().to_string(),..attempt.clone()},
            ArchivedAttemptIdentity{project_generation:attempt.project_generation+1,..attempt.clone()},
            ArchivedAttemptIdentity{task_revision:attempt.task_revision+1,..attempt.clone()},
            ArchivedAttemptIdentity{result_sha256:"b".repeat(64),..attempt.clone()}]{
            assert!(prepare_archived_attempt_evidence(&lib,expected,&wrong,true,&||true).is_err());
        }
        assert!(prepare_archived_attempt_evidence(&lib,expected,&attempt,false,&||true).is_err());
        assert!(prepare_archived_attempt_evidence(&lib,expected,&attempt,true,&||false).is_err());
        let mut wrong_seal=expected.clone();wrong_seal.review_sha256="b".repeat(64);
        assert!(prepare_archived_attempt_evidence(&lib,&wrong_seal,&attempt,true,&||true).is_err());

        let mut owner=prepare_archived_attempt_evidence(&lib,expected,&attempt,true,&||true)?;
        let offer=owner.choices().next().unwrap().clone();
        assert_eq!(offer.scope,ArchivedEvidenceScope::ResearchGroup);assert_eq!(offer.display_path,"report.md");
        assert_eq!(owner.attempt(),&attempt);
        assert!(owner.read_choice(&lib,&offer.display_path,4096,true,&||true).is_err());
        assert!(owner.read_choice(&lib,&uuid::Uuid::new_v4().to_string(),4096,true,&||true).is_err());
        let read=owner.read_choice(&lib,&offer.choice_id,4096,true,&||true)?;
        assert_eq!(read.bytes,b"# Reviewed immutable evidence");assert_eq!(read.offer,offer);assert_eq!(read.attempt,attempt);
        assert!(owner.read_choice(&lib,&offer.choice_id,4096,true,&||true).is_err());
        assert_eq!(owner.choices().count(),0);

        let fresh=||prepare_archived_attempt_evidence(&lib,expected,&attempt,true,&||true);
        let mut owner=fresh()?;let new=owner.choices().next().unwrap().choice_id.clone();
        assert_ne!(new,offer.choice_id);
        assert!(owner.read_choice(&lib,&new,4096,true,&||false).is_err());
        assert!(owner.read_choice(&lib,&new,4096,true,&||true).is_err());assert_eq!(owner.choices().count(),0);
        let mut owner=fresh()?;let choice=owner.choices().next().unwrap().choice_id.clone();
        let other=Library::open(dir.path().join("other-library"))?;
        assert!(owner.read_choice(&other,&choice,4096,true,&||true).is_err());
        assert!(owner.read_choice(&lib,&choice,4096,true,&||true).is_err());
        let mut owner=fresh()?;let choice=owner.choices().next().unwrap().choice_id.clone();
        assert!(owner.read_choice(&lib,&choice,1,true,&||true).is_err());
        assert!(owner.read_choice(&lib,&choice,4096,true,&||true).is_err());

        // The actual immutable file receipt is checked again on click, not
        // trusted merely because alias issuance succeeded earlier.
        let mut owner=fresh()?;let choice=owner.choices().next().unwrap().choice_id.clone();
        let attachment=&selected.manifest.contents.files[0].attachment_id;
        let verified_path=lib.verified_attachment_path(&id,attachment)?;
        std::fs::write(verified_path,b"changed synthetic fixture")?;
        assert!(owner.read_choice(&lib,&choice,4096,true,&||true).is_err());
        assert_eq!(owner.choices().count(),0);
        Ok(())
    }

}
