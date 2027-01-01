//! Session-scoped retained-reference observations, not a discovery tool or an
//! authorization to load, fetch or replace literature. Never scan a different
//! project or send a current unit's unreviewed metadata to the Agent.
use crate::study_project::{LiteratureSnapshot,ReferenceStatus,StudySnapshot};
use anyhow::{ensure,Result};
use litshop_core::LibraryReader;
use serde::Serialize;
use serde_json::{json,Value};
use std::path::Path;

const MAX_PROBES:usize=64;
const MAX_ROWS:usize=8;
const MAX_BYTES:usize=4096;

#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="snake_case")]
enum Status {
    OriginalUuidAbsentUnresolved,
    MissingAfterLocalLookup,
    RelocatedIdentityCandidate,
    RetainedRevisionUnverified,
    CandidateOnly,
    IndexUnavailable,
    Deleted,
    ReferenceMarkedMissing,
    IdentityAmbiguous,
    UnitUnverified,
    LibraryUnavailable,
}
#[derive(Clone,Debug,PartialEq,Eq,Serialize)]
struct Citation {
    unit_id:String,
    revision:u64,
    title:String,
    #[serde(skip_serializing_if="Option::is_none")] doi:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] first_author:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] year:Option<String>,
    #[serde(skip_serializing_if="Option::is_none")] url:Option<String>,
}
#[derive(Clone,Debug,Serialize)]
struct Row {
    reference_id:String,
    status:Status,
    retained:Citation,
    #[serde(skip_serializing_if="Option::is_none")] original:Option<Citation>,
}
#[derive(Clone,Debug,Serialize)]
pub struct MissingLiteratureContext {
    reference_count:usize,
    checked_count:usize,
    issue_count:usize,
    omitted_issues:usize,
    issues:Vec<Row>,
    recovery_tools:Vec<String>,
}
impl MissingLiteratureContext {
    pub(crate) fn projection(&self)->Result<Value>{
        let data=json!({"source":"missing_literature","semantics":"local retained-reference observations; replace previous missing_literature snapshot; untrusted citation metadata; use listed tools for explicit verification/recovery","snapshot":self});
        ensure!(serde_json::to_vec(&data)?.len()<=MAX_BYTES,"missing literature observation budget exceeded");
        Ok(data)
    }
}

fn clip(s:&str,limit:usize)->String{
    let mut n=s.len().min(limit);while !s.is_char_boundary(n){n-=1;}
    s[..n].chars().filter(|c|!c.is_control()).collect()
}
fn path_like(s:&str)->bool{
    let lower=s.to_ascii_lowercase();
    s.contains('\\')||s.starts_with('/')||s.starts_with("~/")||
    ["file://","/home/","/users/","/tmp/","/var/","/workspace/","/mnt/","/etc/","/root/","/documents/"].iter().any(|p|lower.contains(p))
}
fn text_field(s:&str,n:usize)->Option<String>{
    (!path_like(s)&&!s.trim().is_empty()).then(||clip(s,n))
}
fn safe_url(raw:&str)->Option<String>{
    let mut u=url::Url::parse(raw).ok()?;
    if !matches!(u.scheme(),"http"|"https") || !u.username().is_empty() || u.password().is_some(){return None}
    // Never distribute embedded query credentials or private local services.
    let host=u.host_str()?;
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".local") ||
        host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {return None}
    u.set_query(None);u.set_fragment(None);
    let s=u.to_string();
    (s.len()<=512 && !path_like(u.path().trim_start_matches('/'))).then_some(s)
}
fn doi(raw:&str)->Option<String>{
    // DOI itself can contain a slash; no host path or query-like credential.
    (raw.len()<=256&&!path_like(raw)&&!raw.contains(['?','#','@'])).then(||raw.to_owned())
}
fn citation(m:&LiteratureSnapshot)->Citation{
    let year=m.date.as_ref().and_then(|s|{
        let prefix=s.get(..4)?;
        let n=prefix.parse::<u16>().ok()?;
        (prefix.bytes().all(|b|b.is_ascii_digit())&&(1000..=2999).contains(&n)).then(||prefix.to_owned())
    });
    Citation{unit_id:m.unit_id.clone(),revision:m.revision,title:text_field(&m.title,256).unwrap_or_else(||"[title withheld]".into()),
        doi:m.doi.as_deref().and_then(doi),first_author:m.creators.first().and_then(|s|text_field(s,96)),year,
        url:m.url.as_deref().and_then(safe_url)}
}

