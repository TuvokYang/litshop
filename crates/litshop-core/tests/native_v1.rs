use anyhow::Result;
use litshop_core::{
    inspect_unit_directory, AnnotationInput, FacetKind, Library, LibraryReader, Metadata,
    MetadataPatch, PageText, SearchKind, SearchQuery,
};
use std::{fs, path::Path};
use tempfile::tempdir;

fn query(text: &str) -> SearchQuery {
    SearchQuery {
        text: text.into(),
        ..Default::default()
    }
}
fn write_pdf(path: &Path) -> Result<()> {
    fs::write(path, b"%PDF-1.7\nfixture bytes for core indexing\n")?;
    Ok(())
}

#[test]
fn incremental_open_detects_commits_new_deleted_and_stale_manifest() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("lib");
    let mut l = Library::open(&root)?;
    let a = l.create("first")?;
    let b = l.create("second")?;
    l.add_note(&a, "history")?;
    drop(l);
    let mut l = Library::open(&root)?;
    assert!(l.last_index_refresh().fast_path);
    assert_eq!(l.last_index_refresh().scanned, 0);
    assert_eq!(l.last_index_refresh().reused, 2);
    assert_eq!(l.last_index_refresh().reindexed, 0);
    l.set_title(&a, "first updated")?;
    assert_eq!(l.refresh_projection(false)?.reused, 2);
    let unit = l.unit_path(&a)?;
    let candidate = t.path().join("crash-candidate");
    l.export_unit_pack_directory(&a, &candidate)?;
    let mut peer = Library::open(t.path().join("crash-peer"))?;
    peer.recover_unit_pack_expected(&candidate, &a)?;
    peer.set_title(&a, "committed before crash")?;
    let future = peer.load(&a)?;
    let peer_unit = peer.unit_path(&a)?;
    drop(l);
    // Simulate the durable dirty intent and complete packed publication,
    // interrupted before the matching SQLite generation commit.
    let db = rusqlite::Connection::open(root.join("library.sqlite"))?;
    db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    drop(db);
    for rel in ["unit.meta", "unit.head"] {
        fs::copy(peer_unit.join(rel), unit.join(rel))?;
    }
    let l = Library::open(&root)?;
    assert!(!l.last_index_refresh().fast_path);
    assert_eq!(l.last_index_refresh().reindexed, 1);
    assert_eq!(l.last_index_refresh().reused, 1);
    assert_eq!(l.search("committed before crash")?[0].id, a);
    let copy = t.path().join("out");
    l.export_unit_directory(&a, &copy)?;
    let info = inspect_unit_directory(&copy)?;
    assert_eq!(info.revision, future.revision);
    // A newly copied complete unit is indexed; missing physical unit drops only projection.
    drop(l);
    fs::rename(root.join("units").join(&b), t.path().join("outside-unit"))?;
    let l = Library::open(&root)?;
    assert!(!l.last_index_refresh().fast_path);
    assert_eq!(l.last_index_refresh().removed, 1);
    assert_eq!(l.list()?.len(), 1);
    drop(l);
    fs::rename(t.path().join("outside-unit"), root.join("units").join(&b))?;
    let mut l = Library::open(&root)?;
    assert_eq!(l.last_index_refresh().reindexed, 1);
    // Out-of-band alteration of an already indexed revision cannot be silently accepted.
    let manifest = unit.join("unit.meta");
    let original = fs::read(&manifest)?;
    let mut corrupt = original.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 1;
    fs::write(&manifest, corrupt)?;
    let r = l.refresh_projection(false)?;
    assert!(!r.warnings.is_empty());
    assert!(l.search("tampered immutable title")?.is_empty());
    assert!(l.load(&a).is_err());
    // Keep evidence through another refresh; restoring original bytes clears warning.
    assert!(!l.refresh_projection(false)?.warnings.is_empty());
    fs::write(&manifest, original)?;
    assert_eq!(l.refresh_projection(false)?.reindexed, 1);
    assert!(l.warnings().is_empty());
    l.verify_index()?;
    Ok(())
}

