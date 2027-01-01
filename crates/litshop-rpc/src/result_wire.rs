//! Exact, scalar-only projection of the already sealed result manifest.
//! This validates the archive seal/attachment identity, not a new physical
//! attachment read, restore, live source availability or scientific result.
use crate::*;
use anyhow::{Context,Result,ensure};
use litshop_core::{UnitManifest,is_sealed_research_result,RESEARCH_RESULT_ITEM_TYPE};
use litshop_research::{research_result::{ResearchResultManifest,ResultFileRole,MAX_RESULT_FILES},
    study_project::{ReferenceStatus,MAX_PROJECT_REFERENCES,MAX_REFERENCE_VERSIONS},
    study_scheduler::{TaskStatus,TodoStatus,MAX_STUDY_TASKS,MAX_STUDY_TODOS}};

pub(crate) fn project(m:&UnitManifest)->Result<Option<ResearchResultSummary>>{
    if !is_sealed_research_result(m){return Ok(None)}
    let manifest=ResearchResultManifest::from_unit(m)?;
    let c=&manifest.contents;
    let mut row=ResearchResultSummary{item_revision:manifest.unit_revision,remote_workspace_snapshot_recorded:c.remote_workspace_snapshot.is_some(),..Default::default()};
    let service=c.resident_service.as_ref();
    for task in &c.tasks{
        if service.is_some_and(|r|r.task_id==task.id){continue}
        match task.status{TaskStatus::Succeeded=>row.completed_tasks+=1,TaskStatus::Invalidated=>row.invalidated_tasks+=1,_=>anyhow::bail!("Unexpected ordinary archive task state")}
    }
    if let Some(r)=service{
        let status=match r.status{TaskStatus::Pending=>ResearchTaskStatus::Pending,TaskStatus::Cancelled=>ResearchTaskStatus::Cancelled,
            TaskStatus::Interrupted=>ResearchTaskStatus::Interrupted,TaskStatus::Failed=>ResearchTaskStatus::Failed,_=>anyhow::bail!("Unexpected resident archive status")};
        row.resident_service=Some(ResearchResultResidentSummary{status:status as i32,attempt_count:r.attempt_count,reserved_before_first_launch:r.assignment_sequence.is_none()});
    }
    for todo in &c.todos{match todo.status{TodoStatus::Done=>row.done_todos+=1,TodoStatus::Invalidated=>row.invalidated_todos+=1,TodoStatus::Pending=>row.pending_todos+=1,TodoStatus::Running=>row.running_todos+=1}}
    let mut file_counts=[0u32;7];
    for file in &c.files{let role=match file.role{ResultFileRole::FinalReport=>ResearchResultFileRole::FinalReport,ResultFileRole::Source=>ResearchResultFileRole::Source,
        ResultFileRole::Script=>ResearchResultFileRole::Script,ResultFileRole::DependencyManifest=>ResearchResultFileRole::DependencyManifest,
        ResultFileRole::Input=>ResearchResultFileRole::Input,ResultFileRole::Output=>ResearchResultFileRole::Output,ResultFileRole::Evidence=>ResearchResultFileRole::Evidence};
        file_counts[role as usize-1]+=1;
    }
    row.file_roles=file_counts.iter().enumerate().filter(|(_,n)|**n>0).map(|(i,n)|ResearchResultFileCount{role:(i+1) as i32,count:*n}).collect();
    for reference in &c.references{
        row.reference_versions+=u32::try_from(reference.history.len())?;
        match reference.current().context("Missing archived reference version")?.status{ReferenceStatus::Attached=>row.attached_refs+=1,ReferenceStatus::Missing=>row.missing_refs+=1,ReferenceStatus::Detached=>row.detached_refs+=1}
    }
    ensure!(valid(&row,m.revision,u32::try_from(m.attachments.len())?),"Invalid result summary");
    Ok(Some(row))
}
fn sum(rows:&[u32])->u64{rows.iter().map(|n|u64::from(*n)).sum()}
fn valid(r:&ResearchResultSummary,revision:u64,attachments:u32)->bool{
    let tasks=sum(&[r.completed_tasks,r.invalidated_tasks])+if r.resident_service.is_some(){1}else{0};
    let todos=sum(&[r.done_todos,r.invalidated_todos,r.pending_todos,r.running_todos]);
    let refs=sum(&[r.attached_refs,r.missing_refs,r.detached_refs]);
    let resident=r.resident_service.as_ref().is_none_or(|s|{
        match ResearchTaskStatus::try_from(s.status){
            Ok(ResearchTaskStatus::Pending)=>!s.reserved_before_first_launch||s.attempt_count==0,
            Ok(ResearchTaskStatus::Cancelled)=>!s.reserved_before_first_launch,
            Ok(ResearchTaskStatus::Interrupted|ResearchTaskStatus::Failed)=>!s.reserved_before_first_launch&&s.attempt_count>0,
            _=>false,
        }
    });
    let mut previous=0;let mut file_count=0u64;let mut final_report=0;
    if r.file_roles.len()>7{return false}
    for f in &r.file_roles{
        if !(1..=7).contains(&f.role)||f.role<=previous||f.count==0{return false}
        previous=f.role;file_count+=u64::from(f.count);
        if f.role==ResearchResultFileRole::FinalReport as i32{final_report=f.count;}
    }
    revision>1&&r.item_revision==revision&&r.completed_tasks>0&&tasks<=MAX_STUDY_TASKS as u64&&todos<=MAX_STUDY_TODOS as u64&&(r.pending_todos==0&&r.running_todos==0||r.invalidated_tasks>0)
        &&refs<=MAX_PROJECT_REFERENCES as u64&&u64::from(r.reference_versions)>=refs&&r.reference_versions<=MAX_REFERENCE_VERSIONS as u32
        &&(refs>0||r.reference_versions==0)&&resident&&final_report==1&&file_count==u64::from(attachments)&&file_count<=MAX_RESULT_FILES as u64
}
/// Legacy ordinary replies may omit the additive projection. A result
/// summary never coexists with editable metadata, a new writer digest, or a
/// bibliographic validation summary claimed for the sealed result itself.
pub(crate) fn valid_detail(d:&ItemDetail)->bool{
    d.research_result.as_ref().is_none_or(|r|d.summary.as_ref().is_some_and(|s|valid(r,s.revision,d.attachments))
        && d.item_type.as_ref().is_some_and(|t|t.value==RESEARCH_RESULT_ITEM_TYPE)
        &&d.editable.is_none()&&d.manifest_sha256.is_empty()&&d.notes==0&&d.annotations==0&&d.verification.is_none())
}

