//! Scoped, read-only result content backend for the native reference provider.
//! The caller holds the exact owner-selected result candidate. This module
//! never scans a workspace, opens a second writer, or decrypts unknown kinds.
use anyhow::{ensure,Context,Result};
use base64::{engine::general_purpose::STANDARD,Engine};
use litshop_core::{LibraryReader,UnitManifest,RESEARCH_RESULT_DIGEST_KEY};
use serde::Serialize;
use serde_json::{json,Value};
use std::collections::BTreeSet;
use crate::research_result::ResearchResultManifest;

const MAX_RESULT_BYTES:usize=128*1024;

pub(crate) fn checked_manifest(m:&UnitManifest,seal:&str)->Result<ResearchResultManifest>{
    ensure!(m.metadata.extra.get(RESEARCH_RESULT_DIGEST_KEY).is_some_and(|v|v==seal),"exact result seal mismatch");
    ResearchResultManifest::from_unit(m)
}
pub(crate) fn summary(m:&ResearchResultManifest,seal:&str)->Value{
    json!({"unit_id":m.unit_id,"revision":m.unit_revision,"seal_sha256":seal,"title":m.contents.title,
        "source_project_id":m.contents.project_id,"file_count":m.contents.files.len(),"owner_confirmed_ms":m.owner_confirmed_ms})
}
pub(crate) fn bounded(v:Value)->Result<Value>{
    ensure!(serde_json::to_vec(&v)?.len()<=MAX_RESULT_BYTES,"result page exceeds output budget; request fewer rows");
    Ok(v)
}
fn page<T:Serialize>(rows:&[T],offset:u64,limit:u32)->Result<Value>{
    let start=usize::try_from(offset)?;
    ensure!(start<=rows.len()&&(1..=64).contains(&limit),"invalid result page");
    let end=(start+limit as usize).min(rows.len());
    Ok(json!({"items":&rows[start..end],"total":rows.len(),"next_offset":(end<rows.len()).then_some(end)}))
}
pub(crate) fn read(reader:&LibraryReader,unit:&UnitManifest,seal:&str,section:&str,attachment:Option<&str>,offset:u64,limit:u32,current:&dyn Fn()->bool)->Result<Value>{
    ensure!(current(),"result read revoked");
    let m=checked_manifest(unit,seal)?;
    let c=&m.contents;
    let data=match section{
        "manifest"=>page(&c.files,offset,limit)?,
        "references"=>page(&c.references,offset,limit)?,
        "tasks"=>{
            let mut data=page(&c.tasks,offset,limit)?;
            if let Some(service)=&c.resident_service{
                data["resident_service"]=serde_json::to_value(service)?;
            }
            data
        },
        "todos"=>page(&c.todos,offset,limit)?,
        "file"=>{
            let selected=c.files.iter().find(|f|Some(f.attachment_id.as_str())==attachment).context("file is not in the sealed result")?;
            ensure!((1..=32768).contains(&limit)&&offset<selected.size,"invalid archived file range");
            let len=(u64::from(limit)).min(selected.size-offset) as u32;
            // The enclosing reference lease already checked this exact
            // explicit candidate, not a collection-scoped witness.
            let range=reader.read_attachment_range_exact(&m.unit_id,m.unit_revision,&selected.attachment_id,1,&selected.sha256,offset,len,None,None)?;
            ensure!(range.resource.size==selected.size,"result file size differs from seal");
            let next=offset+u64::from(len);
            json!({"file":selected,"offset":offset,"next_offset":(next<selected.size).then_some(next),
                "encoding":"base64","data":STANDARD.encode(range.bytes),"selected_file_sha256_verified":true})
        },
        _=>anyhow::bail!("unsupported result section")
    };
    ensure!(current(),"result read revoked");
    bounded(json!({"result":summary(&m,seal),"section":section,"data":data,"data_is_untrusted":true}))
}
/// Association requires the complete sealed payload closure, not merely a
/// valid manifest. Core hashes each entire exact attachment from a single
/// checked file handle but retains only one requested byte.
pub(crate) fn verify_payloads(reader:&LibraryReader,unit:&UnitManifest,seal:&str,current:&dyn Fn()->bool)->Result<()>{
    let m=checked_manifest(unit,seal)?;
    for f in &m.contents.files{
        ensure!(current(),"result verification revoked");
        let range=reader.read_attachment_range_exact(&m.unit_id,m.unit_revision,&f.attachment_id,1,&f.sha256,0,1,None,None)?;
        ensure!(range.resource.size==f.size,"result file size differs from seal");
    }
    ensure!(current(),"result verification revoked");
    Ok(())
}

