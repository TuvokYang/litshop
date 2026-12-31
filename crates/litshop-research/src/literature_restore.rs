//! Restore portable research literature into the separately owned local library.
//! The archive and historical messages are immutable; resolution is a mapping,
//! not an edit of identifiers or snapshots embedded in the transcript.
use crate::study_project::{LiteratureSnapshot, MAX_PROJECT_REFERENCES, MAX_REFERENCE_VERSIONS};
use anyhow::{ensure, Context, Result};
use litshop_core::{Library, StrictLitRestore};
use std::{collections::{BTreeMap,BTreeSet}, path::PathBuf};

pub type LiteratureRestoreMap = BTreeMap<String, String>;
pub type LiteratureExpectations = BTreeMap<String, Vec<LiteratureSnapshot>>;

const MAX_RESTORE_EXPANDED_BYTES: u64 = 128 * 1024 * 1024 * 1024;

fn check(guard:&dyn Fn()->bool)->Result<()> {
    ensure!(guard(), "Research literature restore cancelled or revoked");
    Ok(())
}

/// Restore complete units from already extracted, verified, private package files.
/// Only exact same-ID copies are reused. Same DOI/different UUID never deduplicates,
/// and same UUID/divergent history is a conflict. No remote lookup or overwrite.
pub fn restore_literature(
    library:&mut Library,
    packages:&BTreeMap<String,PathBuf>,
    guard:&dyn Fn()->bool,
)->Result<LiteratureRestoreMap>{
    restore_impl(library,packages,None,None,guard)
}

/// Additionally verify every supplied referenced historical revision against its
/// portable bibliographic snapshot. An expectation without an embedded package
/// is deliberately not assigned a local ID. Its DOI, URL and title stay intact.
/// Every package must belong to a supplied expected reference.
pub fn restore_literature_checked(
    library:&mut Library,
    packages:&BTreeMap<String,PathBuf>,
    expected:&LiteratureExpectations,
    guard:&dyn Fn()->bool,
)->Result<LiteratureRestoreMap>{
    restore_impl(library,packages,Some(expected),None,guard)
}

/// Validate exact sealed result ownership as well as referenced literature.
/// A result may be absent from the portable archive only as an unresolved
/// snapshot; every result claimed present must have a true sealed .lit unit.
pub fn restore_literature_checked_for_project(
    library:&mut Library,
    packages:&BTreeMap<String,PathBuf>,
    expected:&LiteratureExpectations,
    result_ids:&BTreeSet<String>,
    project_id:&str,
    guard:&dyn Fn()->bool,
)->Result<LiteratureRestoreMap>{
    ensure!(uuid::Uuid::parse_str(project_id).is_ok_and(|u|u.get_version_num()==4&&u.to_string()==project_id),
        "Invalid source research identity");
    ensure!(result_ids.iter().all(|id|packages.contains_key(id)&&expected.contains_key(id)),
        "Expected sealed research result package is absent");
    restore_impl(library,packages,Some(expected),Some((result_ids,project_id)),guard)
}