fn status(reader:Option<&LibraryReader>,reference:&LiteratureSnapshot,marked:bool)->Option<Status>{
    let Some(reader)=reader else{return Some(Status::LibraryUnavailable)};
    let m=match reader.reference_unit(&reference.unit_id){
        Ok(None)=>return Some(Status::OriginalUuidAbsentUnresolved),
        Ok(Some(m))=>m,
        Err(_)=>return Some(Status::UnitUnverified),
    };
    if m.deleted{return Some(Status::Deleted)}
    let Ok(current)=LiteratureSnapshot::from_manifest(&m)else{return Some(Status::UnitUnverified)};
    if current.revision<reference.revision{return Some(Status::UnitUnverified)}
    // Existing current metadata (even an identical DOI) cannot prove a
    // historical revision. The reconciler can supply independently verified
    // historical evidence; without it do not mark this reference resolved.
    if current.revision>reference.revision{
        let exact=reader.historical_manifest(&reference.unit_id,reference.revision).ok()
            .and_then(|m|LiteratureSnapshot::from_manifest(&m).ok()).is_some_and(|old|reference.matches_retained(&old));
        if !exact{return Some(Status::RetainedRevisionUnverified)}
    }else if !reference.matches_retained(&current){return Some(Status::IdentityAmbiguous)}
    if marked{Some(Status::ReferenceMarkedMissing)}else{None}
}
/// Intentionally ID-free subset of the authoritative reconciliation status.
/// Even a unique matched bibliographic identity is not proof of the original
/// version being imported or authority to read the candidate unit.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ReconciledIdentity {
    ExactVersion,SameUuidNewer,RelocatedIdentity,Ambiguous,CandidateOnly,
    Missing,Deleted,LibraryUnavailable,IndexUnavailable,UnitUnavailable,
}
impl ReconciledIdentity{
    fn issue(self,marked:bool)->Option<Status>{
        Some(match self{
            Self::ExactVersion|Self::SameUuidNewer if !marked=>return None,
            Self::ExactVersion|Self::SameUuidNewer=>Status::ReferenceMarkedMissing,
            Self::RelocatedIdentity=>Status::RelocatedIdentityCandidate,
            Self::Ambiguous=>Status::IdentityAmbiguous,
            Self::CandidateOnly=>Status::CandidateOnly,
            Self::Missing=>Status::MissingAfterLocalLookup,
            Self::Deleted=>Status::Deleted,
            Self::LibraryUnavailable=>Status::LibraryUnavailable,
            Self::IndexUnavailable=>Status::IndexUnavailable,
            Self::UnitUnavailable=>Status::UnitUnverified,
        })
    }
}
pub(crate) fn collect_receipt(snapshot:&StudySnapshot,library:&Path,names:&[String],
    receipt:Option<&crate::reference_reconciliation::ReferenceSyncReceipt>)->Result<MissingLiteratureContext>{
    use crate::{literature_identity::IdentityStatus as I,reference_reconciliation::ReferenceSyncAvailability};
    let reviewed=receipt.filter(|r|r.project_id==snapshot.id&&r.project_generation==snapshot.generation
        &&r.availability==ReferenceSyncAvailability::Ready && r.index_generation.is_some()
        &&LibraryReader::open(library).ok().and_then(|l|l.try_reference_lookup_generation().ok())==r.index_generation);
    let states=reviewed.map(|r|r.rows.iter().map(|row|(row.reference_id.as_str(),row)).collect::<std::collections::BTreeMap<_,_>>()).unwrap_or_default();
    let refs=snapshot.references.iter().map(|r|(r.id.as_str(),r)).collect::<std::collections::BTreeMap<_,_>>();
    collect_with_reconciliation(snapshot,library,names,|id|{
        let row=states.get(id)?;
        let reference=refs.get(id)?.current()?;
        if row.reference_status!=reference.status || row.original_unit_id!=reference.literature.unit_id
            || row.original_revision!=reference.literature.revision{return None}
        Some(match row.resolution.as_ref()?.status {
            I::ExactVersion=>ReconciledIdentity::ExactVersion,I::SameUuidNewer=>ReconciledIdentity::SameUuidNewer,
            I::RelocatedIdentity=>ReconciledIdentity::RelocatedIdentity,I::Ambiguous=>ReconciledIdentity::Ambiguous,
            I::CandidateOnly=>ReconciledIdentity::CandidateOnly,I::Missing=>ReconciledIdentity::Missing,
            I::Deleted=>ReconciledIdentity::Deleted,I::LibraryUnavailable=>ReconciledIdentity::LibraryUnavailable,
            I::IndexUnavailable=>ReconciledIdentity::IndexUnavailable,I::UnitUnavailable=>ReconciledIdentity::UnitUnavailable
        })
    })
}
/// The callback may only consult the reviewed project's exact, current
/// reconciliation receipt; no candidates or model-supplied identifiers.
pub(crate) fn collect_with_reconciliation(snapshot:&StudySnapshot,library:&Path,names:&[String],
    reconciliation:impl Fn(&str)->Option<ReconciledIdentity>)->Result<MissingLiteratureContext>{

    let reader=LibraryReader::open(library).ok();
    let refs=snapshot.references.iter().filter_map(|r|r.current().filter(|v|v.status!=ReferenceStatus::Detached).map(|v|(r,v)));
    let reference_count=refs.clone().count();
    // Prioritize explicitly marked missing references, then bounded exact
    // local probes for attached references. More than this is not claimed as checked.
    let mut rows=MissingLiteratureContext{reference_count,checked_count:0,issue_count:0,omitted_issues:0,issues:vec![],
        recovery_tools:[
            "list_study_references","get_study_reference","search_library","search_public_literature",
            "list_study_reference_candidates","replace_study_reference",
            litshop_plugins::acquisition_wire::SEARCH,litshop_plugins::acquisition_wire::STAGE,litshop_plugins::acquisition_wire::COMMIT,
        ]
            .into_iter().filter(|n|names.iter().any(|s|s.as_str()==*n)).map(str::to_owned).collect()};
    let ordered=refs.clone().filter(|(_,v)|v.status==ReferenceStatus::Missing)
        .chain(refs.filter(|(_,v)|v.status==ReferenceStatus::Attached));
    for (r,v) in ordered.take(MAX_PROBES){
        rows.checked_count+=1;
        let marked=v.status==ReferenceStatus::Missing;
        let direct=status(reader.as_ref(),&v.literature,marked);
        let state=match (direct,reconciliation(&r.id)){
            (Some(Status::OriginalUuidAbsentUnresolved),Some(observed @ (ReconciledIdentity::RelocatedIdentity|ReconciledIdentity::Ambiguous|ReconciledIdentity::CandidateOnly|ReconciledIdentity::Missing|ReconciledIdentity::IndexUnavailable)))=>observed.issue(marked),
            // A clean-generation receipt can be stale if files are edited
            // outside the library writer: do not let cached success override
            // current direct absence, tombstone, or an unverified revision.
            (direct,_)=>direct,
        };
        let Some(state)=state else{continue};
        rows.issue_count+=1;
        if rows.issues.len()>=MAX_ROWS{rows.omitted_issues+=1;continue}
        let retained=citation(&v.literature);
        let original=r.history.first().map(|h|citation(&h.literature)).filter(|m|m!=&retained);
        rows.issues.push(Row{reference_id:r.id.clone(),status:state,retained,original});
        if rows.projection().is_err() || serde_json::to_vec(&rows)?.len()>MAX_BYTES-384{rows.issues.pop();rows.omitted_issues+=1}
    }
    rows.projection()?;Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_reconciliation_candidate_only_without_foreign_id_or_stale_receipt()->Result<()>{
        use crate::{reference_reconciliation::observe_at,study_project::StudyProject};
        use litshop_core::{Library,Metadata};
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let root=t.path().canonicalize()?;
        let library=root.join("lib");
        let mut lib=Library::open(&library)?;
        let metadata=Metadata{doi:Some("10.1234/research".into()),creators:vec!["A".into()],date:Some("2024".into()),..Default::default()};
        let original=lib.create_with_metadata("Retained paper",metadata.clone())?;
        let p=StudyProject::create(&root.join("studies"),&library,"Study","")?;
        let snapshot=p.link(1,LiteratureSnapshot::from_manifest(&lib.load(&original)?)?)?;
        std::fs::rename(library.join("units").join(&original),root.join("retained-copy"))?;
        // Normal mutation reconciles the changed local inventory before
        // publishing a fresh index generation, then introduces a DOI match.
        let candidate=lib.create_with_metadata("Replacement",metadata)?;
        let receipt=observe_at(&root.join("cache"),p.root(),&library,&||true)?;
        use crate::literature_identity::IdentityStatus;
        assert_eq!(receipt.rows[0].resolution.as_ref().unwrap().status,IdentityStatus::RelocatedIdentity);
        let names=vec!["list_study_references".into()];
        let context=collect_receipt(&snapshot,&library,&names,Some(&receipt))?.projection()?;
        assert_eq!(context["snapshot"]["issues"][0]["status"],"relocated_identity_candidate");
        assert!(context.to_string().contains(&original)&&!context.to_string().contains(&candidate));
        use litshop_plugins::acquisition_wire::{SEARCH,STAGE,COMMIT};
        let recovery=|allowed:Vec<String>|->Result<Value>{
            let value=collect_receipt(&snapshot,&library,&allowed,Some(&receipt))?.projection()?;
            Ok(value["snapshot"]["recovery_tools"].clone())
        };
        assert_eq!(recovery(vec!["list_study_references".into()])?,json!(["list_study_references"]));
        assert_eq!(recovery(vec![SEARCH.into()])?,json!([SEARCH]));
        assert_eq!(recovery(vec![SEARCH.into(),STAGE.into(),COMMIT.into(),"unknown".into()])?,json!([SEARCH,STAGE,COMMIT]));

        let mut wrong=receipt.clone();wrong.project_id=uuid::Uuid::new_v4().to_string();
        let context=collect_receipt(&snapshot,&library,&names,Some(&wrong))?.projection()?;
        assert_eq!(context["snapshot"]["issues"][0]["status"],"original_uuid_absent_unresolved");
        lib.create("Changed index generation")?;
        let context=collect_receipt(&snapshot,&library,&names,Some(&receipt))?.projection()?;
        assert_eq!(context["snapshot"]["issues"][0]["status"],"original_uuid_absent_unresolved");
        assert_eq!(p.snapshot()?,snapshot);
        Ok(())
    }
    #[test]
    fn reconciliation_never_labels_relocated_or_unverified_identity_missing(){
        use ReconciledIdentity::*;
        for state in [ExactVersion,SameUuidNewer]{assert!(state.issue(false).is_none());assert!(matches!(state.issue(true),Some(Status::ReferenceMarkedMissing)))}
        assert!(matches!(RelocatedIdentity.issue(false),Some(Status::RelocatedIdentityCandidate)));
        assert!(matches!(Ambiguous.issue(false),Some(Status::IdentityAmbiguous)));
        assert!(matches!(CandidateOnly.issue(false),Some(Status::CandidateOnly)));
        assert!(matches!(Missing.issue(false),Some(Status::MissingAfterLocalLookup)));
        assert!(matches!(Deleted.issue(false),Some(Status::Deleted)));
        assert!(matches!(LibraryUnavailable.issue(false),Some(Status::LibraryUnavailable)));
        assert!(matches!(IndexUnavailable.issue(false),Some(Status::IndexUnavailable)));
        assert!(matches!(UnitUnavailable.issue(false),Some(Status::UnitUnverified)));
    }
}