#[test]
fn structured_fts_cjk_facets_source_snippets_and_pdf_cache_rebuild() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("lib");
    let mut l = Library::open(&root)?;
    let a = l.create("研究文献 A")?;
    let b = l.create("Other evidence")?;
    l.set_metadata(
        &a,
        Metadata {
            creators: vec!["Ada Lovelace".into()],
            tags: vec!["Research".into(), "深度".into()],
            collections: vec!["Project/Study".into()],
            ..Default::default()
        },
    )?;
    l.set_metadata(
        &b,
        Metadata {
            tags: vec!["Unrelated".into()],
            ..Default::default()
        },
    )?;
    l.add_note(&a, "This note describes a reproducible实验方法与研究结果.")?;
    l.add_note(&b, "reproducible other note")?;
    let pdf = t.path().join("x.pdf");
    write_pdf(&pdf)?;
    l.add_attachment(&a, &pdf)?;
    let attachment = l.load(&a)?.attachments[0].clone();
    let pdf_ref = l.attachment_path(&a, &attachment.id)?;
    assert_eq!(fs::read(&pdf_ref)?, fs::read(&pdf)?);
    l.add_annotation(
        &a,
        AnnotationInput {
            attachment_id: attachment.id.clone(),
            kind: "highlight".into(),
            text: "关键证据".into(),
            comment: "review later".into(),
            page: Some(2),
            timestamp_ms: None,
            anchor: serde_json::json!({"x":0.2}),
            color: None,
        },
    )?;
    let pages = vec![
        PageText {
            attachment_id: attachment.id.clone(),
            attachment_version: attachment.version,
            page: 1,
            text: "PDF Introduction and uniquequasar".into(),
            extractor: "fixture-1".into(),
        },
        PageText {
            attachment_id: attachment.id.clone(),
            attachment_version: attachment.version,
            page: 2,
            text: "第二页实验数据和结论".into(),
            extractor: "fixture-1".into(),
        },
    ];
    l.replace_page_text(&a, &attachment.id, attachment.version, &pages)?;
    assert_eq!(l.page_text(&a, &attachment.id, attachment.version)?, pages);
    let mut q = query("reproducible");
    q.tags = vec!["research".into()];
    q.creators = vec!["ada lovelace".into()];
    q.collections = vec!["Project/Study".into()];
    q.kinds = vec![SearchKind::Note];
    let hits = l.search_advanced(&q)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].item_id, a);
    assert_eq!(hits[0].kind, SearchKind::Note);
    assert!(hits[0].start_offset.is_some());
    assert!(hits[0].snippet.contains("reproducible"));
    let cjk = l.search_advanced(&query("实验方法"))?;
    assert!(cjk
        .iter()
        .any(|h| h.kind == SearchKind::Note && h.item_id == a));
    let short = l.search_advanced(&query("数据"))?;
    assert!(short
        .iter()
        .any(|h| h.kind == SearchKind::PdfPage && h.page == Some(2)));
    let pdf = l.search_advanced(&query("uniquequasar"))?;
    assert_eq!(pdf.len(), 1);
    assert_eq!(pdf[0].page, Some(1));
    assert_eq!(
        pdf[0].attachment_id.as_deref(),
        Some(attachment.id.as_str())
    );
    let ann = l.search_advanced(&query("关键证据"))?;
    assert_eq!(ann[0].kind, SearchKind::Annotation);
    assert_eq!(ann[0].anchor, Some(serde_json::json!({"x":0.2})));
    assert!(l.search_advanced(&query("\" OR *"))?.is_empty());
    assert_eq!(
        LibraryReader::open(&root)?
            .search_advanced(&query("uniquequasar"))?
            .len(),
        1
    );
    assert_eq!(l.list_facets(FacetKind::Tag)?.len(), 3);
    l.verify_index()?;
    let archive = t.path().join("page.lit");
    l.export_lit(&a, &archive)?;
    let expected_revision = l.load(&a)?.revision;
    drop(l);
    // Delete only disposable SQLite. Persisted page cache is independently reusable.
    fs::remove_file(root.join("library.sqlite"))?;
    let l = Library::open(&root)?;
    assert_eq!(l.last_index_refresh().reindexed, 2);
    assert_eq!(l.load(&a)?.revision, expected_revision);
    assert_eq!(l.search_advanced(&query("uniquequasar"))?.len(), 1);
    let mut foreign = Library::open(t.path().join("newlib"))?;
    foreign.import_lit(&archive)?;
    assert_eq!(foreign.load(&a)?.revision, expected_revision);
    assert!(
        foreign.search_advanced(&query("uniquequasar"))?.is_empty(),
        "derived page cache excluded from .lit"
    );
    assert!(!foreign.search_advanced(&query("实验方法"))?.is_empty());
    Ok(())
}

