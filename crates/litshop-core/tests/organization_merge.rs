use anyhow::Result;
use litshop_core::*;
use std::{collections::BTreeMap, fs};
use tempfile::tempdir;

fn collection(name: &str, parent: Option<&str>) -> CollectionDefinition {
    CollectionDefinition {
        id: uuid::Uuid::new_v4().to_string(),
        parent_id: parent.map(str::to_owned),
        name: name.into(),
        deleted: false,
    }
}
fn search(name: &str, text: &str) -> SavedSearchDefinition {
    SavedSearchDefinition {
        id: uuid::Uuid::new_v4().to_string(),
        name: name.into(),
        query: SearchQuery {
            text: text.into(),
            ..Default::default()
        },
        deleted: false,
    }
}
fn snapshot(
    collections: Vec<CollectionDefinition>,
    saved_searches: Vec<SavedSearchDefinition>,
) -> OrganizationSnapshot {
    OrganizationSnapshot {
        collections,
        saved_searches,
        ..Default::default()
    }
}
fn no_choices() -> BTreeMap<String, OrganizationMergeChoice> {
    BTreeMap::new()
}
fn find<'a>(s: &'a OrganizationSnapshot, id: &str) -> &'a CollectionDefinition {
    s.collections.iter().find(|d| d.id == id).unwrap()
}
fn path(id: &str, field: &str) -> String {
    if field.is_empty() {
        format!("definitions/{id}")
    } else {
        format!("definitions/{id}/{field}")
    }
}
#[test]
fn disjoint_same_definition_fields_and_independent_additions_merge() -> Result<()> {
    let a = collection("Alpha", None);
    let parent = collection("Parent", None);
    let s = search("Search", "old");
    let base = snapshot(vec![a.clone(), parent.clone()], vec![s.clone()]);
    let mut local = base.clone();
    let mut remote = base.clone();
    local.collections[0].name = "Renamed".into();
    remote.collections[0].parent_id = Some(parent.id.clone());
    local.saved_searches[0].name = "New search name".into();
    remote.saved_searches[0].query.text = "new query".into();
    let x = collection("Local addition", None);
    let y = collection("Remote addition", None);
    local.collections.push(x.clone());
    remote.collections.push(y.clone());
    let preview = preview_organization_merge(Some(&base), &local, &remote)?;
    assert!(preview.conflicts.is_empty());
    let merged = resolve_organization_merge(&preview, Some(&base), &local, &remote, &no_choices())?;
    assert_eq!(find(&merged, &a.id).name, "Renamed");
    assert_eq!(find(&merged, &a.id).parent_id, Some(parent.id));
    assert_eq!(find(&merged, &x.id), &x);
    assert_eq!(find(&merged, &y.id), &y);
    assert_eq!(merged.saved_searches[0].name, "New search name");
    assert_eq!(merged.saved_searches[0].query.text, "new query");
    // Canonical input ordering has no effect on plan identity.
    local.collections.reverse();
    remote.collections.reverse();
    assert_eq!(
        preview,
        preview_organization_merge(Some(&base), &local, &remote)?
    );
    Ok(())
}

