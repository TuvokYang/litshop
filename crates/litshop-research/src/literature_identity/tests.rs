use super::*;
use litshop_core::{Library,Metadata};
use uuid::Uuid;

fn specimen(title:&str,doi:Option<&str>,author:Option<&str>,date:Option<&str>)->LiteratureSnapshot{
    LiteratureSnapshot{unit_id:Uuid::new_v4().to_string(),revision:1,title:title.into(),doi:doi.map(str::to_owned),
        url:Some("https://example.org/paper".into()),creators:author.into_iter().map(str::to_owned).collect(),
        date:date.map(str::to_owned),publication:None,item_type:None,result_seal_sha256:None}
}
fn publish(library:&mut Library,s:&LiteratureSnapshot)->Result<LiteratureSnapshot>{
    let id=library.create_with_metadata(&s.title,Metadata{
        creators:s.creators.clone(),doi:s.doi.clone(),date:s.date.clone(),url:s.url.clone(),..Default::default()
    })?;
    LiteratureSnapshot::from_manifest(&library.load(&id)?)
}
#[test]
fn unicode_casefold_nfkc_and_length_separated_fields(){
    let a=specimen(" ＳＴＲＡＳＳＥ  ﬁ  K ",None,Some("Σ όνομα"),Some("２０２５"));
    let b=specimen("Straße fi k",None,Some("ς όνομα"),Some("2025-02-05"));
    assert_eq!(citation_identity_sha256(&a),citation_identity_sha256(&b));
    assert!(citation_identity_sha256(&a).is_some());
    let mut other=b.clone();other.date=Some("2024".into());
    assert_ne!(citation_identity_sha256(&a),citation_identity_sha256(&other));
    other=b.clone();other.creators.clear();
    assert!(citation_identity_sha256(&other).is_none());
    assert_eq!(bibliographic_identity_match(&a,&b),Some(IdentityBasis::CitationSha256));
}
#[test]
fn exact_uuid_newer_relocated_ambiguous_and_no_doi_overwrite()->Result<()>{
    let dir=tempfile::tempdir()?;
    let mut library=Library::open(dir.path().join("library"))?;
    let original=specimen("An old title",Some("https://doi.org/10.1000/Test"),Some("First author"),Some("2024"));
    let first=publish(&mut library,&original)?;
    let lookup=|s:&LiteratureSnapshot|resolve_reference_identity(library.root(),s,&||true);
    let restored=lookup(&original)?;
    assert_eq!(restored.status,IdentityStatus::RelocatedIdentity);
    assert_eq!(restored.local_id,Some(first.unit_id.clone()));
    assert_eq!(restored.basis,Some(IdentityBasis::NormalizedDoi));
    assert_eq!(lookup(&first)?.status,IdentityStatus::ExactVersion);
    let mut md=library.load(&first.unit_id)?.metadata;
    md.collections.push("Renamed folder".into());
    library.set_metadata(&first.unit_id,md)?;
    let current=resolve_reference_identity(library.root(),&first,&||true)?;
    assert_eq!(current.status,IdentityStatus::SameUuidNewer);
    assert!(current.local_revision.unwrap()>first.revision);
    let second=publish(&mut library,&specimen("Another revision",Some("10.1000/test"),Some("Other author"),Some("2026")))?;
    let rr=resolve_reference_identity(library.root(),&original,&||true)?;
    assert_eq!(rr.status,IdentityStatus::Ambiguous);
    assert_eq!(rr.local_id,None);
    assert!(rr.candidates.contains(&first.unit_id)&&rr.candidates.contains(&second.unit_id));
    assert_eq!(library.list()?.len(),2);
    library.delete(&first.unit_id)?;
    let deleted=resolve_reference_identity(library.root(),&first,&||true)?;
    assert_eq!(deleted.status,IdentityStatus::Deleted);
    assert_eq!(deleted.candidates,vec![second.unit_id.clone()]);
    assert!(deleted.local_id.is_none());
    assert_eq!(library.load(&second.unit_id)?.title,"Another revision");
    Ok(())
}
#[test]
fn no_doi_fingerprint_and_incomplete_metadata_candidate_only()->Result<()>{
    let dir=tempfile::tempdir()?;
    let mut library=Library::open(dir.path().join("library"))?;
    let a=specimen("Ｓtraße fi 物 理",None,Some("Author Σ"),Some("2025"));
    let b=specimen("STRASSE ﬁ 物理",None,Some("authorς"),Some("2025-11-24"));
    let local=publish(&mut library,&b)?;
    let r=resolve_reference_identity(library.root(),&a,&||true)?;
    assert_eq!(r.status,IdentityStatus::RelocatedIdentity);
    assert_eq!(r.local_id,Some(local.unit_id));
    assert_eq!(r.basis,Some(IdentityBasis::CitationSha256));
    let mut partial=a.clone();partial.creators.clear();
    assert_eq!(resolve_reference_identity(library.root(),&partial,&||true)?.status,IdentityStatus::CandidateOnly);
    let mut year_changed=a.clone();year_changed.date=Some("2026".into());
    let other=resolve_reference_identity(library.root(),&year_changed,&||true)?;
    assert_eq!(other.status,IdentityStatus::CandidateOnly);
    assert!(other.local_id.is_none());
    Ok(())
}
#[test]
fn missing_offline_dirty_index_and_unit_unavailable_distinct()->Result<()>{
    let dir=tempfile::tempdir()?;
    let root=dir.path().join("library");
    let mut library=Library::open(&root)?;
    let s=specimen("Unknown paper",Some("10.1000/unknown"),Some("Other"),Some("2026"));
    assert_eq!(resolve_reference_identity(&root,&s,&||true)?.status,IdentityStatus::Missing);
    assert_eq!(resolve_reference_identity(&dir.path().join("offline"),&s,&||true)?.status,IdentityStatus::LibraryUnavailable);
    let actual=publish(&mut library,&s)?;
    drop(library);
    // This is deliberately an interrupted disposable projection, not a
    // missing literature unit. Existing exact direct ID remains resolvable.
    let db=rusqlite::Connection::open(root.join("library.sqlite"))?;
    db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1",[])?;
    drop(db);
    assert_eq!(probe_reference_generation(&root),LibraryIdentityGeneration::IndexUnavailable);
    assert_eq!(resolve_reference_identity(&root,&s,&||true)?.status,IdentityStatus::IndexUnavailable);
    assert_eq!(resolve_reference_identity(&root,&actual,&||true)?.status,IdentityStatus::ExactVersion);
    let unit=root.join("units").join(&actual.unit_id);
    std::fs::rename(&unit,dir.path().join("unavailable-unit"))?;
    std::fs::write(&unit,b"not a unit; cannot claim missing")?;
    assert_eq!(resolve_reference_identity(&root,&actual,&||true)?.status,IdentityStatus::UnitUnavailable);
    Ok(())
}