#[test]
fn batch_facets_duplicate_review_and_merge_keep_independent_history() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("lib"))?;
    let a = l.create("Same report")?;
    let b = l.create("Different title for report")?;
    l.set_metadata(
        &a,
        Metadata {
            doi: Some("https://doi.org/10.1234/ABC".into()),
            tags: vec!["Old".into()],
            collections: vec!["Project/Child".into()],
            ..Default::default()
        },
    )?;
    l.set_metadata(
        &b,
        Metadata {
            doi: Some("10.1234/abc".into()),
            creators: vec!["Source Author".into()],
            collections: vec!["Project".into()],
            ..Default::default()
        },
    )?;
    let changes = l.preview_metadata_batch(
        &[a.clone(), b.clone()],
        &MetadataPatch {
            add_tags: vec!["Batch".into()],
            ..Default::default()
        },
    )?;
    assert_eq!(l.apply_metadata_batch(&changes)?.changed.len(), 2);
    assert!(
        l.apply_metadata_batch(&changes).is_err(),
        "stale previews rejected"
    );
    let renamed =
        l.preview_facet_rename(FacetKind::Collection, "Project", Some("Archive"), true)?;
    assert_eq!(l.apply_metadata_batch(&renamed)?.changed.len(), 2);
    assert_eq!(l.load(&a)?.metadata.collections, vec!["Archive/Child"]);
    assert_eq!(l.load(&b)?.metadata.collections, vec!["Archive"]);
    assert!(l
        .duplicate_groups()?
        .iter()
        .any(|g| g.key == "10.1234/abc" && g.candidates.len() == 2));
    let pdf = t.path().join("source.pdf");
    write_pdf(&pdf)?;
    l.add_attachment(&b, &pdf)?;
    let attachment = l.load(&b)?.attachments[0].clone();
    l.add_note(&b, "source note preserved")?;
    l.add_annotation(
        &b,
        AnnotationInput {
            attachment_id: attachment.id.clone(),
            kind: "highlight".into(),
            text: "source annotation".into(),
            comment: String::new(),
            page: Some(1),
            timestamp_ms: None,
            anchor: serde_json::Value::Null,
            color: None,
        },
    )?;
    let pre = l.load(&b)?;
    let p = l.preview_merge(&a, &[b.clone()])?;
    assert_eq!(p.attachments, 1);
    assert!(p.conflicts.contains_key("title"));
    let report = l.merge_duplicates(&p)?;
    assert_eq!(report.tombstoned, vec![b.clone()]);
    assert_eq!(l.list()?.len(), 1);
    assert!(l.load(&b)?.deleted);
    assert_eq!(l.load_revision(&b, pre.revision)?, pre);
    let m = l.load(&a)?;
    assert_eq!(m.notes.len(), 1);
    assert_eq!(m.annotations[0].attachment_id, m.attachments[0].id);
    assert_ne!(m.attachments[0].id, attachment.id);
    assert_eq!(
        fs::read(l.verified_attachment_path(&a, &m.attachments[0].id)?)?,
        fs::read(&pdf)?
    );
    assert_eq!(l.search("source annotation")?[0].id, a);
    l.verify_unit(&a)?;
    l.verify_unit(&b)?;
    l.verify_index()?;
    Ok(())
}
#[test]
fn directory_inventory_and_recover_expected_do_not_include_orphans_or_derived() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("lib"))?;
    let id = l.create("unit")?;
    let pdf = t.path().join("source.pdf");
    write_pdf(&pdf)?;
    l.add_attachment(&id, &pdf)?;
    let a = l.load(&id)?.attachments[0].clone();
    let unit = l.unit_path(&id)?;
    fs::create_dir_all(unit.join("notes"))?;
    fs::write(unit.join("notes/orphan.tmp"), b"uncommitted resource")?;
    let quick = l.unit_inventory(&id, false)?;
    let full = l.unit_inventory(&id, true)?;
    assert_eq!(quick, full);
    assert!(!full
        .files
        .iter()
        .any(|f| f.relative_path.contains("orphan")));
    let dest = t.path().join("snapshot");
    l.export_unit_directory(&id, &dest)?;
    assert_eq!(inspect_unit_directory(&dest)?, full);
    assert!(!dest.join("notes/orphan.tmp").exists());
    let mut other = Library::open(t.path().join("other"))?;
    assert!(other
        .recover_unit_expected(&dest, &uuid::Uuid::new_v4().to_string())
        .is_err());
    assert!(other.list()?.is_empty());
    assert_eq!(other.recover_unit_expected(&dest, &id)?, id);
    // Quick inventory checks size and path, not bytes; full verify detects same-length corruption.
    let body = fs::read(unit.join(&a.relative_path))?;
    fs::write(unit.join(&a.relative_path), vec![0; body.len()])?;
    assert!(l.unit_inventory(&id, false).is_ok());
    assert!(l.unit_inventory(&id, true).is_err());
    Ok(())
}

