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
