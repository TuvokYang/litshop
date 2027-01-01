use anyhow::Result;
use litshop_core::{AnnotationInput, Library, LibraryReader, Metadata};
use std::{fs, io::Write};
use tempfile::tempdir;
use zip::{write::SimpleFileOptions, ZipWriter};

#[test]
fn unit_lifecycle_independent_restore_and_projection() -> Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("library");
    let mut lib = Library::open(&root)?;
    let id = lib.create("自包含 literature")?;
    lib.set_metadata(
        &id,
        Metadata {
            creators: vec!["Lee".into()],
            doi: Some("10.1234/example".into()),
            tags: vec!["research".into()],
            ..Default::default()
        },
    )?;

    let source = temp.path().join("original.pdf");
    let original = b"%PDF-1.7\noriginal bytes\n";
    fs::write(&source, original)?;
    lib.add_attachment(&id, &source)?;
    let a = lib.load(&id)?.attachments[0].clone();
    lib.add_note(&id, "original note")?;
    let note_id = lib.load(&id)?.notes[0].id.clone();
    lib.update_note(&id, &note_id, "modified searchable note")?;
    lib.add_annotation(
        &id,
        AnnotationInput {
            attachment_id: a.id.clone(),
            kind: "highlight".into(),
            text: "independent annotation".into(),
            comment: "a comment".into(),
            page: Some(1),
            timestamp_ms: None,
            anchor: serde_json::json!({"x":20.0,"y":30.0}),
            color: Some("#ffaa00".into()),
        },
    )?;
    let delta = temp.path().join("changed.pdf");
    fs::write(&delta, b"%PDF-1.7\nmodified display\n")?;
    lib.add_delta(&id, &a.id, &delta)?;
    assert_eq!(
        fs::read(root.join("units").join(&id).join(&a.relative_path))?,
        original
    );
    let snapshot = temp.path().join("snapshot");
    fs::create_dir_all(snapshot.join("assets"))?;
    fs::write(
        snapshot.join("index.html"),
        b"<p>Offline indexed HTML evidence</p><img src=\"assets/image.png\">",
    )?;
    fs::write(snapshot.join("assets/image.png"), b"example offline asset")?;
    lib.add_snapshot(&id, &snapshot)?;
    lib.verify_unit(&id)?;

    let reader = LibraryReader::open(&root)?;
    assert_eq!(reader.search("independent annotation")?[0].id, id);
    assert_eq!(lib.search("10.1234/example")?[0].id, id);
    assert_eq!(lib.search("Offline indexed HTML evidence")?[0].id, id);
    assert!(
        Library::open(&root).is_err(),
        "second writer must not be admitted"
    );
    let display = lib.open_readonly_attachment(&id, &a.id, &temp.path().join("display"))?;
    assert_eq!(fs::read(&display)?, original);
    assert!(fs::metadata(&display)?.permissions().readonly());
    #[cfg(windows)]
    {
        let mut p = fs::metadata(&display)?.permissions();
        p.set_readonly(false);
        fs::set_permissions(&display, p)?;
    }

    let archive = temp.path().join("paper.lit");
    lib.export_lit(&id, &archive)?;
    {
        let mut zip = zip::ZipArchive::new(fs::File::open(&archive)?)?;
        assert_eq!(
            zip.by_name("unit.meta")?.compression(),
            zip::CompressionMethod::Stored
        );
        assert!(zip.by_name("unit.head").is_ok());
        assert!(zip.by_name("unit.json").is_err());
        assert_eq!(
            zip.by_name(&a.relative_path)?.compression(),
            zip::CompressionMethod::Stored
        );
    }
    let old = lib.load(&id)?;
    let target = temp.path().join("recovered");
    let mut restored = Library::open(&target)?;
    assert_eq!(restored.import_lit(&archive)?, id);
    assert_eq!(restored.import_lit(&archive)?, id); // idempotent identical archive
    assert_eq!(restored.load(&id)?, old);
    restored.verify_unit(&id)?;
    drop(restored);
    fs::remove_file(target.join("library.sqlite"))?;
    let mut rebuilt = Library::open(&target)?;
    rebuilt.rebuild_index()?;
    assert_eq!(rebuilt.search("modified searchable")?[0].id, id);
    assert_eq!(rebuilt.load(&id)?, old);
    drop(rebuilt);

    // Copying this one directory to a foreign library recovers every revision directly.
    let direct = temp.path().join("direct");
    let mut direct_lib = Library::open(&direct)?;
    assert_eq!(direct_lib.recover_unit(&root.join("units").join(&id))?, id);
    direct_lib.verify_unit(&id)?;
    assert_eq!(direct_lib.load(&id)?, old);
    Ok(())
}

