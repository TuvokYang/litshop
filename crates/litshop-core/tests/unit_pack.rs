use anyhow::Result;
use litshop_core::*;
use std::{fs, io::Write, path::Path, time::Instant};
use tempfile::tempdir;
fn file_counts(path: &Path) -> Result<(usize, usize, u64)> {
    let mut total = (0, 0, 0);
    for e in fs::read_dir(path)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            let c = file_counts(&e.path())?;
            total.0 += c.0;
            total.1 += c.1;
            total.2 += c.2;
        } else {
            total.0 += 1;
            total.1 += usize::from(e.path().extension().is_some_and(|x| x == "json"));
            total.2 += e.metadata()?.len();
        }
    }
    Ok(total)
}
fn fixture(lib: &mut Library, root: &Path) -> Result<(String, String)> {
    let id = lib.create("Packed research")?;
    let pdf = root.join("original.pdf");
    fs::write(&pdf, b"%PDF-1.7\nimmutable test original\n")?;
    lib.add_attachment(&id, &pdf)?;
    let aid = lib.load(&id)?.attachments[0].id.clone();
    for n in 0..10 {
        lib.add_note(&id, &format!("recoverable note {n} unique pack text"))?;
    }
    for n in 0..10 {
        lib.add_annotation(
            &id,
            AnnotationInput {
                attachment_id: aid.clone(),
                kind: "highlight".into(),
                text: format!("recoverable annotation {n}"),
                comment: "review".into(),
                page: Some(1),
                timestamp_ms: None,
                anchor: serde_json::json!({"rect":[0.1,0.2,0.3,0.4]}),
                color: None,
            },
        )?;
    }
    Ok((id, aid))
}
#[test]
fn packed_native_footprint_history_lit_and_independent_recovery() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("source"))?;
    let (id, aid) = fixture(&mut l, t.path())?;
    assert!(l.is_unit_packed(&id)?);
    l.verify_unit(&id)?;
    let unit = l.unit_path(&id)?;
    let footprint = file_counts(&unit)?;
    assert_eq!(footprint.0, 3);
    assert_eq!(footprint.1, 0);
    let logical = t.path().join("logical");
    l.export_unit_directory(&id, &logical)?;
    let old_footprint = file_counts(&logical)?;
    assert_eq!(old_footprint.0, 44);
    assert_eq!(old_footprint.1, 33);
    println!("1+10+10 physical packed={footprint:?}, exact logical V1={old_footprint:?}");
    let initial = l.load(&id)?;
    assert_eq!(initial.revision, 22);
    let old = l.unit_inventory(&id, true)?;
    let started = Instant::now();
    let edits = 1000;
    for n in 0..edits {
        l.set_title(&id, &format!("Packed research revision {n}"))?;
    }
    let elapsed = started.elapsed();
    assert_eq!(l.load(&id)?.revision, 22 + edits);
    let after = file_counts(&unit)?;
    assert_eq!(after.0, 3);
    assert_eq!(after.1, 0);
    let started = Instant::now();
    l.verify_unit(&id)?;
    let verify = started.elapsed();
    println!("1000 actual edits elapsed={elapsed:?}; full verify={verify:?}; packed={after:?}");
    let final_manifest = l.load(&id)?;
    for rev in 1..=final_manifest.revision {
        assert_eq!(l.load_revision(&id, rev)?.revision, rev);
    }
    assert_eq!(l.load_revision(&id, 22)?, initial);
    let complete = l.unit_inventory(&id, true)?;
    println!("1000-edit exact logical inventory files={}, JSON={}, bytes={}; meta bytes={}, head bytes={}",
        complete.files.len(),complete.files.iter().filter(|f|f.relative_path.ends_with(".json")).count(),
        complete.files.iter().map(|f|f.size).sum::<u64>(),fs::metadata(unit.join(UNIT_META_FILE))?.len(),fs::metadata(unit.join(UNIT_HEAD_FILE))?.len());
    assert!(old.files.iter().all(|f| complete.files.contains(f)));
    let physical = l.unit_pack_inventory(&id, true)?;
    let archive = t.path().join("complete.lit");
    l.export_lit(&id, &archive)?;
    let mut restored = Library::open(t.path().join("restored"))?;
    restored.import_lit(&archive)?;
    assert_eq!(restored.unit_pack_inventory(&id, true)?, physical);
    assert_eq!(restored.unit_inventory(&id, true)?, complete);
    assert_eq!(restored.load(&id)?, final_manifest);
    assert_eq!(
        fs::read(restored.verified_attachment_path(&id, &aid)?)?,
        b"%PDF-1.7\nimmutable test original\n"
    );
    let packed = t.path().join("packed");
    l.export_unit_pack_directory(&id, &packed)?;
    let mut recovery = Library::open(t.path().join("recovery"))?;
    recovery.recover_unit_pack_expected(&packed, &id)?;
    assert_eq!(recovery.unit_inventory(&id, true)?, complete);
    assert_eq!(recovery.search("unique pack text")?[0].id, id);
    let r = recovery.root().to_path_buf();
    drop(recovery);
    fs::remove_file(r.join("library.sqlite"))?;
    let recovery = Library::open(&r)?;
    assert_eq!(recovery.search("recoverable annotation")?[0].id, id);
    recovery.verify_index()?;
    Ok(())
}
#[test]
fn packed_torn_tail_corrupt_committed_frame_and_receipt_are_distinct() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("lib"))?;
    let id = l.create("Safe");
    let id = id?;
    l.add_note(&id, "committed note")?;
    let m = l.load(&id)?;
    let unit = l.unit_path(&id)?;
    let meta = fs::read(unit.join(UNIT_META_FILE))?;
    let head = fs::read(unit.join(UNIT_HEAD_FILE))?;
    fs::OpenOptions::new()
        .append(true)
        .open(unit.join(UNIT_META_FILE))?
        .write_all(b"torn frame bytes")?;
    fs::OpenOptions::new()
        .append(true)
        .open(unit.join(UNIT_HEAD_FILE))?
        .write_all(b"partial")?;
    assert_eq!(l.load(&id)?, m);
    assert!(l.unit_pack_inventory(&id, true).is_err());
    let complete = t.path().join("clean-export");
    l.export_unit_pack_directory(&id, &complete)?;
    assert_eq!(fs::read(complete.join(UNIT_META_FILE))?, meta);
    assert_eq!(fs::read(complete.join(UNIT_HEAD_FILE))?, head);
    assert!(l.repair_unit_pack_tail(&id)?);
    assert_eq!(fs::read(unit.join(UNIT_META_FILE))?, meta);
    assert_eq!(fs::read(unit.join(UNIT_HEAD_FILE))?, head);
    // Missing byte in a committed frame is never treated as unpublished tail.
    fs::write(unit.join(UNIT_META_FILE), &meta[..meta.len() - 1])?;
    assert!(l.load(&id).is_err());
    assert!(l.verify_unit(&id).is_err());
    fs::write(unit.join(UNIT_META_FILE), &meta)?;
    let mut damaged = meta.clone();
    damaged[80] ^= 0x40;
    fs::write(unit.join(UNIT_META_FILE), damaged)?;
    assert!(l.load(&id).is_err());
    fs::write(unit.join(UNIT_META_FILE), &meta)?;
    let mut bad_receipt = head.clone();
    bad_receipt.extend_from_slice(&[0u8; 80]);
    fs::write(unit.join(UNIT_HEAD_FILE), bad_receipt)?;
    assert!(l.load(&id).is_err());
    fs::write(unit.join(UNIT_HEAD_FILE), head)?;
    assert_eq!(l.load(&id)?, m);
    l.verify_unit(&id)?;
    Ok(())
}
#[test]
fn packed_sparse_exact_prefix_and_legacy_copy_on_write_migration() -> Result<()> {
    let t = tempdir()?;
    let mut a = Library::open(t.path().join("a"))?;
    let (id, aid) = fixture(&mut a, t.path())?;
    let prior = t.path().join("prior");
    a.export_unit_pack_directory(&id, &prior)?;
    let mut b = Library::open(t.path().join("b"))?;
    b.recover_unit_pack_expected(&prior, &id)?;
    let media = b.verified_attachment_path(&id, &aid)?;
    let original = fs::metadata(&media)?;
    let old = a.unit_pack_inventory(&id, true)?;
    a.add_note(&id, "incremental only in metadata")?;
    let next = a.unit_pack_inventory(&id, true)?;
    let stage = t.path().join("sparse");
    fs::create_dir(&stage)?;
    for rel in [UNIT_META_FILE, UNIT_HEAD_FILE] {
        fs::copy(a.unit_path(&id)?.join(rel), stage.join(rel))?;
        let before = fs::read(prior.join(rel))?;
        assert!(fs::read(stage.join(rel))?.starts_with(&before));
    }
    assert!(next
        .files
        .iter()
        .filter(|f| f.relative_path.starts_with("attachments/"))
        .all(|f| old.files.contains(f)));
    assert_eq!(b.apply_unit_pack_changes(&id, &stage, &next.files)?, id);
    assert_eq!(b.unit_pack_inventory(&id, true)?, next);
    assert_eq!(b.load(&id)?, a.load(&id)?);
    assert_eq!(b.search("incremental only")?[0].id, id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&media)?.ino(), original.ino());
    }
    // Legacy logical directory stays readable; COW migration retains exact bytes.
    let legacy = t.path().join("legacy");
    a.export_unit_directory(&id, &legacy)?;
    let mut c = Library::open(t.path().join("c"))?;
    c.recover_unit(&legacy)?;
    assert!(!c.is_unit_packed(&id)?);
    let logical = c.unit_inventory(&id, true)?;
    let legacy_archive = t.path().join("legacy.lit");
    c.export_lit(&id, &legacy_archive)?;
    c.migrate_unit_to_pack(&id)?;
    assert!(c.is_unit_packed(&id)?);
    assert_eq!(c.unit_inventory(&id, true)?, logical);
    assert_eq!(
        c.unit_pack_inventory(&id, true)?,
        next,
        "deterministic packing preserves physical ancestry"
    );
    assert_eq!(
        fs::read_dir(c.root().join("recovery/packed-v1"))?.count(),
        1
    );
    let old_logical = t.path().join("old-logical");
    let old_copy = Library::open(t.path().join("old-copy"))?;
    drop(old_copy);
    // A V1 local device at the prior revision can adopt a newer exact packed
    // history without arbitrary divergence or semantic merge provenance.
    let mut e = Library::open(t.path().join("e"))?;
    e.recover_unit_pack_expected(&prior, &id)?;
    e.export_unit_directory(&id, &old_logical)?;
    let mut legacy_device = Library::open(t.path().join("legacy-device"))?;
    legacy_device.recover_unit(&old_logical)?;
    let full = t.path().join("full-remote");
    a.export_unit_pack_directory(&id, &full)?;
    legacy_device.adopt_merged_unit_pack(&id, &full, &next.files)?;
    assert_eq!(legacy_device.unit_pack_inventory(&id, true)?, next);
    assert_eq!(
        fs::read_dir(legacy_device.root().join("recovery/packed-v1"))?.count(),
        1
    );
    let backup = t.path().join("backup");
    let catalog = legacy_device.export_library_snapshot(&backup)?;
    assert_eq!(catalog.format_version, 3);
    assert_eq!(catalog.units[0].physical_file_count, Some(3));
    assert!(catalog.units[0].physical_inventory_sha256.is_some());
    let backup_restore = t.path().join("backup-restore");
    Library::restore_snapshot_new(&backup, &backup_restore)?;
    let backup_lib = Library::open(&backup_restore)?;
    assert_eq!(backup_lib.unit_pack_inventory(&id, true)?, next);
    let mut d = Library::open(t.path().join("d"))?;
    d.import_lit(&legacy_archive)?;
    assert_eq!(d.unit_inventory(&id, true)?, logical);
    assert!(!d.is_unit_packed(&id)?);
    Ok(())
}