#[test]
fn competing_rename_query_deletion_and_unavailable_base_require_choices() -> Result<()> {
    let a = collection("Alpha", None);
    let s = search("Search", "original");
    let base = snapshot(vec![a.clone()], vec![s.clone()]);
    let mut l = base.clone();
    let mut r = base.clone();
    l.collections[0].name = "Local".into();
    r.collections[0].name = "Remote".into();
    l.saved_searches[0].query.text = "local".into();
    r.saved_searches[0].query.text = "remote".into();
    let p = preview_organization_merge(Some(&base), &l, &r)?;
    assert_eq!(p.unresolved().len(), 2);
    assert!(p
        .conflicts
        .iter()
        .all(|c| c.kind == OrganizationConflictKind::Field));
    let mut choices = BTreeMap::from([
        (path(&a.id, "name"), OrganizationMergeChoice::Local),
        (path(&s.id, "query"), OrganizationMergeChoice::Remote),
    ]);
    let target = resolve_organization_merge(&p, Some(&base), &l, &r, &choices)?;
    assert_eq!(target.collections[0].name, "Local");
    assert_eq!(target.saved_searches[0].query.text, "remote");
    assert!(resolve_organization_merge(&p, Some(&base), &l, &r, &no_choices()).is_err());
    choices.insert("forged".into(), OrganizationMergeChoice::Local);
    assert!(resolve_organization_merge(&p, Some(&base), &l, &r, &choices).is_err());
    let mut forged = p.clone();
    forged.plan_id = "tampered".into();
    assert!(resolve_organization_merge(&forged, Some(&base), &l, &r, &no_choices()).is_err());
    let mut stale = r.clone();
    stale.collections[0].name = "Changed again".into();
    assert!(resolve_organization_merge(&p, Some(&base), &l, &stale, &no_choices()).is_err());
    // Deletion/restoration are whole-definition conflicts when overlapping edit.
    l.collections[0].deleted = true;
    let p = preview_organization_merge(Some(&base), &l, &r)?;
    let c = p
        .conflicts
        .iter()
        .find(|c| c.id == path(&a.id, ""))
        .unwrap();
    assert_eq!(c.kind, OrganizationConflictKind::DeleteVsEdit);
    let choices = BTreeMap::from([
        (c.id.clone(), OrganizationMergeChoice::Remote),
        (path(&s.id, "query"), OrganizationMergeChoice::Base),
    ]);
    let result = resolve_organization_merge(&p, Some(&base), &l, &r, &choices)?;
    assert!(!result.collections[0].deleted);
    assert_eq!(result.saved_searches[0], s);
    // Physical absence of a previously defined ID is not silently treated as deletion.
    let empty = snapshot(vec![], vec![s.clone()]);
    let p = preview_organization_merge(Some(&base), &empty, &base)?;
    assert_eq!(p.conflicts[0].kind, OrganizationConflictKind::DeleteVsEdit);
    // No common base: even a remote-only definition requires explicit approval.
    let p = preview_organization_merge(None, &OrganizationSnapshot::default(), &base)?;
    assert!(p.candidate.is_none());
    assert_eq!(p.unresolved().len(), 2);
    assert!(p
        .conflicts
        .iter()
        .all(|c| c.kind == OrganizationConflictKind::MissingBase));
    let invalid = BTreeMap::from([(path(&a.id, ""), OrganizationMergeChoice::Base)]);
    assert!(preview_organization_merge_with_choices(
        None,
        &OrganizationSnapshot::default(),
        &base,
        &invalid
    )
    .is_err());
    let choices = p
        .conflicts
        .iter()
        .map(|c| (c.id.clone(), OrganizationMergeChoice::Remote))
        .collect();
    assert_eq!(
        resolve_organization_merge(&p, None, &OrganizationSnapshot::default(), &base, &choices)?,
        canonical_organization_snapshot(&base)?
    );
    assert!(preview_organization_merge(None, &base, &base)?
        .candidate
        .is_some());
    Ok(())
}

#[test]
fn structural_cycles_duplicate_names_and_deleted_parent_are_explicit() -> Result<()> {
    let a = collection("Alpha", None);
    let b = collection("Beta", None);
    let base = snapshot(vec![a.clone(), b.clone()], vec![]);
    let mut l = base.clone();
    let mut r = base.clone();
    l.collections[0].parent_id = Some(b.id.clone());
    r.collections[1].parent_id = Some(a.id.clone());
    let p = preview_organization_merge(Some(&base), &l, &r)?;
    assert!(p.candidate.is_none());
    assert_eq!(p.unresolved().len(), 2);
    assert!(p
        .conflicts
        .iter()
        .all(|c| c.kind == OrganizationConflictKind::Structure));
    // Keep remote's A (root), preserving remote's independent B move.
    let choices = BTreeMap::from([(path(&a.id, "structure"), OrganizationMergeChoice::Remote)]);
    let result = resolve_organization_merge(&p, Some(&base), &l, &r, &choices)?;
    assert_eq!(find(&result, &a.id).parent_id, None);
    assert_eq!(find(&result, &b.id).parent_id, Some(a.id.clone()));
    // Concurrent same-name additions have different stable IDs, not duplicates to merge.
    let lnew = collection("Shared", None);
    let rnew = collection("shared", None);
    let empty = OrganizationSnapshot::default();
    let l = snapshot(vec![lnew.clone()], vec![]);
    let r = snapshot(vec![rnew.clone()], vec![]);
    let p = preview_organization_merge(Some(&empty), &l, &r)?;
    assert_eq!(p.unresolved().len(), 2);
    let choices = BTreeMap::from([(path(&rnew.id, "structure"), OrganizationMergeChoice::Local)]);
    let result = resolve_organization_merge(&p, Some(&empty), &l, &r, &choices)?;
    assert_eq!(result.collections, vec![lnew]);
    // Tombstone on one device, child moved under it on the other.
    let mut l = base.clone();
    let mut r = base.clone();
    l.collections[0].deleted = true;
    r.collections[1].parent_id = Some(a.id.clone());
    let p = preview_organization_merge(Some(&base), &l, &r)?;
    assert!(p.candidate.is_none());
    let choices = BTreeMap::from([(path(&a.id, "structure"), OrganizationMergeChoice::Remote)]);
    let result = resolve_organization_merge(&p, Some(&base), &l, &r, &choices)?;
    assert!(!find(&result, &a.id).deleted);
    assert_eq!(find(&result, &b.id).parent_id, Some(a.id));
    Ok(())
}