#[test]
fn corrupted_attachment_refuses_export_and_unknown_zip_is_rejected() -> Result<()> {
    let temp = tempdir()?;
    let mut lib = Library::open(temp.path().join("lib"))?;
    let id = lib.create("a document")?;
    let src = temp.path().join("source.pdf");
    fs::write(&src, b"source")?;
    lib.add_attachment(&id, &src)?;
    let a = lib.load(&id)?.attachments[0].clone();
    fs::write(
        lib.root().join("units").join(&id).join(a.relative_path),
        b"corruption",
    )?;
    assert!(lib.verify_unit(&id).is_err());
    assert!(lib.export_lit(&id, &temp.path().join("bad.lit")).is_err());
    assert!(!temp.path().join("bad.lit").exists());

    let zip = temp.path().join("arbitrary.lit");
    let mut writer = ZipWriter::new(fs::File::create(&zip)?);
    writer.start_file("random.txt", SimpleFileOptions::default())?;
    writer.write_all(b"unknown file")?;
    writer.finish()?;
    assert!(lib.import_lit(&zip).is_err());
    fs::write(temp.path().join("legacy.lit"), b"ITOLITLSlegacy")?;
    assert!(lib.import_lit(&temp.path().join("legacy.lit")).is_err());
    Ok(())
}

#[test]
fn malicious_zip_does_not_escape_staging() -> Result<()> {
    let temp = tempdir()?;
    let mut lib = Library::open(temp.path().join("lib"))?;
    let archive = temp.path().join("hostile.lit");
    let mut writer = ZipWriter::new(fs::File::create(&archive)?);
    writer.start_file("../../../outside.txt", SimpleFileOptions::default())?;
    writer.write_all(b"should not escape")?;
    writer.finish()?;
    assert!(lib.import_lit(&archive).is_err());
    assert!(!temp.path().join("outside.txt").exists());
    assert!(lib.list()?.is_empty());
    Ok(())
}

#[test]
fn soft_delete_and_restore_preserve_history() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("lib"))?;
    let id = l.create("Original")?;
    l.add_note(&id, "kept note")?;
    let backup = l.load(&id)?.revision;
    l.set_title(&id, "Updated")?;
    l.delete(&id)?;
    assert!(l.list()?.is_empty());
    assert!(l.load(&id)?.deleted);
    assert!(LibraryReader::open(l.root())?.list()?.is_empty());
    let tombstone = l.load(&id)?.revision;
    l.restore_revision(&id, backup)?;
    assert_eq!(l.load(&id)?.revision, tombstone + 1);
    assert_eq!(l.load(&id)?.title, "Original");
    assert!(l.load_revision(&id, tombstone)?.deleted);
    assert_eq!(l.search("kept note")?.len(), 1);
    l.verify_unit(&id)?;
    Ok(())
}

#[test]
fn verified_fast_forward_preserves_history_and_rejects_divergence() -> Result<()> {
    let t = tempdir()?;
    let mut src = Library::open(t.path().join("source"))?;
    let id = src.create("first")?;
    src.add_note(&id, "first note")?;
    let older = t.path().join("older.lit");
    src.export_lit(&id, &older)?;
    let mut dst = Library::open(t.path().join("dest"))?;
    let invalid = uuid::Uuid::new_v4().to_string();
    assert!(dst.import_lit_expected(&older, &invalid).is_err());
    assert!(dst.list()?.is_empty());
    assert_eq!(dst.import_lit_expected(&older, &id)?, id);
    let previous = dst.load(&id)?;
    let mut diverged = Library::open(t.path().join("diverged"))?;
    diverged.import_lit(&older)?;
    diverged.add_note(&id, "different branch")?;
    let divergent = t.path().join("divergent.lit");
    diverged.export_lit(&id, &divergent)?;
    src.set_title(&id, "new title")?;
    src.add_note(&id, "new source note")?;
    let latest = t.path().join("latest.lit");
    src.export_lit(&id, &latest)?;
    assert_eq!(dst.import_lit_expected(&latest, &id)?, id);
    assert_eq!(dst.load_revision(&id, previous.revision)?, previous);
    let newest = src.load(&id)?;
    assert_eq!(dst.load(&id)?, newest);
    assert!(dst.import_lit(&divergent).is_err());
    assert!(dst.import_lit(&older).is_err());
    assert_eq!(dst.load(&id)?, newest);
    dst.verify_unit(&id)?;
    Ok(())
}

#[test]
fn cancelled_package_import_does_not_publish_and_can_be_retried() -> Result<()> {
    let dir = tempdir()?;
    let mut source = Library::open(dir.path().join("source"))?;
    let id = source.create("cancellable import")?;
    let media = dir.path().join("fixture.pdf");
    fs::write(&media, vec![42u8; 170_000])?;
    source.add_attachment(&id, &media)?;
    let package = dir.path().join("copy.lit");
    source.export_lit(&id, &package)?;

    let mut baseline = Library::open(dir.path().join("baseline"))?;
    let mut checks = 0;
    baseline.import_lit_with_cancel(&package, || { checks += 1; Ok(()) })?;
    assert!(checks > 5);
    let target = dir.path().join("target");
    let mut dst = Library::open(&target)?;
    for stop in [1, checks / 2, checks] {
        let mut sequence = 0;
        let err = dst.import_lit_with_cancel(&package, || {
            sequence += 1;
            anyhow::ensure!(sequence != stop, "explicit cancellation");
            Ok(())
        }).unwrap_err();
        assert_eq!(err.to_string(), "explicit cancellation");
        assert!(dst.list_unit_ids()?.is_empty());
        assert_eq!(fs::read_dir(target.join("staging"))?.count(), 0);
    }
    assert_eq!(dst.import_lit(&package)?, id);
    dst.verify_unit(&id)?;
    Ok(())
}