#[test]
fn old_schema_and_corrupt_disposable_index_repair() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("lib");
    let mut l = Library::open(&root)?;
    let id = l.create("native authority")?;
    drop(l);
    fs::remove_file(root.join("library.sqlite"))?;
    let db = rusqlite::Connection::open(root.join("library.sqlite"))?;
    db.execute_batch("CREATE TABLE items(id TEXT PRIMARY KEY,title TEXT NOT NULL,revision INTEGER NOT NULL,search_text TEXT NOT NULL); INSERT INTO items VALUES ('old','stale','1','stale');")?;
    drop(db);
    let l = Library::open(&root)?;
    assert_eq!(l.list()?[0].id, id);
    drop(l);
    fs::write(root.join("library.sqlite"), b"broken projection")?;
    let l = Library::open(&root)?;
    assert_eq!(l.list()?[0].id, id);
    assert!(fs::read_dir(&root)?.any(|e| e.ok().is_some_and(|e| e
        .file_name()
        .to_string_lossy()
        .starts_with("library.sqlite.corrupt-"))));
    drop(l);
    let db = rusqlite::Connection::open(root.join("library.sqlite"))?;
    db.pragma_update(None, "user_version", 999i64)?;
    drop(db);
    assert!(
        Library::open(&root).is_err(),
        "future schema must not be overwritten"
    );
    let db = rusqlite::Connection::open(root.join("library.sqlite"))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    assert_eq!(version, 999);
    Ok(())
}

