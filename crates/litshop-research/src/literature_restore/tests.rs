use super::*;
use litshop_core::{AnnotationInput, Metadata, inspect_unit_directory};
use std::{fs, path::Path};
use uuid::Uuid;

fn unit(id:&str, title:&str, library:&mut Library, root:&Path)->Result<LiteratureSnapshot>{
    library.create_with_metadata_and_id(title, Metadata{
        doi:Some("10.1000/Shared".into()),
        url:Some("https://example.test/paper".into()),
        ..Default::default()
    },id)?;
    let pdf=root.join(format!("{id}.pdf"));
    fs::write(&pdf,b"%PDF-1.4\nfixture immutable original\n")?;
    library.add_attachment(id,&pdf)?;
    library.add_note(id,"Original evidence note")?;
    let loaded=library.load(id)?;
    library.add_annotation(id,AnnotationInput{
        attachment_id:loaded.attachments[0].id.clone(),kind:"highlight".into(),
        text:"Original quote".into(),comment:"Original comment".into(),page:Some(1),
        timestamp_ms:None,anchor:serde_json::json!({}),color:Some("#ffff00".into()),
    })?;
    LiteratureSnapshot::from_manifest(&library.load(id)?)
}

#[test]
fn exact_unit_histories_notes_annotations_references_and_index_survive() -> Result<()> {
    let sandbox=tempfile::tempdir()?;
    let mut source=Library::open(sandbox.path().join("source"))?;
    let mut target=Library::open(sandbox.path().join("target"))?;
    let id=Uuid::new_v4().to_string();
    let snapshot=unit(&id,"Historical title",&mut source,sandbox.path())?;
    // The research transcript references an older exact revision, but the
    // package includes later history as well.
    source.set_title(&id,"Final literature title")?;
    source.add_note(&id,"Later evidence note")?;
    let before=inspect_unit_directory(&source.unit_path(&id)?)?;
    let source_head=source.load(&id)?;
    let path=sandbox.path().join("source.lit");
    source.export_lit(&id,&path)?;
    let original=fs::read(&path)?;
    let unrelated=target.create_with_metadata("Same DOI unrelated history",Metadata{
        doi:Some("https://doi.org/10.1000/shared".into()),..Default::default()
    })?;
    let packages=BTreeMap::from([(id.clone(),path.clone())]);
    let expected=BTreeMap::from([(id.clone(),vec![snapshot.clone()])]);
    let result=restore_literature_checked(&mut target,&packages,&expected,&||true)?;
    assert_eq!(result,BTreeMap::from([(id.clone(),id.clone())]));
    assert_eq!(target.load(&id)?,source_head);
    assert_eq!(inspect_unit_directory(&target.unit_path(&id)?)?,before);
    assert_eq!(target.load_revision(&id,snapshot.revision)?,source.load_revision(&id,snapshot.revision)?);
    assert_eq!(resolve_reference(&target,&snapshot,&result)?,ReferenceResolution::Restored{local_id:id.clone(),revision:snapshot.revision});
    assert!(target.search("Final literature title")?.iter().any(|item|item.id==id));
    assert_eq!(restore_literature_checked(&mut target,&packages,&expected,&||true)?,result);
    assert_eq!(target.load(&id)?,source_head);
    assert_eq!(target.list()?.len(),2);
    assert_eq!(target.load(&unrelated)?.title,"Same DOI unrelated history");
    drop(target);
    let target=Library::open(sandbox.path().join("target"))?;
    assert_eq!(target.load(&id)?,source_head);
    assert_eq!(inspect_unit_directory(&source.unit_path(&id)?)?,before);
    assert_eq!(fs::read(path)?,original);
    Ok(())
}

