use anyhow::Result;
use litshop_core::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn collection_tree_membership_saved_searches_and_tombstones() -> Result<()> {
    let t = tempdir()?;
    let mut lib = Library::open(t.path().join("library"))?;
    assert_eq!(lib.organization()?.revision, 0);
    let root = lib.create_collection(0, "研究", None)?;
    let child = lib.create_collection(1, "Papers", Some(&root))?;
    assert!(lib.create_collection(2, "papers", Some(&root)).is_err());
    assert!(lib.rename_collection(1, &child, "Stale").is_err());
    assert!(lib.move_collection(2, &root, Some(&child)).is_err());
    assert!(lib.delete_collection(2, &root).is_err());
    assert_eq!(lib.organization()?.revision, 2);
    let unit = lib.create_with_metadata(
        "Sample",
        Metadata {
            collections: vec!["Legacy/Imported".into()],
            ..Default::default()
        },
    )?;
    let rev = lib.load(&unit)?.revision;
    lib.set_collection_membership(&unit, rev, &child, true)?;
    assert!(lib
        .set_collection_membership(&unit, rev, &child, false)
        .is_err());
    assert_eq!(lib.collection_members(&child)?.len(), 1);
    let other = lib.create("Other")?;
    let r = lib.load(&other)?.revision;
    lib.set_collection_membership(&other, r, &child, true)?;
    let page = lib.collection_members_page(&child, None, 1)?;
    assert_eq!(page.items[0].id, other);
    let page = lib.collection_members_page(&child, page.next.as_ref(), 1)?;
    assert_eq!(page.items[0].id, unit);
    assert!(page.next.is_none());
    let r = lib.load(&other)?.revision;
    lib.set_collection_membership(&other, r, &child, false)?;
    let unit_rev = lib.load(&unit)?.revision;
    lib.rename_collection(2, &child, "Reading")?;
    lib.move_collection(3, &child, None)?;
    assert_eq!(lib.collection_path(&child)?, "Reading");
    assert_eq!(
        lib.load(&unit)?.revision,
        unit_rev,
        "organization edits never rewrite units"
    );
    assert_eq!(lib.collection_members(&child)?.len(), 1);
    let key = collection_membership_key(&child)?;
    assert_eq!(collection_id_from_membership(&key), Some(child.as_str()));
    assert!(lib
        .create_saved_search(
            4,
            "Too long",
            SearchQuery {
                text: "word ".repeat(33),
                ..Default::default()
            }
        )
        .is_err());
    let search = lib.create_saved_search(
        4,
        "My reading",
        SearchQuery {
            text: "Sample".into(),
            collections: vec![key.clone()],
            ..Default::default()
        },
    )?;
    assert_eq!(lib.run_saved_search(&search)?.len(), 1);
    lib.delete_collection(5, &child)?;
    assert!(lib.collection_members(&child).is_err());
    assert!(lib.load(&unit)?.metadata.collections.contains(&key));
    lib.restore_collection(6, &child)?;
    assert_eq!(lib.collection_members(&child)?.len(), 1);
    lib.delete_saved_search(7, &search)?;
    assert!(lib.run_saved_search(&search).is_err());
    assert_eq!(lib.organization()?.revision, 8);
    assert!(lib
        .load(&unit)?
        .metadata
        .collections
        .contains(&"Legacy/Imported".into()));
    lib.restore_organization_revision(8, 5)?;
    assert_eq!(lib.organization()?.revision, 9);
    assert_eq!(lib.run_saved_search(&search)?.len(), 1);
    let archive = t.path().join("unit.lit");
    lib.export_lit(&unit, &archive)?;
    let mut independent = Library::open(t.path().join("independent"))?;
    assert_eq!(independent.import_lit(&archive)?, unit);
    assert!(independent.load(&unit)?.metadata.collections.contains(&key));
    assert_eq!(independent.organization()?.revision, 0);
    assert_eq!(
        collection_path_hint(&independent.load(&unit)?.metadata, &child),
        Some("研究/Papers")
    );
    let r = independent.load(&unit)?.revision;
    independent.set_collection_membership(&unit, r, &child, false)?;
    assert!(collection_path_hint(&independent.load(&unit)?.metadata, &child).is_none());
    Ok(())
}