#[test]
fn rich_note_documents_resources_history_and_projection_are_portable() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("lib"))?;
    let item = l.create("Rich document")?;
    let note_id = uuid::Uuid::new_v4().to_string();
    let image = t.path().join("figure.png");
    fs::write(&image, b"fixture image bytes")?;
    let mut doc = serde_json::json!({"format_version":1,"note_id":note_id,"revision":1,"title":"Experiment","blocks":[
        {"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"paragraph","text":"rich projected evidence"}},
        {"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"image","resource_id":"figure-1","alt":"Figure One"}}
    ]});
    assert!(
        l.add_structured_note(&item, &doc, "rich projected evidence", &[])
            .is_err(),
        "missing image rejected"
    );
    let res = litshop_core::NoteResourceInput {
        resource_id: "figure-1".into(),
        path: image.clone(),
    };
    assert_eq!(
        l.add_structured_note(
            &item,
            &doc,
            "rich projected evidence\n![Figure One](lit-resource:figure-1)",
            &[res]
        )?,
        note_id
    );
    assert_eq!(l.load_note_document(&item, &note_id)?, Some(doc.clone()));
    assert_eq!(
        fs::read(l.note_resource_path(&item, &note_id, "figure-1")?)?,
        fs::read(&image)?
    );
    let rev = l.load(&item)?.revision;
    doc["revision"] = serde_json::json!(2);
    doc["blocks"][0]["content"]["text"] = serde_json::json!("updated structured evidence");
    assert!(
        l.update_structured_note(&item, &note_id, 2, &doc, "bad", &[])
            .is_err(),
        "optimistic note revision guard"
    );
    l.update_structured_note(&item, &note_id, 1, &doc, "updated structured evidence", &[])?;
    assert!(l
        .update_note(&item, &note_id, "dangerous plain overwrite")
        .is_err());
    assert_eq!(
        l.search_advanced(&query("updated structured evidence"))?[0].kind,
        SearchKind::Note
    );
    let current = l.load(&item)?;
    assert!(l.load_revision(&item, rev)?.notes[0].document.is_some());
    l.verify_unit(&item)?;
    let archive = t.path().join("rich.lit");
    l.export_lit(&item, &archive)?;
    let mut other = Library::open(t.path().join("other"))?;
    other.import_lit(&archive)?;
    assert_eq!(other.load(&item)?, current);
    assert_eq!(other.load_note_document(&item, &note_id)?, Some(doc));
    assert_eq!(
        fs::read(other.note_resource_path(&item, &note_id, "figure-1")?)?,
        fs::read(&image)?
    );
    let history = other.note_history(&item, &note_id)?;
    assert_eq!(history.len(), 2);
    assert_eq!(
        other.load_note_document_at(&item, &note_id, rev)?.unwrap()["revision"],
        serde_json::json!(1)
    );
    assert!(other
        .restore_note_revision(&item, &note_id, rev, current.revision - 1)
        .is_err());
    other.restore_note_revision(&item, &note_id, rev, current.revision)?;
    assert_eq!(
        other.load_note_document(&item, &note_id)?.unwrap()["revision"],
        serde_json::json!(3)
    );
    assert_eq!(other.note_history(&item, &note_id)?.len(), 3);
    assert_eq!(other.load(&item)?.revision, current.revision + 1);
    other.verify_unit(&item)?;
    Ok(())
}

#[test]
fn missing_generation_marker_and_expired_scrub_force_safe_scan() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("lib");
    let mut l = Library::open(&root)?;
    let _ = l.create_with_metadata(
        "one",
        Metadata {
            tags: vec!["single".into()],
            ..Default::default()
        },
    )?;
    drop(l);
    fs::remove_file(root.join("index-projection.json"))?;
    let l = Library::open(&root)?;
    assert!(!l.last_index_refresh().fast_path);
    assert_eq!(l.last_index_refresh().reused, 1);
    drop(l);
    let db = rusqlite::Connection::open(root.join("library.sqlite"))?;
    db.execute(
        "UPDATE index_generation SET last_scrub=0 WHERE singleton=1",
        [],
    )?;
    drop(db);
    let l = Library::open(&root)?;
    assert!(!l.last_index_refresh().fast_path);
    assert_eq!(l.last_index_refresh().reused, 1);
    drop(l);
    let l = Library::open(&root)?;
    assert!(l.last_index_refresh().fast_path);
    Ok(())
}