pub(crate) fn valid_list(request:&ListSealedResearchResults,page:&SealedResearchResultsPage)->bool{
    let valid_uuid=|s:&str|uuid::Uuid::parse_str(s).is_ok_and(|u|!u.is_nil()&&u.to_string()==s);
    let limit=request.candidate_limit;
    if !(1..=litshop_core::MAX_RESEARCH_RESULT_CANDIDATES as u32).contains(&limit)||!valid_uuid(&page.generation)
        ||page.examined>limit||page.unverified>page.examined||page.items.len() as u64+u64::from(page.unverified)>u64::from(page.examined){return false}
    if request.after.as_ref().is_some_and(|c|!valid_uuid(&c.token)||c.generation!=page.generation){return false}
    if page.next.as_ref().is_some_and(|c|c.generation!=page.generation||!valid_uuid(&c.token)||request.after.as_ref().is_some_and(|a|a.token==c.token)||page.examined!=limit){return false}
    let mut previous="";
    for item in &page.items{
        if !valid_uuid(&item.id)||item.id.as_str()<=previous||item.revision<=1||item.title.is_empty()||item.title.trim()!=item.title||item.title.len()>8192||item.title.chars().any(char::is_control)
            {return false}
        previous=&item.id;
    }
    true
}

#[cfg(test)]
mod tests{
    use super::*;
    use litshop_core::{Library,Metadata,RESEARCH_RESULT_MANIFEST_KEY,RESEARCH_RESULT_DIGEST_KEY};
    use litshop_research::{research_result::{ArchiveContents,ArchivePreview,ArchivedFile,ArchivedTask,ArchivedTodo,WorkspaceSnapshotRef},
        study_project::{StudyReference,LiteratureSnapshot,ReferenceVersion,ReferenceEvent},study_scheduler::ResidentResultWitness};
    use sha2::{Digest,Sha256};use uuid::Uuid;use std::{fs,collections::BTreeMap};
    fn id()->String{Uuid::new_v4().to_string()}
    /// Real Core-sealed fixture with actual staged attachments. Domain manifest
    /// validation (including the historical service witness) is independently
    /// required; the forged variant has a correct shallow seal but bad proof.
    fn sealed(forged:bool)->Result<UnitManifest>{
        let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
        let title="Sealed fixture";let mut stage=lib.begin_import_unit(title)?;
        let report=dir.path().join("report.md");let evidence=dir.path().join("evidence.txt");fs::write(&report,b"# Report")?;fs::write(&evidence,b"Evidence")?;
        stage.add_attachment(&report)?;stage.add_attachment(&evidence)?;let m=stage.load()?;
        let project=id();let ordinary=id();let invalidated=id();let service=id();
        let task=|id:String,status:TaskStatus,revision:u64|ArchivedTask{id,title:"Private task".into(),revision,dependencies:vec![],status,
            run_id:Some(self::id()),ended_ms:Some(1),result_sha256:if status==TaskStatus::Succeeded{Some("a".repeat(64))}else{None}};
        let todos=vec![ArchivedTodo{id:id(),task_id:ordinary.clone(),title:"Done".into(),revision:1,status:TodoStatus::Done,ended_ms:Some(1)},ArchivedTodo{id:id(),task_id:invalidated.clone(),title:"Pending".into(),revision:2,status:TodoStatus::Pending,ended_ms:None}];
        let reference=|status:ReferenceStatus|{let literature=LiteratureSnapshot{unit_id:id(),revision:1,title:"Private source".into(),doi:None,url:None,creators:vec![],date:None,publication:None,item_type:None,result_seal_sha256:None};
            let mut history=vec![ReferenceVersion{generation:1,status:ReferenceStatus::Attached,event:ReferenceEvent::Link,literature:literature.clone()}];
            if status!=ReferenceStatus::Attached{history.push(ReferenceVersion{generation:2,status,event:if status==ReferenceStatus::Missing{ReferenceEvent::MarkMissing}else{ReferenceEvent::Detach},literature});}
            StudyReference{id:id(),history}};
        let preview=ArchivePreview{schema:1,unit_id:m.id.clone(),unit_revision:m.revision+1,contents:ArchiveContents{title:title.into(),project_id:project.clone(),workspace_id:project.clone(),project_generation:2,schedule_revision:20,
            references:vec![reference(ReferenceStatus::Attached),reference(ReferenceStatus::Missing),reference(ReferenceStatus::Detached)],tasks:vec![task(ordinary,TaskStatus::Succeeded,10),task(invalidated,TaskStatus::Invalidated,11),task(service.clone(),TaskStatus::Cancelled,12)],todos,
            remote_workspace_snapshot:Some(WorkspaceSnapshotRef{workspace_id:project.clone(),revision_id:id(),manifest_sha256:"c".repeat(64)}),
            files:m.attachments.iter().map(|a|ArchivedFile{path:a.file_name.clone(),role:if a.file_name=="report.md"{ResultFileRole::FinalReport}else{ResultFileRole::Evidence},attachment_id:a.id.clone(),size:a.size,sha256:a.sha256.clone()}).collect(),proposal_id:None,
            resident_service:Some(ResidentResultWitness{project_id:project,task_id:service,task_revision:if forged{13}else{12},status:TaskStatus::Cancelled,delegation_sequence:2,reservation_sequence:Some(2),assignment_sequence:Some(3),coordinator_epoch:id(),authority_generation:2,attempt_count:1,schedule_sha256:"d".repeat(64)})}};
        let reviewed_sha256=preview.review_sha256()?;
        let sealed=ResearchResultManifest{schema:preview.schema,unit_id:preview.unit_id,unit_revision:preview.unit_revision,contents:preview.contents,reviewed_sha256:reviewed_sha256.clone(),owner_confirmed_ms:1};
        let raw=serde_json::to_string(&sealed)?;let digest=format!("{:x}",Sha256::digest(raw.as_bytes()));
        let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:BTreeMap::from([(RESEARCH_RESULT_MANIFEST_KEY.into(),raw),(RESEARCH_RESULT_DIGEST_KEY.into(),digest)]),..Default::default()};
        let id=lib.publish_reviewed_research_result_checked(stage,metadata,&reviewed_sha256,true,&||Ok(()))?;lib.load(&id)
    }
    #[test]
    fn actual_sealed_projection_retains_service_and_counts_without_private_locators()->Result<()>{
        let m=sealed(false)?;let row=project(&m)?.context("Result summary missing")?;
        assert_eq!((row.completed_tasks,row.invalidated_tasks,row.done_todos,row.pending_todos),(1,1,1,1));
        assert_eq!((row.attached_refs,row.missing_refs,row.detached_refs,row.reference_versions),(1,1,1,5));assert!(row.remote_workspace_snapshot_recorded);
        assert_eq!(row.resident_service.as_ref().unwrap().status,ResearchTaskStatus::Cancelled as i32);assert_eq!(row.resident_service.as_ref().unwrap().attempt_count,1);
        assert_eq!(row.file_roles,vec![ResearchResultFileCount{role:ResearchResultFileRole::FinalReport as i32,count:1},ResearchResultFileCount{role:ResearchResultFileRole::Evidence as i32,count:1}]);
        let text=format!("{row:?}");assert!(!text.contains(m.id.as_str())&&!text.contains("report.md")&&!text.contains("Private source")&&!text.contains("Private task"));
        let d=ItemDetail{summary:Some(ItemSummary{id:m.id.clone(),title:m.title.clone(),revision:m.revision}),item_type:Some(OptionalString{value:RESEARCH_RESULT_ITEM_TYPE.into()}),attachments:2,research_result:Some(row),..Default::default()};assert!(valid_detail(&d));
        let mut forged=d.clone();forged.editable=Some(EditableMetadata::default());assert!(!valid_detail(&forged));
        let mut forged=d.clone();forged.research_result.as_mut().unwrap().resident_service.as_mut().unwrap().status=ResearchTaskStatus::Succeeded as i32;assert!(!valid_detail(&forged));
        let mut forged=d.clone();forged.research_result.as_mut().unwrap().file_roles[1].role=ResearchResultFileRole::FinalReport as i32;assert!(!valid_detail(&forged));
        let mut forged=d;forged.research_result.as_mut().unwrap().item_revision+=1;assert!(!valid_detail(&forged));
        let mut lookalike=m;lookalike.metadata.extra.clear();assert!(project(&lookalike)?.is_none()); // type label alone isn't a result
        let bad=sealed(true)?;assert!(is_sealed_research_result(&bad)&&project(&bad).is_err()); // shallow seal valid, full resident proof forged
        Ok(())
    }
}