#[test]
fn iterative_structural_conflict_after_field_choice_and_saved_search_collision() -> Result<()> {
    let a = collection("Alpha", None);
    let b = collection("Beta", None);
    let base = snapshot(vec![a.clone(), b.clone()], vec![]);
    let mut l = base.clone();
    let mut r = base.clone();
    l.collections[0].name = "Other".into();
    l.collections[1].name = "Collision".into();
    r.collections[0].name = "Collision".into();
    let p = preview_organization_merge(Some(&base), &l, &r)?;
    assert_eq!(p.unresolved().len(), 1);
    let mut choices = BTreeMap::from([(path(&a.id, "name"), OrganizationMergeChoice::Remote)]);
    let p2 = preview_organization_merge_with_choices(Some(&base), &l, &r, &choices)?;
    assert!(p2.candidate.is_none());
    assert_eq!(p2.unresolved().len(), 2);
    assert!(resolve_organization_merge(&p2, Some(&base), &l, &r, &choices).is_err());
    choices.insert(path(&b.id, "structure"), OrganizationMergeChoice::Remote);
    let p3 = preview_organization_merge_with_choices(Some(&base), &l, &r, &choices)?;
    let result = resolve_organization_merge(&p3, Some(&base), &l, &r, &choices)?;
    assert_eq!(find(&result, &a.id).name, "Collision");
    assert_eq!(find(&result, &b.id).name, "Beta");
    // Independently created saved search names can also conflict.
    let empty = OrganizationSnapshot::default();
    let s1 = search("Find", "local");
    let s2 = search("find", "remote");
    let l = snapshot(vec![], vec![s1.clone()]);
    let r = snapshot(vec![], vec![s2.clone()]);
    let p = preview_organization_merge(Some(&empty), &l, &r)?;
    assert_eq!(p.unresolved().len(), 2);
    let choices = BTreeMap::from([(path(&s1.id, "structure"), OrganizationMergeChoice::Remote)]);
    assert_eq!(
        resolve_organization_merge(&p, Some(&empty), &l, &r, &choices)?.saved_searches,
        vec![s2]
    );
    Ok(())
}

#[test]
fn merge_audit_retains_remote_backup_and_exact_idempotent_retry() -> Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("library");
    let mut lib = Library::open(&root)?;
    let a = lib.create_collection(0, "Alpha", None)?;
    let base = lib.organization_snapshot()?;
    lib.rename_collection(1, &a, "Local")?;
    let local = lib.organization_snapshot()?;
    let mut remote = base.clone();
    remote.collections[0].name = "Remote".into();
    let p = preview_organization_merge(Some(&base), &local, &remote)?;
    let choices = BTreeMap::from([(path(&a, "name"), OrganizationMergeChoice::Local)]);
    // Chosen target equals current local; still must record the remote evidence.
    lib.apply_organization_merge(2, &p, Some(&base), &local, &remote, &choices)?;
    assert_eq!(lib.organization()?.revision, 3);
    let audits = lib.organization_merge_history()?;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].remote, remote);
    assert_eq!(audits[0].base, Some(base.clone()));
    assert_eq!(audits[0].choices, choices);
    lib.apply_organization_merge(3, &p, Some(&base), &local, &remote, &choices)?;
    assert_eq!(lib.organization()?.revision, 3);
    assert!(lib
        .apply_organization_merge(2, &p, Some(&base), &local, &remote, &choices)
        .is_err());
    let backup = temp.path().join("backup");
    lib.export_library_snapshot(&backup)?;
    let restored = temp.path().join("restored");
    Library::restore_snapshot_new(&backup, &restored)?;
    assert_eq!(
        Library::open(&restored)?.organization_merge_history()?,
        audits
    );
    // Equal merged target from another action is not accepted as an already audited merge.
    let l = local.clone();
    let p = preview_organization_merge(Some(&base), &l, &remote)?;
    let choose_remote = BTreeMap::from([(path(&a, "name"), OrganizationMergeChoice::Remote)]);
    lib.apply_organization_snapshot(&l, &remote)?;
    assert!(lib
        .apply_organization_merge(4, &p, Some(&base), &l, &remote, &choose_remote)
        .is_err());
    // Tampering with retained remote evidence is detected by replay even before
    // a later record's ancestry digest is considered.
    let file = root.join("organization/revisions/00000000000000000003/state.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&file)?)?;
    json["merge_audit"]["remote"]["collections"][0]["name"] = "Tampered".into();
    fs::write(file, serde_json::to_vec(&json)?)?;
    assert!(lib.organization().is_err());
    assert!(lib.organization_merge_history().is_err());
    Ok(())
}
