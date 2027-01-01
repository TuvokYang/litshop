//! Closed owner-facing evidence metadata. Read-only; no original extraction,
//! source acquisition, actor launch, DOI network access or claim execution.
use anyhow::{ensure,Result,Context};
use litshop_core::{LibraryReader,UnitManifest,literature_validation::{ValidationState,ValidationReport,ValidationEvidence,research_validation_key,research_validation_status}};
use litshop_plugins::execution_result_guard::ResultGuard;
use crate::{study_project::{StudyProject,StudySnapshot,StudyReference,LiteratureSnapshot,ReferenceStatus},claim_assessment::{ClaimAssessmentRecord,ClaimAssessmentState,ClaimGrade,ClaimUnavailable,ClaimEffectiveStatus,ClaimEvidenceAvailability,ClaimSource,inspect_claim_evidence},literature_verification_view::{BibliographicVerificationView,BibliographicDisplay,OriginalDisplay}};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum BibliographicEvidenceState {PendingRecord,ClaimedUnconfirmed,MetadataMatch,Conflict,InsufficientEvidence}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct VerificationSummary {
    pub bibliography:BibliographicEvidenceState,pub original:OriginalDisplay,
    pub official_receipts:u32,pub html_originals:u32,pub updated_ms:Option<u64>,
}
fn summary(state:ValidationState,report:Option<&ValidationReport>,updated_ms:Option<u64>)->VerificationSummary{
    let view=BibliographicVerificationView::from_report(state,report);
    let (official,html)=report.filter(|r|r.state==state).map(|r|{
        (r.evidence.iter().filter(|e|matches!(e,ValidationEvidence::Official{..})).count(),
         r.evidence.iter().filter(|e|matches!(e,ValidationEvidence::OriginalHtml{..})).count())
    }).unwrap_or_default();
    VerificationSummary{bibliography:match view.bibliography{
        BibliographicDisplay::Pending=>BibliographicEvidenceState::PendingRecord,
        BibliographicDisplay::Running=>BibliographicEvidenceState::ClaimedUnconfirmed,
        BibliographicDisplay::MetadataMatch=>BibliographicEvidenceState::MetadataMatch,
        BibliographicDisplay::Conflict=>BibliographicEvidenceState::Conflict,
        BibliographicDisplay::InsufficientEvidence=>BibliographicEvidenceState::InsufficientEvidence,
    },original:view.original,official_receipts:official as u32,html_originals:html as u32,updated_ms}
}
/// Only a stored row for the exact item; the core's synthetic absent-record
/// Pending is not a real persisted queue update and is not projected.
pub fn library_verification(reader:&LibraryReader,item:&UnitManifest)->Result<Option<VerificationSummary>>{
    let Some(status)=reader.validation_status(&item.id)?else{return Ok(None)};
    let Some(updated)=status.updated_unix_ms.and_then(|v|u64::try_from(v).ok()).filter(|v|*v>0&&*v<=8_640_000_000_000_000)else{return Ok(None)};
    ensure!(status.key.unit_id==item.id&&status.key.revision==item.revision&&reader.load(&item.id)?==*item,"Item changed during verification read");
    Ok(Some(summary(status.state,status.report.as_ref(),Some(updated))))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum AssociationEvidenceState {AttachedExact,Missing,Detached,ExactUnavailable}
#[derive(Clone,Debug)]
pub struct ReferenceEvidenceRow{
    pub reference_id:String,pub reference_generation:u64,pub unit_id:String,pub unit_revision:u64,
    pub title:String,pub doi:Option<String>,pub association:AssociationEvidenceState,pub verification:Option<VerificationSummary>,pub claim_count:u32,
}
#[derive(Clone,Debug)]
pub enum EvidenceLocator {Plaintext{attachment_version:u64,offset:u64,length:u32},Pdf{attachment_version:u64,page:u32}}
#[derive(Clone,Debug)]
pub struct ClaimEvidenceRow{
    pub sequence:u64,pub revision:u64,pub project_generation:u64,pub reference_id:String,pub unit_id:String,pub unit_revision:u64,
    pub source_title:Option<String>,pub source_doi:Option<String>,pub locator:EvidenceLocator,
    pub source_availability:ClaimEvidenceAvailability,pub claim_preview:Option<String>,pub state:ClaimEffectiveStatus,
    pub grade:Option<ClaimGrade>,pub reason_preview:Option<String>,pub unavailable:Option<ClaimUnavailable>,pub observed_turn:Option<u64>,
}
/// These metadata fields are free prose, not a path-bearing UI. Preserve
/// normal citations and units (including DOI slash and m/s), but withhold
/// recognizable local filesystem locators even if the path is not a known
/// credential directory. Inspect the entire field before truncation.
pub fn contains_local_locator(s:&str)->bool{
    let lower=s.to_ascii_lowercase();
    if lower.contains("file://")||lower.contains("$home/")||lower.contains("$home\\")||lower.contains("${home}/")
        ||lower.contains("%userprofile%")||lower.contains("$env:userprofile")||lower.contains("\\\\?\\")||lower.contains("\\\\.\\"){
        return true
    }
    for token in s.split(|c:char|c.is_whitespace()||matches!(c,'"'|'\''|'<'|'>'|'('|')'|'['|']'|'{'|'}'|','|';'|'='|'\x60'|'：'|'“'|'”'|'‘'|'’'|'（'|'）'|'，'|'；'|'【'|'】')){
        let mut candidate=token.trim_start_matches(|c:char|matches!(c,':'|'!'|'?'));
        // Labels may precede an absolute path without whitespace, e.g.
        // "source:/home/owner/data". Stop at external HTTP(S) URLs, including
        // label-prefixed citation URLs, so DOI links remain normal prose.
        loop{
            let low=candidate.to_ascii_lowercase();
            if low.starts_with("http://")||low.starts_with("https://"){break}
            let bytes=candidate.as_bytes();let drive=bytes.len()>2&&bytes[0].is_ascii_alphabetic()&&bytes[1]==b':'&&matches!(bytes[2],b'/'|b'\\');
            let home=candidate.starts_with("~/")||candidate.starts_with("~\\");
            let unix=candidate.starts_with('/')&&candidate.trim_start_matches('/').chars().next().is_some_and(|c|c.is_alphanumeric()||c=='.'||c=='_'||c=='-'||c=='~');
            if drive||home||unix||candidate.starts_with("\\\\"){return true}
            let Some((_,rest))=candidate.split_once(':')else{break};candidate=rest;
        }
    }
    false
}
fn safe_preview(s:&str,max:usize,guard:&ResultGuard)->Option<String>{
    // Inspect the original text before truncation; never hide a secret in
    // the omitted suffix and then return its unguarded prefix.
    if guard.check_bytes(s.as_bytes()).is_err()||s.contains('\0')||contains_local_locator(s){return None}
    let out=s.split_whitespace().collect::<Vec<_>>().join(" ");if out.is_empty()||out.chars().any(char::is_control){return None}
    let mut chars=out.chars();let mut preview=chars.by_ref().take(max).collect::<String>();if chars.next().is_some(){preview.pop();preview.push('…')}
    Some(preview)
}
fn identity(key:&LiteratureSnapshot,guard:&ResultGuard)->(Option<String>,Option<String>){
    let title=safe_preview(&key.title,256,guard);
    let doi=key.doi.as_deref().filter(|v|guard.check_bytes(v.as_bytes()).is_ok()).and_then(litshop_core::identifier::normalize_doi).filter(|v|v.len()<=512&&guard.check_bytes(v.as_bytes()).is_ok());
    (title,doi)
}
pub(crate) fn reference_row(project:&StudyProject,snapshot:&StudySnapshot,r:&StudyReference,claim_count:u32,guard:&ResultGuard)->Result<ReferenceEvidenceRow>{
    let current=r.current().context("Missing retained reference")?;let item=&current.literature;
    let (title,doi)=identity(item,guard);let title=title.unwrap_or_else(||"".into());
    let mut verification=None;
    let association=match current.status{
        ReferenceStatus::Missing=>AssociationEvidenceState::Missing,ReferenceStatus::Detached=>AssociationEvidenceState::Detached,
        ReferenceStatus::Attached=>{
            let reader=LibraryReader::open(project.bound_library()).ok();
            let exact=reader.as_ref().and_then(|reader|reader.load(&item.unit_id).ok()).and_then(|m|LiteratureSnapshot::from_manifest(&m).ok()).is_some_and(|actual|item.matches_retained(&actual));
            if !exact{AssociationEvidenceState::ExactUnavailable}else{
                if let Some(reader)=reader.as_ref().filter(|_|item.result_seal_sha256.is_none()){
                    if let Ok(key)=research_validation_key(reader.root(),&item.unit_id,item.revision){
                        if let Ok(Some(record))=research_validation_status(reader.root(),&snapshot.id,&key){
                            if record.key==key&&record.actor.as_ref().is_none_or(|a|a.project_id==snapshot.id&&a.project_generation<=snapshot.generation)&&(!matches!(record.state,ValidationState::Verified)||record.actor.is_some()){
                                // Persisted actor is provenance only; even an
                                // admitted row does not authenticate a live worker.
                                verification=Some(summary(record.state,record.report.as_ref(),None));
                            }
                        }
                    }
                }
                if reader.as_ref().and_then(|r|r.load(&item.unit_id).ok()).and_then(|m|LiteratureSnapshot::from_manifest(&m).ok()).is_some_and(|actual|item.matches_retained(&actual)){AssociationEvidenceState::AttachedExact}else{verification=None;AssociationEvidenceState::ExactUnavailable}
            }
        }
    };
    Ok(ReferenceEvidenceRow{reference_id:r.id.clone(),reference_generation:current.generation,unit_id:item.unit_id.clone(),unit_revision:item.revision,title,doi,association,verification,claim_count})
}
pub(crate) fn claim_row(project:&StudyProject,snapshot:&StudySnapshot,record:&ClaimAssessmentRecord,guard:&ResultGuard)->Result<ClaimEvidenceRow>{
    let r=&record.request;
    ensure!(r.project_id==snapshot.id&&r.project_generation<=snapshot.generation,"Foreign claim evidence");
    // Match the exact retained revision and reference, never a DOI/title guess.
    let lit=snapshot.references.iter().find(|v|v.id==r.reference_id).and_then(|v|v.history.iter().rev().find(|v|v.generation<=r.project_generation&&v.literature.unit_id==r.source_key.unit_id&&v.literature.revision==r.source_key.revision)).map(|v|&v.literature);
    let (source_title,source_doi)=lit.map(|l|identity(l,guard)).unwrap_or_default();
    let availability=inspect_claim_evidence(project,r).unwrap_or(ClaimEvidenceAvailability::Unresolved);
    let locator=match &r.source{
        ClaimSource::Plaintext{selection:s}=>{let litshop_core::AgentSourceLocator::AttachmentUtf8{version,..}=&s.locator else{anyhow::bail!("Invalid retained claim source")};EvidenceLocator::Plaintext{attachment_version:*version,offset:s.offset,length:s.length}},
        ClaimSource::PdfRegion{selection:s}=>EvidenceLocator::Pdf{attachment_version:s.version,page:s.page},
    };
    let (grade,reason_preview,unavailable,turn)=match &record.state{
        ClaimAssessmentState::Assessed{assessment}=>(Some(assessment.judgment.grade),safe_preview(&assessment.judgment.reason,128,guard),None,Some(assessment.turn)),
        ClaimAssessmentState::Unassessed{reason}=>(None,None,Some(*reason),None),_=>(None,None,None,None),
    };
    Ok(ClaimEvidenceRow{sequence:record.created_seq,revision:record.updated_seq,project_generation:r.project_generation,
        reference_id:r.reference_id.clone(),unit_id:r.source_key.unit_id.clone(),unit_revision:r.source_key.revision,
        source_title,source_doi,locator,source_availability:availability,claim_preview:safe_preview(&r.claim,128,guard),
        state:record.effective_status(None),grade,reason_preview,unavailable,observed_turn:turn})
}

#[cfg(test)]
mod private_projection_tests{
    use super::*;
    #[test]
    fn free_text_projection_withholds_local_paths_before_truncation(){
        let guard=ResultGuard::default();
        for text in [
            "/workspace/research/private.txt",
            "Source path: /home/someone/report",
            "路径：/Users/someone/资料.pdf",
            "File C:\\Users\\someone\\data.txt",
            "Source D:/research/result.csv",
            "File \\\\server\\share\\report.pdf",
            "See file:///tmp/fixture.pdf",
            "See $HOME/data, %USERPROFILE%\\Documents",
            "source:/home/someone/excerpt.txt",
            "source:C:/home/someone/excerpt.txt",
            &format!("{} /private/hidden-path", "ordinary text ".repeat(100)),
        ]{
            assert!(safe_preview(text,128,&guard).is_none(),"local path escaped");
        }
        assert_eq!(safe_preview("Measurement of 42 m/s; DOI 10.1000/example",128,&guard).as_deref(),Some("Measurement of 42 m/s; DOI 10.1000/example"));
        assert_eq!(safe_preview("Compare A/B and published https://doi.org/10.1000/example",128,&guard).as_deref(),Some("Compare A/B and published https://doi.org/10.1000/example"));
        assert_eq!(safe_preview("See URL:https://doi.org/10.1000/example",128,&guard).as_deref(),Some("See URL:https://doi.org/10.1000/example"));
        assert_eq!(safe_preview("Relative locator ../excerpt.txt",128,&guard).as_deref(),Some("Relative locator ../excerpt.txt"));
        assert!(safe_preview("OPENAI_API_KEY=opaque-fixture",128,&guard).is_none());
    }
}