fn restore_impl(
    library:&mut Library,
    packages:&BTreeMap<String,PathBuf>,
    expected:Option<&LiteratureExpectations>,
    project:Option<(&BTreeSet<String>,&str)>,
    guard:&dyn Fn()->bool,
)->Result<LiteratureRestoreMap>{
    ensure!(packages.len()<=MAX_PROJECT_REFERENCES, "Too many embedded literature units");
    if let Some(snapshots)=expected{
        ensure!(snapshots.len()<=MAX_PROJECT_REFERENCES,"Too many expected literature units");
        let mut count=0usize;
        for (id,versions) in snapshots{
            ensure!(!versions.is_empty(),"Empty literature reference expectation");
            count=count.checked_add(versions.len()).context("Reference version count overflow")?;
            ensure!(count<=MAX_REFERENCE_VERSIONS,"Too many reference revisions");
            for version in versions{
                version.validate()?;
                ensure!(&version.unit_id==id,"Literature reference identity differs");
            }
        }
        ensure!(packages.keys().all(|id|snapshots.contains_key(id)),"Unexpected literature package");
    }
    check(guard)?;
    let mut prepared:Vec<(String,StrictLitRestore)>=Vec::with_capacity(packages.len());
    let mut total = 0u64;
    // All malicious archives, collisions and mismatched historical metadata
    // are detected before publishing any unit, even if the bad package is last.
    for (id,path) in packages{
        check(guard)?;
        let stage=library.prepare_strict_lit_restore(path,id,||check(guard))?;
        if let Some(versions)=expected.and_then(|m|m.get(id)){
            for version in versions{
                check(guard)?;
                let actual=LiteratureSnapshot::from_manifest(&stage.revision(version.revision)?)?;
                ensure!(&actual==version,"Literature package history disagrees with the research reference");
            }
        }
        if let Some((result_ids,project_id))=project{
            if result_ids.contains(id){
                let seal=crate::research_result::ResearchResultManifest::from_unit(stage.manifest())?;
                ensure!(seal.contents.project_id==project_id,"Sealed research result belongs to a different research project");
            }
        }
        total=total.checked_add(stage.expanded_bytes()?).context("Literature restore size overflow")?;
        ensure!(total<=MAX_RESTORE_EXPANDED_BYTES,"Embedded literature expanded size exceeds restore budget");
        prepared.push((id.clone(),stage));
    }
    check(guard)?;
    // Each unit publishes through the authoritative Core writer (exclusive
    // lifetime lock, no-replace rename, directory sync, SQLite projection).
    // The outer archive must publish research metadata ONLY after this returns
    // Ok. A power loss / I/O failure / revocation here may leave only fully
    // published units; subsequent identical import resumes by exact reuse.
    // Never compensate by deleting imported literature or historic evidence.
    let mut mapping=BTreeMap::new();
    for (origin,stage) in prepared{
        check(guard).with_context(||format!("Research was not published; {} verified literature units already committed; retry safely",mapping.len()))?;
        let local=library.commit_strict_lit_restore(stage,&||check(guard)).with_context(||
            format!("Research was not published; {} prior literature units committed; recover or retry exact units",mapping.len()))?;
        ensure!(origin==local,"Native literature restore identity differs");
        mapping.insert(origin,local);
    }
    Ok(mapping)
}

/// Display/resolve a historical research reference through an actual restore
/// mapping. No guessing from matching title/DOI alone, and no transcript edit.
/// If a local unit was removed later, a retained snapshot is still useful for
/// deliberate user-reviewed searching/replacement.
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum ReferenceResolution {
    Restored { local_id:String, revision:u64 },
    Unresolved(LiteratureSnapshot),
}
pub fn resolve_reference(
    library:&Library,
    snapshot:&LiteratureSnapshot,
    mapping:&LiteratureRestoreMap,
)->Result<ReferenceResolution>{
    snapshot.validate()?;
    // Current archive schema preserves UUID; even a caller-supplied different
    // local ID cannot assert compatibility with historical attachment IDs.
    let Some(local)=mapping.get(&snapshot.unit_id).filter(|id|*id==&snapshot.unit_id) else{
        return Ok(ReferenceResolution::Unresolved(snapshot.clone()));
    };
    if library.verify_unit(local).is_ok() && library.load(local).is_ok_and(|m|!m.deleted) {
        if let Ok(manifest)=library.load_revision(local,snapshot.revision) {
            if LiteratureSnapshot::from_manifest(&manifest).is_ok_and(|s|&s==snapshot){
                return Ok(ReferenceResolution::Restored{local_id:local.clone(),revision:snapshot.revision});
            }
        }
    }
    Ok(ReferenceResolution::Unresolved(snapshot.clone()))
}

#[cfg(test)]
mod tests;