#[test]
fn conflict_or_malformed_package_prevents_any_batch_publication() -> Result<()> {
    let sandbox=tempfile::tempdir()?;
    let mut source=Library::open(sandbox.path().join("source"))?;
    let mut target=Library::open(sandbox.path().join("target"))?;
    let mut ids=[Uuid::new_v4().to_string(),Uuid::new_v4().to_string()];
    ids.sort();
    let first=&ids[0];let second=&ids[1];
    let first_snap=unit(first,"First paper",&mut source,sandbox.path())?;
    let second_snap=unit(second,"Second paper",&mut source,sandbox.path())?;
    let first_path=sandbox.path().join("first.lit");
    let second_path=sandbox.path().join("second.lit");
    source.export_lit(first,&first_path)?;
    source.export_lit(second,&second_path)?;
    // Local copy has an exact prefix of the package history; the strict
    // research path must refuse the ordinary .lit fast-forward anyway.
    target.import_lit(&second_path)?;
    source.set_title(second,"New title")?;
    let advanced=sandbox.path().join("advanced.lit");
    source.export_lit(second,&advanced)?;
    let before=inspect_unit_directory(&target.unit_path(second)?)?;
    let packages=BTreeMap::from([(first.clone(),first_path.clone()),(second.clone(),advanced)]);
    let expectations=BTreeMap::from([(first.clone(),vec![first_snap.clone()]),(second.clone(),vec![second_snap.clone()])]);
    assert!(restore_literature_checked(&mut target,&packages,&expectations,&||true).is_err());
    assert!(target.load(first).is_err());
    assert_eq!(inspect_unit_directory(&target.unit_path(second)?)?,before);
    let mut false_snapshot=second_snap.clone();
    false_snapshot.title="False historical title".into();
    let exact=BTreeMap::from([(first.clone(),first_path.clone()),(second.clone(),second_path.clone())]);
    let wrong=BTreeMap::from([(first.clone(),vec![first_snap]),(second.clone(),vec![false_snapshot])]);
    assert!(restore_literature_checked(&mut target,&exact,&wrong,&||true).is_err());
    assert!(target.load(first).is_err());
    let incorrect_id=BTreeMap::from([(first.clone(),first_path.clone()),(second.clone(),first_path)]);
    assert!(restore_literature(&mut target,&incorrect_id,&||true).is_err());
    assert!(target.load(first).is_err());
    fs::write(&second_path,b"malformed")?;
    assert!(restore_literature(&mut target,&exact,&||true).is_err());
    assert!(target.load(first).is_err());
    assert_eq!(target.list()?.len(),1);
    assert_eq!(inspect_unit_directory(&target.unit_path(second)?)?,before);
    assert_eq!(fs::read_dir(target.root().join("staging"))?.count(),0);
    Ok(())
}

#[test]
fn missing_and_revocation_preserve_original_reference_without_guessing() -> Result<()> {
    let sandbox=tempfile::tempdir()?;
    let mut source=Library::open(sandbox.path().join("source"))?;
    let mut target=Library::open(sandbox.path().join("target"))?;
    let id=Uuid::new_v4().to_string();
    let snapshot=unit(&id,"Missing paper",&mut source,sandbox.path())?;
    let same_doi=target.create_with_metadata("Other paper",Metadata{doi:snapshot.doi.clone(),..Default::default()})?;
    let expected=BTreeMap::from([(id.clone(),vec![snapshot.clone()])]);
    let empty=restore_literature_checked(&mut target,&BTreeMap::new(),&expected,&||true)?;
    assert!(empty.is_empty());
    assert_eq!(resolve_reference(&target,&snapshot,&empty)?,ReferenceResolution::Unresolved(snapshot.clone()));
    assert_eq!(resolve_reference(&target,&snapshot,&BTreeMap::from([(id.clone(),same_doi)]))?,ReferenceResolution::Unresolved(snapshot.clone()));
    let path=sandbox.path().join("paper.lit");source.export_lit(&id,&path)?;
    let packages=BTreeMap::from([(id.clone(),path)]);
    let calls=std::cell::Cell::new(0);
    assert!(restore_literature_checked(&mut target,&packages,&expected,&||{
        calls.set(calls.get()+1);calls.get()<4
    }).is_err());
    assert!(target.load(&id).is_err());
    assert_eq!(fs::read_dir(target.root().join("staging"))?.count(),0);
    let result=restore_literature_checked(&mut target,&packages,&expected,&||true)?;
    target.delete(&id)?;
    assert_eq!(resolve_reference(&target,&snapshot,&result)?,ReferenceResolution::Unresolved(snapshot));
    assert!(restore_literature_checked(&mut target,&packages,&expected,&||true).is_err());
    assert!(target.load(&id)?.deleted);
    Ok(())
}