#[test]
fn sparse_fast_forward_retains_verified_media_and_recovers_partial_prefix() -> Result<()> {
    let t = tempdir()?;
    let mut src = Library::open(t.path().join("source"))?;
    let id = src.create("sparse sync")?;
    let video = t.path().join("video.mp4");
    fs::write(&video, vec![0x5a; 2 * 1024 * 1024])?;
    src.add_attachment(&id, &video)?;
    let prior = src.unit_inventory(&id, true)?;
    let snap = t.path().join("prior");
    src.export_unit_directory(&id, &snap)?;
    let target_root = t.path().join("target");
    let mut target = Library::open(&target_root)?;
    target.recover_unit_expected(&snap, &id)?;
    let media = target.load(&id)?.attachments[0].clone();
    let media_path = target.attachment_path(&id, &media.id)?;
    let media_metadata = fs::metadata(&media_path)?;
    src.add_note(&id, "first sparse note")?;
    let first = src.load(&id)?;
    src.add_note(&id, "second sparse note")?;
    let remote = src.unit_inventory(&id, true)?;
    let stage = t.path().join("sparse");
    fs::create_dir(&stage)?;
    let src_dir = t.path().join("logical-remote");
    src.export_unit_directory(&id, &src_dir)?;
    for f in &remote.files {
        if !prior
            .files
            .iter()
            .any(|p| p.relative_path == f.relative_path)
        {
            let dest = stage.join(&f.relative_path);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(src_dir.join(&f.relative_path), dest)?;
        }
    }
    assert!(!stage.join(&media.relative_path).exists());
    // A local same-size corruption after verified baseline invalidates the file identity
    // receipt and must never be silently treated as unchanged.
    fs::write(&media_path, vec![0x77; media.size as usize])?;
    assert!(target.apply_sparse_unit(&prior, &remote, &stage).is_err());
    assert_eq!(target.load(&id)?.revision, prior.revision);
    fs::copy(&video, &media_path)?;
    target.verify_unit(&id)?;
    // Simulate crash prefix: immutable first note resource and complete manifest published
    // under a durable dirty intent, but index still at earlier revision.
    let target_unit = target.unit_path(&id)?;
    drop(target);
    let db = rusqlite::Connection::open(target_root.join("library.sqlite"))?;
    db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    drop(db);
    let note_path = &first.notes.last().unwrap().relative_path;
    fs::create_dir_all(target_unit.join(note_path).parent().unwrap())?;
    fs::copy(stage.join(note_path), target_unit.join(note_path))?;
    let first_manifest = format!("revisions/{:020}/manifest.json", first.revision);
    fs::create_dir_all(target_unit.join(&first_manifest).parent().unwrap())?;
    fs::copy(
        stage.join(&first_manifest),
        target_unit.join(&first_manifest),
    )?;
    let mut target = Library::open(&target_root)?;
    assert_eq!(target.load(&id)?.revision, first.revision);
    assert_eq!(target.apply_sparse_unit(&prior, &remote, &stage)?, id);
    assert_eq!(target.load(&id)?, src.load(&id)?);
    assert!(target.search("second sparse note")?.len() == 1);
    assert_eq!(fs::read(&media_path)?, fs::read(&video)?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&media_path)?.ino(), media_metadata.ino());
    }
    target.verify_unit(&id)?;
    // Extra unrelated staged paths are rejected, even on an idempotent pull.
    fs::write(stage.join("foreign.bin"), b"undeclared")?;
    assert!(target
        .apply_unit_changes(&id, &stage, &remote.files)
        .is_err());
    fs::remove_file(stage.join("foreign.bin"))?;
    assert_eq!(target.apply_unit_changes(&id, &stage, &remote.files)?, id);
    Ok(())
}

#[test]
fn metadata_ready_resume_and_complete_pending_sources_without_loss() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("lib");
    let mut l = Library::open(&root)?;
    let a = l.create_with_metadata(
        "Metadata one",
        Metadata {
            tags: vec!["sample".into()],
            ..Default::default()
        },
    )?;
    let b = l.create("Metadata two")?;
    l.add_note(&a, "first deferred full text")?;
    l.add_note(&b, "second deferred full text")?;
    drop(l);
    fs::remove_file(root.join("library.sqlite"))?;
    fs::remove_file(root.join("index-projection.json"))?;
    let mut l = Library::open_metadata_ready(&root)?;
    assert_eq!(l.list()?.len(), 2);
    let status = l.index_status()?;
    assert_eq!(status.pending, 2);
    assert!(!status.complete);
    assert_eq!(l.search("Metadata one")?[0].id, a);
    assert!(l.search("deferred full text")?.is_empty());
    l.verify_index()?; // pending metadata-only rows have no FTS rows by design
    let after = l.complete_index_step(1)?;
    assert_eq!(after.pending, 1);
    assert!(!after.complete);
    assert_eq!(l.search("deferred full text")?.len(), 1);
    drop(l);
    let l = Library::open_metadata_ready(&root)?;
    assert!(l.last_index_refresh().fast_path);
    assert_eq!(l.index_status()?.pending, 1);
    drop(l);
    // CLI complete open processes pending units automatically.
    let l = Library::open(&root)?;
    assert!(l.index_status()?.complete);
    assert_eq!(l.search("deferred full text")?.len(), 2);
    l.verify_index()?;
    Ok(())
}