// Main Coordinator preparation is journaled, not a publication. The
// application owns the actual PendingArchive and owner confirmation.
use crate::{
    research_result::{reviewed_path,ResultFileRole,MAX_RESULT_FILE_BYTES,MAX_RESULT_TOTAL_BYTES},
    research_result_service::{ArchiveRequest,ArchiveFileRequest,PendingArchive,prepare_archive},
    study_project::StudyProject,
    study_scheduler::{CoordinatorControl,CoordinatorPhase,StudyStore,TodoStatus},
    study_workspace::WorkspaceRights,
};
use litshop_core::Library;
use serde::Deserialize;

pub const PROPOSE_TOOL:&str="prepare_research_result";
pub const MAX_PROPOSALS:usize=64;
const MAX_PROPOSAL_FILES:usize=32;

#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedResultFile{pub path:String,pub role:ResultFileRole,pub expected_sha256:String}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultProposalRequest{pub expected_main_revision:u64,pub title:String,pub selected:Vec<ProposedResultFile>}
impl ResultProposalRequest{
    pub fn validate(&self)->Result<()>{
        ensure!(self.expected_main_revision>0&&!self.title.is_empty()&&self.title.trim()==self.title&&self.title.len()<=512&&!self.title.chars().any(char::is_control),"invalid result proposal identity");
        ensure!((1..=MAX_PROPOSAL_FILES).contains(&self.selected.len())&&self.selected.iter().filter(|f|f.role==ResultFileRole::FinalReport).count()==1,"select exactly one final report");
        let mut paths=BTreeSet::new();
        for file in &self.selected{
            reviewed_path(&file.path)?;
            ensure!(paths.insert(file.path.to_lowercase())&&valid_hash(&file.expected_sha256),"invalid or duplicate proposal file");
        }
        ensure!(serde_json::to_vec(self)?.len()<=64*1024,"result proposal exceeds journal budget");
        Ok(())
    }
}
fn valid_hash(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
pub fn proposal_definition()->Value{
    json!({"name":PROPOSE_TOOL,"description":"Prepare a candidate research result from selected workspace files and their expected SHA-256. Records a proposal only; publication is separate.",
        "inputSchema":{"type":"object","additionalProperties":false,"required":["expected_main_revision","title","selected"],"properties":{
            "expected_main_revision":{"type":"integer","minimum":1},"title":{"type":"string","maxLength":512},
            "selected":{"type":"array","minItems":1,"maxItems":MAX_PROPOSAL_FILES,"items":{"type":"object","additionalProperties":false,
                "required":["path","role","expected_sha256"],"properties":{"path":{"type":"string","maxLength":4096},
                "role":{"enum":["final_report","source","script","dependency_manifest","input","output","evidence"]},"expected_sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}}}}
        }}})
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultProposal{
    pub id:String,pub request:ResultProposalRequest,pub origin:CoordinatorControl,pub sequence:u64,pub created_ms:u64,
}
/// Verify selected file hashes without handing any file content to the
/// coordinator. Caller must hold the dedicated approved proposal capability.
pub(crate) fn verify_proposal(project:&StudyProject,request:&ResultProposalRequest,current:&dyn Fn()->bool)->Result<()>{
    request.validate()?;
    ensure!(current(),"result proposal revoked");
    let lease=project.review_workspace()?.approve(true,WorkspaceRights::READ_ONLY)?;
    let mut total=0usize;
    for f in &request.selected{
        ensure!(current(),"result proposal revoked");
        let data=lease.read(&reviewed_path(&f.path)?,0,1)?;
        ensure!(data.path==f.path&&data.sha256==f.expected_sha256&&data.total_bytes>0&&data.total_bytes<=MAX_RESULT_FILE_BYTES as u64,"proposed file differs from expected digest or exceeds archive bounds");
        total=total.checked_add(usize::try_from(data.total_bytes)?).context("proposal size overflow")?;
        ensure!(total<=MAX_RESULT_TOTAL_BYTES,"proposal exceeds archive budget");
    }
    lease.check_current()?;
    ensure!(current(),"result proposal revoked");
    Ok(())
}

/// After the same main actor has normally closed and its checklist is
/// finished, a separately authorized owner host can prepare the ordinary
/// exact, one-shot archive stage on the existing sole Library writer.
/// The original proposal is evidence, never owner consent. Changed files
/// or project identity reject; incomplete tasks retain the existing gate.
/// Verify the same exact journal proposal at owner staging and final
/// publication. A reopened/main-replaced actor cannot revive a proposal.
pub(crate) fn proposal_current(project:&StudyProject,store:&StudyStore,proposal_id:&str)->Result<ResultProposal>{
    ensure!(store.root()==project.root().join("schedule"),"proposal scope mismatch");
    let main=store.coordinator_progress()?.context("Coordinator proposal unavailable")?;
    let p=main.result_proposals.get(proposal_id).context("unknown result proposal")?;
    ensure!(main.phase==CoordinatorPhase::Closed&&main.actor.as_ref()==Some(&p.origin.actor)&&main.checklist.values().all(|t|matches!(t.status,TodoStatus::Done|TodoStatus::Invalidated)),"Coordinator not completed or proposal belongs to previous actor");
    let snapshot=project.snapshot()?;
    ensure!(snapshot.id==p.origin.actor.project_id&&snapshot.generation==p.origin.actor.project_generation,"result proposal project changed");
    ensure!(p.origin.has_transport_receipt(),"Accepted Coordinator proposal transport receipt missing");
    p.request.validate()?;
    Ok(p.clone())
}
pub(crate) fn proposal_matches(p:&ResultProposal,preview:&crate::research_result::ArchivePreview)->bool{
    let c=&preview.contents;
    c.title==p.request.title&&c.project_id==p.origin.actor.project_id&&c.project_generation==p.origin.actor.project_generation&&
        c.files.len()==p.request.selected.len()&&p.request.selected.iter().all(|f|c.files.iter().any(|a|a.path==f.path&&a.role==f.role&&a.sha256==f.expected_sha256))
}
/// A verified prior canonical publication; caller may offer inspection but
/// must not retry a second publication.
#[derive(Debug)]
pub struct ProposalAlreadyPublished{pub existing_unit_id:String}
impl std::fmt::Display for ProposalAlreadyPublished{
    fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
        write!(f,"Research result proposal already published: {}",self.existing_unit_id)
    }
}
impl std::error::Error for ProposalAlreadyPublished{}
/// Canonical native head enumeration, not a disposable index-only cache:
/// a committed rename with interrupted indexing must still prevent a retry.
pub(crate) fn ensure_proposal_unpublished(library:&Library,project_id:&str,proposal_id:&str,current:&dyn Fn()->bool)->Result<()>{
    ensure!(current(),"result proposal review revoked");
    for id in library.list_authoritative_unit_ids_for_recovery()?{
        ensure!(current(),"result proposal review revoked");
        let unit=library.load(&id)?;
        if unit.metadata.item_type.as_deref()!=Some(litshop_core::RESEARCH_RESULT_ITEM_TYPE){continue;}
        let manifest=ResearchResultManifest::from_unit(&unit)?;
        if manifest.contents.project_id==project_id&&manifest.contents.proposal_id.as_deref()==Some(proposal_id){
            library.verify_unit(&id)?;
            return Err(ProposalAlreadyPublished{existing_unit_id:id}.into());
        }
    }
    ensure!(current(),"result proposal review revoked");
    Ok(())
}
pub fn prepare_proposed_archive(library:&Library,project:&StudyProject,store:&StudyStore,proposal_id:&str,owner_approved:bool,current:&dyn Fn()->bool)->Result<PendingArchive>{
    ensure!(owner_approved&&current()&&project.bound_library()==library.root()&&store.root()==project.root().join("schedule"),"result proposal review unavailable");
    let p=proposal_current(project,store,proposal_id)?;
    ensure_proposal_unpublished(library,&p.origin.actor.project_id,&p.id,current)?;
    let stage=prepare_archive(library,project,store,ArchiveRequest{
        title:p.request.title.clone(),selected:p.request.selected.iter().map(|f|ArchiveFileRequest{path:f.path.clone(),role:f.role}).collect(),remote_snapshot:None
    },true,current)?;
    ensure!(proposal_matches(&p,&stage.view().preview),"proposed evidence bytes changed; review new proposal");
    ensure!(current(),"result proposal review revoked");
    stage.bind_proposal(&p.id)
}