#[test]
fn sealed_result_must_be_from_the_source_research() -> Result<()> {
    use crate::research_result::{ArchiveContents,ArchivePreview,ArchivedFile,ArchivedTask,ResearchResultManifest,ResultFileRole};
    use crate::study_scheduler::TaskStatus;
    use litshop_core::{RESEARCH_RESULT_ITEM_TYPE,RESEARCH_RESULT_MANIFEST_KEY,RESEARCH_RESULT_DIGEST_KEY};
    use sha2::{Digest,Sha256};
    let dir=tempfile::tempdir()?;
    let mut source=Library::open(dir.path().join("source"))?;
    let mut target=Library::open(dir.path().join("target"))?;
    let project_id=Uuid::new_v4().to_string();
    let title="Verified result";
    let mut stage=source.begin_import_unit(title)?;
    let report=dir.path().join("report.md");fs::write(&report,b"# Result: recorded evidence")?;
    stage.add_attachment(&report)?;
    let m=stage.load()?;
    let a=&m.attachments[0];
    let preview=ArchivePreview{schema:1,unit_id:m.id.clone(),unit_revision:m.revision+1,contents:ArchiveContents{
        title:title.into(),project_id:project_id.clone(),workspace_id:project_id.clone(),project_generation:1,schedule_revision:1,
        references:vec![],todos:vec![],remote_workspace_snapshot:None,proposal_id:None,resident_service:None,
        tasks:vec![ArchivedTask{id:Uuid::new_v4().to_string(),title:"Verify".into(),revision:1,dependencies:vec![],
            status:TaskStatus::Succeeded,run_id:Some(Uuid::new_v4().to_string()),ended_ms:Some(1),result_sha256:Some("a".repeat(64))}],
        files:vec![ArchivedFile{path:"report.md".into(),role:ResultFileRole::FinalReport,attachment_id:a.id.clone(),size:a.size,sha256:a.sha256.clone()}],
    }};
    let reviewed_sha256=preview.review_sha256()?;
    let seal=ResearchResultManifest{schema:preview.schema,unit_id:preview.unit_id,unit_revision:preview.unit_revision,contents:preview.contents,reviewed_sha256:reviewed_sha256.clone(),owner_confirmed_ms:1};
    let raw=serde_json::to_string(&seal)?;
    let metadata=Metadata{item_type:Some(RESEARCH_RESULT_ITEM_TYPE.into()),extra:BTreeMap::from([
        (RESEARCH_RESULT_MANIFEST_KEY.into(),raw.clone()),
        (RESEARCH_RESULT_DIGEST_KEY.into(),format!("{:x}",Sha256::digest(raw.as_bytes()))),
    ]),..Metadata::default()};
    let id=source.publish_reviewed_research_result_checked(stage,metadata,&reviewed_sha256,true,&||Ok(()))?;
    let snapshot=LiteratureSnapshot::from_manifest(&source.load(&id)?)?;
    assert_eq!(ResearchResultManifest::from_unit(&source.load(&id)?)?,seal);
    let path=dir.path().join("result.lit");source.export_lit(&id,&path)?;
    let packages=BTreeMap::from([(id.clone(),path)]);
    let expected=BTreeMap::from([(id.clone(),vec![snapshot])]);
    let results=BTreeSet::from([id.clone()]);
    assert!(restore_literature_checked_for_project(&mut target,&packages,&expected,&results,&Uuid::new_v4().to_string(),&||true).is_err());
    assert!(target.list()?.is_empty());
    let unrelated=Uuid::new_v4().to_string();
    let unrelated_snapshot=unit(&unrelated,"Unrelated package",&mut source,dir.path())?;
    let unrelated_path=dir.path().join("unrelated.lit");source.export_lit(&unrelated,&unrelated_path)?;
    let mut smuggled_packages=packages.clone();smuggled_packages.insert(unrelated.clone(),unrelated_path);
    let mut smuggled_expected=expected.clone();smuggled_expected.insert(unrelated,vec![unrelated_snapshot]);
    assert!(restore_literature_checked_for_project_closure(&mut target,&smuggled_packages,&smuggled_expected,
        &results,&project_id,&BTreeSet::new(),&||true).is_err());
    assert!(target.list()?.is_empty());
    let mapping=restore_literature_checked_for_project(&mut target,&packages,&expected,&results,&project_id,&||true)?;
    assert_eq!(mapping.get(&id),Some(&id));
    assert_eq!(ResearchResultManifest::from_unit(&target.load(&id)?)?,seal);
    Ok(())
}

#[test]
fn mid_commit_revocation_retains_only_complete_units_and_retry_reuses_them()->Result<()>{
    let sandbox=tempfile::tempdir()?;
    let mut source=Library::open(sandbox.path().join("source"))?;
    let mut target=Library::open(sandbox.path().join("target"))?;
    let mut ids=[Uuid::new_v4().to_string(),Uuid::new_v4().to_string()];ids.sort();
    let mut packages=BTreeMap::new();
    let mut expected=BTreeMap::new();
    for id in &ids{
        let snapshot=unit(id,"Portable literature",&mut source,sandbox.path())?;
        let path=sandbox.path().join(format!("{id}.lit"));
        source.export_lit(id,&path)?;
        packages.insert(id.clone(),path);
        expected.insert(id.clone(),vec![snapshot]);
    }
    let first=target.root().join("units").join(&ids[0]);
    // The owner revokes after the first canonical directory publication,
    // not during private staging. The next unit must not become visible.
    assert!(restore_literature_checked(&mut target,&packages,&expected,&||!first.exists()).is_err());
    target.verify_unit(&ids[0])?;
    assert!(target.load(&ids[1]).is_err());
    let exact=inspect_unit_directory(&target.unit_path(&ids[0])?)?;
    let mapping=restore_literature_checked(&mut target,&packages,&expected,&||true)?;
    assert_eq!(mapping.len(),2);
    assert_eq!(inspect_unit_directory(&target.unit_path(&ids[0])?)?,exact);
    target.verify_unit(&ids[1])?;
    Ok(())
}