#[test]
fn verified_library_backup_preserves_tombstones_excludes_secrets_and_rejects_conflict() -> Result<()>
{
    let t = tempdir()?;
    let root = t.path().join("source");
    let mut source = Library::open(&root)?;
    let a = source.create("Article")?;
    let b = source.create("Deleted article")?;
    let pdf = t.path().join("source.pdf");
    write_pdf(&pdf)?;
    source.add_attachment(&a, &pdf)?;
    source.add_note(&b, "historical deleted content")?;
    source.delete(&b)?;
    fs::create_dir_all(root.join("device"))?;
    fs::write(root.join("device/credential"), b"private credential")?;
    let old = t.path().join("older.lit");
    source.export_lit(&a, &old)?;
    let mut diverged = Library::open(t.path().join("diverged"))?;
    diverged.import_lit(&old)?;
    diverged.add_note(&a, "local divergent branch")?;
    let local_extra = diverged.create("Local-only item")?;
    let local = diverged.load(&a)?;
    source.add_note(&a, "source new branch")?;
    let backup = t.path().join("backup");
    let catalog = source.export_library_snapshot(&backup)?;
    assert_eq!(catalog.units.len(), 2);
    assert!(catalog.units.iter().any(|u| u.id == b && u.deleted));
    assert!(!backup.join("device").exists());
    assert!(!backup.join("library.sqlite").exists());
    assert_eq!(litshop_core::verify_library_snapshot(&backup)?, catalog);
    let restored = t.path().join("restored");
    let report = Library::restore_snapshot_new(&backup, &restored)?;
    assert_eq!(report.installed_or_advanced.len(), 2);
    assert!(report.conflicts.is_empty());
    let restored_lib = Library::open(&restored)?;
    assert_eq!(restored_lib.load(&a)?, source.load(&a)?);
    assert_eq!(restored_lib.load(&b)?, source.load(&b)?);
    assert_eq!(restored_lib.list()?.len(), 1);
    assert!(restored_lib.index_status()?.complete);
    assert!(!restored.join("device/credential").exists());
    drop(restored_lib);
    let report = diverged.restore_snapshot_into(&backup)?;
    assert!(report.conflicts.contains_key(&a));
    assert!(report.installed_or_advanced.contains(&b));
    assert!(report.local_only.contains(&local_extra));
    assert_eq!(diverged.load(&a)?, local);
    assert!(diverged.load(&b)?.deleted);
    // Corrupt one committed file in the backup; restore must fail without publishing a new root.
    let attachment = source.load(&a)?.attachments[0].clone();
    fs::write(
        backup.join("units").join(&a).join(attachment.relative_path),
        b"damaged",
    )?;
    assert!(litshop_core::verify_library_snapshot(&backup).is_err());
    let bad = t.path().join("bad-restore");
    assert!(Library::restore_snapshot_new(&backup, &bad).is_err());
    assert!(!bad.exists());
    assert!(diverged.restore_snapshot_into(&backup).is_err());
    assert_eq!(diverged.load(&a)?, local);
    Ok(())
}

