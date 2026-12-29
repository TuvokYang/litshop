use anyhow::Result;
use litshop_core::Library;
use std::fs;
use tempfile::tempdir;

#[test]
fn exports_cannot_write_into_any_authoritative_unit_or_symlink_alias() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("library"))?;
    let a = l.create("source")?;
    let b = l.create("other")?;
    let unit = l.unit_path(&a)?;
    let other = l.unit_path(&b)?;
    let pdf = t.path().join("source.pdf");
    fs::write(&pdf, b"%PDF-1.7\nsynthetic source")?;
    l.add_attachment(&a, &pdf)?;
    let aid = l.load(&a)?.attachments[0].id.clone();
    let forbidden_display = other.join("nonexistent").join("display");
    assert!(l
        .open_readonly_attachment(&a, &aid, &forbidden_display)
        .is_err());
    assert!(!other.join("nonexistent").exists());
    let safe_display = l.open_readonly_attachment(&a, &aid, &t.path().join("safe-display"))?;
    assert_eq!(fs::read(&safe_display)?, fs::read(&pdf)?);
    assert!(fs::metadata(&safe_display)?.permissions().readonly());
    let before = l.unit_pack_inventory(&a, true)?;
    let before_other = l.unit_pack_inventory(&b, true)?;
    for parent in [&unit, &other, &l.root().join("units")] {
        assert!(l.export_lit(&a, &parent.join("forbidden.lit")).is_err());
        assert!(l
            .export_unit_directory(&a, &parent.join("forbidden-v1"))
            .is_err());
        assert!(l
            .export_unit_pack_directory(&a, &parent.join("forbidden-v2"))
            .is_err());
        assert!(!parent.join("forbidden.lit").exists());
    }
    #[cfg(unix)]
    {
        let alias = t.path().join("alias");
        std::os::unix::fs::symlink(&other, &alias)?;
        assert!(l.export_lit(&a, &alias.join("forbidden.lit")).is_err());
        assert!(l
            .export_unit_pack_directory(&a, &alias.join("forbidden-pack"))
            .is_err());
        let dangling = t.path().join("dangling.lit");
        std::os::unix::fs::symlink(t.path().join("not-present"), &dangling)?;
        assert!(l.export_lit(&a, &dangling).is_err());
        assert!(fs::symlink_metadata(&dangling)?.file_type().is_symlink());
    }
    let out = t.path().join("allowed.lit");
    l.export_lit(&a, &out)?;
    assert!(out.is_file());
    assert_eq!(l.unit_pack_inventory(&a, true)?, before);
    assert_eq!(l.unit_pack_inventory(&b, true)?, before_other);
    l.verify_unit(&a)?;
    l.verify_unit(&b)?;
    Ok(())
}

#[test]
fn read_only_pdf_versions_are_exact_unique_non_capture_copies()->Result<()> {
    let t=tempdir()?;
    let mut lib=Library::open(t.path().join("library"))?;
    let id=lib.create("PDF viewer")?;
    let original=t.path().join("original.pdf");
    let display=t.path().join("display.pdf");
    fs::write(&original,b"%PDF-1.7\noriginal fixture")?;
    fs::write(&display,b"%PDF-1.7\nseparate display fixture")?;
    lib.add_attachment(&id,&original)?;
    let a=lib.load(&id)?.attachments[0].clone();
    lib.add_delta(&id,&a.id,&display)?;
    let executable=t.path().join("not-a-pdf.cmd");
    fs::write(&executable,b"not a PDF")?;
    lib.add_delta(&id,&a.id,&executable)?;
    let before=lib.load(&id)?;
    let d=&before.deltas[0];
    let unsafe_name=&before.deltas[1];
    let folder=lib.root().join("exports").join("viewer-copies");
    let first=lib.open_readonly_pdf_version(&id,&a.id,a.version,None,&a.sha256,a.size,&folder)?;
    let second=lib.open_readonly_pdf_version(&id,&a.id,a.version,None,&a.sha256,a.size,&folder)?;
    let delta=lib.open_readonly_pdf_version(&id,&a.id,a.version,Some(&d.id),&d.sha256,d.size,&folder)?;
    assert_ne!(first,second);
    assert_ne!(first,delta);
    assert!(first.starts_with(&folder.canonicalize()?));
    assert_eq!(fs::read(&first)?,fs::read(&original)?);
    assert_eq!(fs::read(&delta)?,fs::read(&display)?);
    for path in [&first,&second,&delta]{assert!(fs::metadata(path)?.permissions().readonly());}
    assert!(lib.open_readonly_pdf_version(&id,&a.id,a.version+1,None,&a.sha256,a.size,&folder).is_err());
    assert!(lib.open_readonly_pdf_version(&id,&a.id,a.version,Some(&d.id),&a.sha256,a.size,&folder).is_err());
    assert!(lib.open_readonly_pdf_version(&id,&a.id,a.version,Some(&unsafe_name.id),&unsafe_name.sha256,unsafe_name.size,&folder).is_err());
    assert!(lib.open_readonly_pdf_version(&id,&a.id,a.version,None,&a.sha256,a.size,&lib.unit_path(&id)?.join("forbidden")).is_err());
    // Even viewers that ignore permissions can only alter independent copies.
    #[allow(clippy::permissions_set_readonly_false)]
    {let mut permissions=fs::metadata(&first)?.permissions();permissions.set_readonly(false);fs::set_permissions(&first,permissions)?;}
    fs::write(&first,b"external copy changed")?;
    assert_eq!(lib.load(&id)?,before);
    lib.verify_unit(&id)?;
    assert_eq!(fs::read(lib.verified_attachment_path(&id,&a.id)?)?,fs::read(&original)?);
    assert_eq!(fs::read(lib.verified_delta_path(&id,&d.id)?)?,fs::read(&display)?);
    assert!(!lib.root().join("ExternalEdits").exists());
    Ok(())
}