#[test]
fn pdf_fractional_annotation_projects_verified_persisted_bytes() -> Result<()> {
    let t = tempdir()?;
    let mut lib = Library::open(t.path().join("library"))?;
    let id = lib.create("Fractional selection")?;
    let pdf = t.path().join("sample.pdf");
    fs::write(&pdf, b"%PDF-1.7\nfixture")?;
    lib.add_attachment(&id, &pdf)?;
    let attachment_id = lib.load(&id)?.attachments[0].id.clone();
    // Real PDF GUI fractional selection coordinates that caused the old
    // parsed-f64 equality check to reject an already durable publication.
    let anchor = serde_json::json!({"rects":[[0.10213333368301392_f64,0.5173428654670715_f64,0.20391902327537537_f64,0.020000001415610313_f64],
        [0.10213333368301392_f64,0.5391428470611572_f64,0.13214285671710968_f64,0.020000001415610313_f64]]});
    let expected: serde_json::Value = serde_json::from_slice(&serde_json::to_vec(&anchor)?)?;
    lib.add_annotation(
        &id,
        AnnotationInput {
            attachment_id,
            kind: "highlight".into(),
            text: "fractional geometry needle".into(),
            comment: "selection".into(),
            page: Some(2),
            timestamp_ms: None,
            anchor,
            color: None,
        },
    )?;
    let stored = lib.load(&id)?;
    assert_eq!(stored.annotations[0].anchor, expected);
    assert_eq!(lib.search("fractional geometry needle")?[0].id, id);
    lib.verify_unit(&id)?;
    lib.verify_index()?;
    Ok(())
}