#[test]
fn synchronized_content_digest_is_independent_of_local_revision_and_rejects_bad_snapshot(
) -> Result<()> {
    let t = tempdir()?;
    let mut a = Library::open(t.path().join("a"))?;
    let mut b = Library::open(t.path().join("b"))?;
    let c = a.create_collection(0, "Empty", None)?;
    a.rename_collection(1, &c, "Renamed")?;
    b.apply_organization_snapshot(
        &OrganizationSnapshot::default(),
        &a.organization_snapshot()?,
    )?;
    assert_eq!(a.organization()?.revision, 2);
    assert_eq!(b.organization()?.revision, 1);
    let state = a.organization_snapshot()?;
    assert_eq!(
        organization_content_digest(&state)?,
        organization_content_digest(&b.organization_snapshot()?)?
    );
    assert!(b
        .apply_organization_snapshot(&OrganizationSnapshot::default(), &state)
        .is_err());
    let mut bad = state.clone();
    bad.collections[0].parent_id = Some(c.clone());
    assert!(b.apply_organization_snapshot(&state, &bad).is_err());
    let mut bad = state.clone();
    bad.collections.push(bad.collections[0].clone());
    assert!(canonical_organization_snapshot(&bad).is_err());
    let mut deep = OrganizationSnapshot::default();
    let mut parent = None;
    for n in 0..129 {
        let id = uuid::Uuid::new_v4().to_string();
        deep.collections.push(CollectionDefinition {
            id: id.clone(),
            parent_id: parent,
            name: format!("Node {n}"),
            deleted: false,
        });
        parent = Some(id);
    }
    assert!(canonical_organization_snapshot(&deep).is_err());
    assert_eq!(b.organization()?.revision, 1);
    assert_eq!(b.organization_snapshot()?, state);
    Ok(())
}

#[test]
fn organization_backup_recovery_prefix_conflict_and_tamper() -> Result<()> {
    let t = tempdir()?;
    let path = t.path().join("a");
    let mut a = Library::open(&path)?;
    let c = a.create_collection(0, "Empty folder", None)?;
    let snapshot1 = t.path().join("snapshot1");
    let catalog = a.export_library_snapshot(&snapshot1)?;
    assert_eq!(catalog.format_version, 2);
    assert_eq!(catalog.organization.len(), 1);
    // Interrupted unpublished state is not a committed revision.
    let stage = path.join("organization/revisions/.staging-interrupted");
    fs::create_dir(&stage)?;
    fs::write(stage.join("state.json"), b"partial")?;
    a.rename_collection(1, &c, "Renamed")?;
    let snapshot2 = t.path().join("snapshot2");
    let catalog = a.export_library_snapshot(&snapshot2)?;
    assert_eq!(catalog.organization.len(), 2);
    assert_eq!(verify_library_snapshot(&snapshot2)?, catalog);
    let bpath = t.path().join("b");
    assert!(Library::restore_snapshot_new(&snapshot1, &bpath)?.organization_restored);
    let mut b = Library::open(&bpath)?;
    assert!(b.restore_snapshot_into(&snapshot2)?.organization_restored);
    assert_eq!(b.organization()?, a.organization()?);
    assert!(!b.restore_snapshot_into(&snapshot1)?.organization_restored);
    b.rename_collection(2, &c, "B changed")?;
    a.rename_collection(2, &c, "A changed")?;
    let snapshot3 = t.path().join("snapshot3");
    a.export_library_snapshot(&snapshot3)?;
    let conflict = b.restore_snapshot_into(&snapshot3)?;
    assert!(conflict.organization_conflict.is_some());
    assert_eq!(b.collection_path(&c)?, "B changed");
    let file = snapshot3.join(&catalog.organization[0].relative_path);
    fs::write(file, b"corrupt")?;
    assert!(verify_library_snapshot(&snapshot3).is_err());
    assert!(Library::restore_snapshot_new(&snapshot3, &t.path().join("bad")).is_err());
    assert!(!t.path().join("bad").exists());
    // Local source tamper fails closed and does not silently recreate empty definitions.
    fs::write(
        path.join("organization/revisions/00000000000000000001/state.json"),
        b"corrupt",
    )?;
    assert!(a.organization().is_err());
    assert!(a.create_collection(3, "No overwrite", None).is_err());
    Ok(())
}

#[test]
fn legacy_snapshot_and_half_created_empty_journal_are_compatible() -> Result<()> {
    let t = tempdir()?;
    let path = t.path().join("fresh");
    let mut l = Library::open(&path)?;
    fs::create_dir(path.join("organization"))?;
    assert_eq!(l.organization()?.revision, 0);
    l.create_collection(0, "First", None)?;
    assert_eq!(l.organization()?.revision, 1);
    let legacy = t.path().join("legacy");
    fs::create_dir(&legacy)?;
    fs::create_dir(legacy.join("units"))?;
    fs::write(
        legacy.join("catalog.json"),
        serde_json::to_vec(&serde_json::json!({
            "format":"LIT-LIBRARY-SNAPSHOT","format_version":1,
            "snapshot_id":uuid::Uuid::new_v4().to_string(),"created_unix_seconds":0,"units":[]
        }))?,
    )?;
    assert_eq!(verify_library_snapshot(&legacy)?.format_version, 1);
    let restored = t.path().join("restored");
    Library::restore_snapshot_new(&legacy, &restored)?;
    assert_eq!(Library::open(&restored)?.organization()?.revision, 0);
    Ok(())
}
