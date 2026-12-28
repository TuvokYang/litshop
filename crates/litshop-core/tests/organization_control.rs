//! Independent organization control format; real native journals, backup and recovery.
use anyhow::Result;
use litshop_core::{
    inspect_organization_control, preview_organization_merge,
    preview_organization_merge_with_choices, Library, OrganizationMergeChoice,
    OrganizationSnapshot, SearchQuery,
};
use std::{collections::BTreeMap, fs};

#[test]
fn control_pack_is_append_only_and_recovers_exact_native_history() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = Library::open(tmp.path().join("a"))?;
    let folder = a.create_collection(0, "Empty A", None)?;
    let base = a.organization_snapshot()?;
    let first_dir = tmp.path().join("first");
    fs::create_dir(&first_dir)?;
    let first = first_dir.join("organization.control");
    let f = a.export_organization_control(&base, None, None, &first)?;
    assert_eq!(f.commits, 1);
    assert_eq!(f.current_revision, 1);
    let mut b = Library::open(tmp.path().join("b"))?;
    b.restore_organization_control(&first)?;
    assert_eq!(b.organization_snapshot()?, base);
    a.rename_collection(1, &folder, "A name")?;
    let remote = a.organization_snapshot()?;
    let second_dir = tmp.path().join("second");
    fs::create_dir(&second_dir)?;
    let second = second_dir.join("organization.control");
    let s = a.export_organization_control(&remote, None, Some(&first), &second)?;
    assert_eq!(s.commits, 2);
    assert!(fs::read(&second)?.starts_with(&fs::read(&first)?));
    b.rename_collection(1, &folder, "B name")?;
    b.create_saved_search(
        2,
        "Saved search",
        SearchQuery {
            text: "evidence".into(),
            ..Default::default()
        },
    )?;
    let local = b.organization_snapshot()?;
    let init = preview_organization_merge(Some(&base), &local, &remote)?;
    let choices = BTreeMap::from([(
        init.unresolved()[0].id.clone(),
        OrganizationMergeChoice::Local,
    )]);
    let reviewed = preview_organization_merge_with_choices(Some(&base), &local, &remote, &choices)?;
    let target = reviewed.candidate.clone().unwrap();
    let third_dir = tmp.path().join("third");
    fs::create_dir(&third_dir)?;
    let third = third_dir.join("organization.control");
    let merged = b.export_organization_control(
        &target,
        Some(litshop_core::OrganizationControlMergeRequest {
            preview: &reviewed,
            base: Some(&base),
            local: &local,
            remote: &remote,
            choices: &choices,
        }),
        Some(&second),
        &third,
    )?;
    assert_eq!(
        b.organization_snapshot()?,
        local,
        "stage must not mutate local journal"
    );
    assert!(fs::read(&third)?.starts_with(&fs::read(&second)?));
    assert_eq!(merged.commits, 3);
    assert_eq!(merged.current, target);
    assert_eq!(merged.retained_records, 5); // shared base, A, B and B search, merge
    let mut fresh = Library::open(tmp.path().join("fresh"))?;
    fresh.restore_organization_control(&third)?;
    assert_eq!(fresh.organization_snapshot()?, target);
    assert_eq!(fresh.organization_history()?.len(), 4);
    assert_eq!(fresh.organization_merge_history()?[0].remote, remote);
    let backup = tmp.path().join("backup");
    let cat = fresh.export_library_snapshot(&backup)?;
    assert_eq!(cat.format_version, 3);
    assert_eq!(cat.organization_control.len(), 1);
    let restored = tmp.path().join("restored");
    Library::restore_snapshot_new(&backup, &restored)?;
    let restored = Library::open(&restored)?;
    assert_eq!(restored.organization_snapshot()?, target);
    let retained = restored
        .root()
        .join(&cat.organization_control[0].relative_path);
    assert_eq!(inspect_organization_control(&retained)?, merged);
    // A branch-distinct device must not silently overwrite its organization.
    assert!(a.restore_organization_control(&third).is_err());
    assert_eq!(a.organization_snapshot()?, remote);
    Ok(())
}

#[test]
fn truncated_or_corrupt_control_pack_leaves_fresh_library_empty() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut a = Library::open(tmp.path().join("a"))?;
    let dir = tmp.path().join("export");
    fs::create_dir(&dir)?;
    let empty = dir.join("organization.control");
    let p = a.export_organization_control(&OrganizationSnapshot::default(), None, None, &empty)?;
    assert_eq!(p.commits, 1);
    assert_eq!(p.current_revision, 0);
    a.create_collection(0, "Metadata only", None)?;
    let dest = tmp.path().join("export2");
    fs::create_dir(&dest)?;
    let control = dest.join("organization.control");
    a.export_organization_control(&a.organization_snapshot()?, None, Some(&empty), &control)?;
    let mut bytes = fs::read(&control)?;
    let corrupt = tmp.path().join("corrupt.pack");
    bytes.pop();
    fs::write(&corrupt, &bytes)?;
    let mut fresh = Library::open(tmp.path().join("fresh"))?;
    assert!(fresh.restore_organization_control(&corrupt).is_err());
    assert_eq!(fresh.organization()?.revision, 0);
    let mut bytes = fs::read(&control)?;
    let i = bytes.len() - 40;
    bytes[i] ^= 1;
    fs::write(&corrupt, &bytes)?;
    assert!(fresh.restore_organization_control(&corrupt).is_err());
    assert_eq!(fresh.organization()?.revision, 0);
    assert!(!fresh.root().join("organization-control").exists());
    Ok(())
}
