use super::*;

#[test]
fn exact_initial_projection_signature_and_payload_oracle() -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("lib");
    let mut lib = Library::open(&root)?;
    let id = lib.create_with_metadata(
        "量子 Σ Café İ",
        Metadata {
            creators: vec!["欧阳 明".into(), "İvan".into()],
            tags: vec!["CJK 研究".into()],
            collections: vec!["Legacy / Exact".into()],
            extra: BTreeMap::from([("hidden".into(), "private opaque value".into())]),
            ..Default::default()
        },
    )?;
    let (m, sha) = load_current_digest(&root, &id, None)?;
    let ordinary = prepare_projection(&root, &m, &sha, true)?;
    let optimized = prepare_initial_projection(&root, &id, Some(&sha), true)?.unwrap();
    assert_eq!(optimized.signature, ordinary.signature);
    assert_eq!(optimized.digest, ordinary.digest);
    assert_eq!(optimized.facets, ordinary.facets);
    assert_eq!(optimized.docs.len(), ordinary.docs.len());
    for (l, r) in optimized.docs.iter().zip(&ordinary.docs) {
        assert_eq!(l.doc.body, r.doc.body);
        assert_eq!(l.folded, r.folded);
        assert_eq!(l.anchor, r.anchor);
    }
    optimized.initial_guard.as_ref().unwrap().check()?;
    assert!(prepare_initial_projection(&root, &id, Some(&"0".repeat(64)), true).is_err());
    assert_eq!(optimized.initial_profile.units, 1);
    // Legitimate derived path change must invalidate the prepared guard,
    // even if the actual metadata-only authority has not changed.
    let derived = derived_unit_dir(&root, &id);
    fs::create_dir_all(&derived)?;
    assert!(optimized.initial_guard.as_ref().unwrap().check().is_err());
    fs::remove_dir(&derived)?;
    assert!(lib.search("量子")?.iter().any(|v| v.id == id));
    let unit = lib.unit_path(&id)?;
    let prepared = prepare_initial_projection(&root, &id, None, true)?.unwrap();
    lib.add_note(&id, "retained note anchor")?;
    assert!(prepared.initial_guard.as_ref().unwrap().check().is_err());
    let revision_before = lib.load(&id)?.revision;
    {
        let tx = lib.db.unchecked_transaction()?;
        let mut fts = FtsWriteBatch::default();
        assert!(write_projection_batched(&tx,prepared,false,&mut fts).is_err());
        tx.rollback()?;
    }
    assert_eq!(lib.load(&id)?.revision,revision_before);
    assert!(unit_pack::try_initial_metadata(&unit, &id)?.is_none());
    lib.delete(&id)?;
    assert!(unit_pack::try_initial_metadata(&unit, &id)?.is_none());
    lib.verify_unit(&id)?;
    lib.verify_index()?;
    Ok(())
}

#[test]
fn fresh_initial_proof_rejects_tamper_even_with_same_size_and_mtime_and_never_adopts_tail(
) -> Result<()> {
    let td = tempfile::tempdir()?;
    let root = td.path().join("lib");
    let mut lib = Library::open(&root)?;
    let id = lib.create("Initial proof fixture")?;
    let unit = lib.unit_path(&id)?;
    let guarded = prepare_initial_projection(&root, &id, None, true)?.unwrap();
    for rel in [unit_pack::UNIT_META_FILE, unit_pack::UNIT_HEAD_FILE] {
        let path = unit.join(rel);
        let bytes = fs::read(&path)?;
        let modified = fs::metadata(&path)?.modified()?;
        let mut damaged = bytes.clone();
        // Flip committed footer/checksum bytes, not an uncommitted tail.
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        fs::write(&path, &damaged)?;
        File::options()
            .write(true)
            .open(&path)?
            .set_times(fs::FileTimes::new().set_modified(modified))?;
        assert_eq!(fs::metadata(&path)?.len(), bytes.len() as u64);
        assert_eq!(fs::metadata(&path)?.modified()?, modified);
        assert!(unit_pack::try_initial_metadata(&unit, &id).is_err());
        fs::write(&path, &bytes)?;
    }
    let path = unit.join(unit_pack::UNIT_META_FILE);
    let bytes = fs::read(&path)?;
    let mut file = File::options().append(true).open(&path)?;
    file.write_all(b"uncommitted tail")?;
    file.sync_all()?;
    drop(file);
    assert!(guarded.initial_guard.as_ref().unwrap().check().is_err());
    assert!(unit_pack::try_initial_metadata(&unit, &id)?.is_none());
    fs::write(&path, &bytes)?;
    assert!(unit_pack::try_initial_metadata(&unit, &id)?.is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = td.path().join("outside.meta");
        fs::rename(&path, &outside)?;
        symlink(&outside, &path)?;
        assert!(unit_pack::try_initial_metadata(&unit, &id).is_err());
        fs::remove_file(&path)?;
        fs::rename(&outside, &path)?;
    }
    // Restore exact bytes, rebuild/reverify through native entrypoint.
    lib.rebuild_index()?;
    lib.verify_unit(&id)?;
    lib.verify_index()?;
    Ok(())
}