#[test]
fn bounded_keyset_listing_and_search_match_full_order_without_duplicate_rows() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("library"))?;
    for title in [
        "Zulu", "alpha", "Alpha", "alpha", "Beta", "中文", "Alpha", "Gamma",
    ] {
        let id = l.create(title)?;
        l.add_note(&id, "searchable repeated note")?;
        l.add_note(&id, "another searchable note")?;
    }
    assert_eq!(l.summary_count()?, 8);
    let expected = l.list()?;
    let mut items = Vec::new();
    let mut after = None;
    loop {
        let page = l.list_page(after.as_ref(), 3)?;
        assert!(page.items.len() <= 3);
        items.extend(page.items);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(items, expected);
    let mut matching = Vec::new();
    let mut after = None;
    loop {
        let page = l.search_page("searchable", after.as_ref(), 2)?;
        matching.extend(page.items);
        after = page.next;
        if after.is_none() {
            break;
        }
    }
    assert_eq!(matching, l.search("searchable")?);
    assert_eq!(matching.len(), 8);
    // Exercise exact first-page reuse for unicode61, trigram, short CJK,
    // literal fallback and no results, and compare all keyset pages against
    // the pre-existing full search API including order and duplicate titles.
    for query in [
        "searchable",
        "archab",
        "中文",
        "Alpha",
        "a",
        "nonexistent-needle",
    ] {
        let expected = l.search(query)?;
        for limit in [1, 2, 8, 10] {
            let mut seen = Vec::new();
            let mut cursor = None;
            loop {
                let page = l.search_page(query, cursor.as_ref(), limit)?;
                assert!(page.items.len() <= limit);
                seen.extend(page.items);
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(seen, expected, "query={query}, limit={limit}");
        }
    }
    assert!(l.list_page(None, 0).is_err());
    assert!(l.list_page(None, 1001).is_err());
    let reader = LibraryReader::open(l.root())?;
    assert_eq!(reader.list_page(None, 3)?.items, expected[..3]);
    assert_eq!(reader.summary_count()?, 8);
    Ok(())
}

#[test]
fn keyset_search_keeps_global_backend_after_last_exact_token() -> Result<()> {
    let t = tempdir()?;
    let mut lib = Library::open(t.path())?;
    let a = lib.create("A exact first")?;
    let b = lib.create("B exact second")?;
    let c = lib.create("C partial later")?;
    lib.add_note(&a, "collisionword")?;
    lib.add_note(&b, "collisionword")?;
    lib.add_note(&c, "prefixcollisionwordsuffix")?;
    let expected = lib.search("collisionword")?;
    assert_eq!(expected.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), [a.as_str(), b.as_str()]);
    let p1 = lib.search_page("collisionword", None, 1)?;
    assert_eq!(p1.items.as_slice(), &expected[..1]);
    let p2 = lib.search_page("collisionword", p1.next.as_ref(), 1)?;
    assert_eq!(p2.items.as_slice(), &expected[1..]);
    assert!(p2.next.is_none());
    // Even if a caller supplies the final exact match as a cursor, no
    // trigram/literal fallback is allowed in later title ranges.
    let last = litshop_core::ListCursor { title: expected[1].title.clone(), id: b };
    let exhausted = lib.search_page("collisionword", Some(&last), 1)?;
    assert!(exhausted.items.is_empty() && exhausted.next.is_none());
    assert!(!lib.search("collisionwordsuffix")?.is_empty());
    Ok(())
}

#[test]
fn bounded_parallel_preparation_preserves_metadata_fulltext_and_error_isolation() -> Result<()> {
    let t = tempdir()?;
    let root = t.path().join("library");
    let mut lib = Library::open(&root)?;
    let mut ids = Vec::new();
    for n in 0..128 {
        let id = lib.create_with_metadata(
            &format!("Research {n:03}"),
            Metadata {
                tags: vec!["parallel".into()],
                ..Default::default()
            },
        )?;
        lib.add_note(&id, "uniqueparallelneedle")?;
        ids.push(id);
    }
    let path = lib.unit_path(&ids[0])?.join("unit.meta");
    let original = fs::read(&path)?;
    drop(lib);
    fs::remove_file(root.join("library.sqlite"))?;
    fs::remove_file(root.join("index-projection.json"))?;
    fs::write(&path, b"corrupt manifest")?;
    let mut lib = Library::open_metadata_ready(&root)?;
    let profile = &lib.last_index_refresh().profile;
    assert!(profile.workers >= 1);
    let requested = std::env::var("LIT_INDEX_PREPARATION_WORKERS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 4);
    assert_eq!(
        profile.workers,
        requested.min(std::thread::available_parallelism()?.get())
    );
    assert_eq!(lib.list()?.len(), 127);
    assert_eq!(lib.index_status()?.pending, 127);
    assert!(!lib.warnings().is_empty());
    assert!(
        lib.list_unit_ids().is_err(),
        "incomplete/degraded projection must not be a sync inventory"
    );
    assert_eq!(lib.complete_index_step(100)?.pending, 27);
    assert_eq!(lib.complete_index_step(100)?.pending, 0);
    assert_eq!(lib.search("uniqueparallelneedle")?.len(), 127);
    fs::write(&path, original)?;
    let recovered = lib.refresh_projection(false)?;
    assert_eq!(recovered.reindexed, 1);
    assert_eq!(lib.search("uniqueparallelneedle")?.len(), 128);
    assert!(lib.warnings().is_empty());
    assert_eq!(lib.list_unit_ids()?.len(), 128);
    lib.verify_index()?;
    Ok(())
}
