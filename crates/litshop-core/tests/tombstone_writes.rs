use anyhow::Result;
use litshop_core::{AnnotationInput, Library, Metadata, MetadataPatch, PageText, PdfIndexOptions};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};
mod pdf_fixture {
    include!("support/reuse_pdf.rs");
}

/// Include every physical path, including empty directories and any orphan
/// resources. Exact hashes, not just the manifest's committed file list.
fn tree(root: &Path) -> Result<BTreeMap<String, Option<String>>> {
    fn visit(base: &Path, path: &Path, out: &mut BTreeMap<String, Option<String>>) -> Result<()> {
        for e in fs::read_dir(path)? {
            let e = e?;
            let path = e.path();
            let relative = path
                .strip_prefix(base)?
                .to_string_lossy()
                .replace('\\', "/");
            let ty = e.file_type()?;
            assert!(
                !ty.is_symlink(),
                "unexpected symbolic link in native fixture"
            );
            if ty.is_dir() {
                out.insert(relative, None);
                visit(base, &path, out)?;
            } else {
                assert!(ty.is_file());
                out.insert(relative, Some(hex::encode(Sha256::digest(fs::read(path)?))));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out)?;
    Ok(out)
}
fn rejected<T>(name: &str, result: Result<T>) {
    let Err(e) = result else {
        panic!("{name} unexpectedly modified tombstoned unit");
    };
    let text = format!("{e:#}");
    assert!(
        text.contains("deleted") || text.contains("stale"),
        "{name} rejected for wrong reason: {text}"
    );
}

#[test]
fn tombstone_rejects_every_ordinary_mutation_before_authoritative_or_derived_writes() -> Result<()>
{
    let td = tempfile::tempdir()?;
    let root = td.path().join("lib");
    let mut lib = Library::open(&root)?;
    let id = lib.create("native tombstone fixture")?;
    let pdf = td.path().join("original.pdf");
    let text = pdf_fixture::write_text_pdf(&pdf, 2, 2)?;
    lib.add_attachment(&id, &pdf)?;
    let a = lib.load(&id)?.attachments[0].clone();
    let delta = td.path().join("changed.pdf");
    pdf_fixture::write_text_pdf(&delta, 2, 3)?;
    let snapshot = td.path().join("snapshot");
    fs::create_dir(&snapshot)?;
    fs::write(
        snapshot.join("index.html"),
        b"<html><body><h1>snapshot</h1></body></html>",
    )?;
    fs::write(snapshot.join("asset.txt"), b"immutable snapshot resource")?;
    let note = "original note authority";
    lib.add_note(&id, note)?;
    let nid = lib.load(&id)?.notes[0].id.clone();
    let anno = AnnotationInput {
        attachment_id: a.id.clone(),
        kind: "highlight".into(),
        text: "original annotation".into(),
        comment: "note".into(),
        page: Some(1),
        timestamp_ms: None,
        anchor: serde_json::json!({"page":1,"rect":[0.1,0.2,0.3,0.4]}),
        color: None,
    };
    lib.add_annotation(&id, anno.clone())?;
    let annid = lib.load(&id)?.annotations[0].id.clone();
    lib.add_delta(&id, &a.id, &delta)?;
    let rich_id = uuid::Uuid::new_v4().to_string();
    let mut rich = serde_json::json!({"format_version":1,"note_id":rich_id,"revision":1,"title":"structured","blocks":[{"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"paragraph","text":"reviewed structured note"}}]});
    lib.add_structured_note(&id, &rich, "reviewed structured note", &[])?;
    let col = lib.create_collection(0, "Deleted example folder", None)?;
    let page = PageText {
        attachment_id: a.id.clone(),
        attachment_version: a.version,
        page: 1,
        text: text[0].clone(),
        extractor: "fixture-native".into(),
    };
    lib.store_page_text(&id, &page)?;
    let corrected = PageText {
        text: "human corrected content".into(),
        extractor: format!(
            "lit-ocr-corrected-v1:{}:{}:1",
            a.sha256,
            hex::encode(Sha256::digest(page.text.as_bytes()))
        ),
        ..page.clone()
    };
    lib.store_ocr_correction(&id, &corrected)?;
    let live = lib.load(&id)?;
    let patch = MetadataPatch {
        title: Some("ordinary edit".into()),
        ..Default::default()
    };
    let preview = lib.preview_metadata_patch(&id, &patch)?;
    lib.verify_unit(&id)?;
    lib.verify_index()?;

    // Existing editable data is preserved in the tombstone and remains
    // verifiable / transportable, but all ordinary edits are rejected.
    lib.delete(&id)?;
    let tombstone = lib.load(&id)?;
    assert!(tombstone.deleted);
    assert_eq!(tombstone.revision, live.revision + 1);
    assert!(lib.list()?.is_empty());
    assert!(lib.search("original note authority")?.is_empty());
    assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
    let trash = lib.list_deleted_page(None, 1)?;
    assert_eq!(trash.items.len(), 1);
    assert_eq!(trash.items[0].id, id);
    assert_eq!(trash.items[0].revision, tombstone.revision);
    assert!(trash.next.is_none());
    let unit = lib.unit_path(&id)?;
    let physical_before = tree(&unit)?;
    let inventory_before = serde_json::to_value(lib.unit_pack_inventory(&id, true)?)?;
    let cache = root.join("indexes/page-text.sqlite");
    let cache_before = fs::read(&cache)?;
    let marker_before = fs::read(root.join("index-projection.json"))?;

    rejected("set title", lib.set_title(&id, "ordinary title"));
    rejected(
        "set metadata",
        lib.set_metadata(
            &id,
            Metadata {
                tags: vec!["ordinary".into()],
                ..Default::default()
            },
        ),
    );
    rejected(
        "set item fields",
        lib.set_item_fields(
            &id,
            tombstone.revision,
            Some("ordinary"),
            tombstone.metadata.clone(),
        ),
    );
    rejected("metadata patch", lib.apply_metadata_patch(&id, &patch));
    rejected("stale metadata review", lib.apply_metadata_change(&preview));
    rejected("metadata batch", lib.apply_metadata_batch(&[preview]));
    rejected("attachment", lib.add_attachment(&id, &pdf));
    rejected("HTML snapshot", lib.add_snapshot(&id, &snapshot));
    rejected("note", lib.add_note(&id, "ordinary new note"));
    rejected(
        "update note",
        lib.update_note(&id, &nid, "changed ordinary note"),
    );
    rejected("annotation", lib.add_annotation(&id, anno.clone()));
    rejected(
        "update annotation",
        lib.update_annotation(&id, &annid, anno.clone()),
    );
    rejected("delta", lib.add_delta(&id, &a.id, &delta));
    rejected("remove attachment", lib.remove_attachment(&id, &a.id, true));
    rejected("remove note", lib.remove_note(&id, &nid));
    rejected("remove annotation", lib.remove_annotation(&id, &annid));
    let other = serde_json::json!({"format_version":1,"note_id":uuid::Uuid::new_v4().to_string(),"revision":1,"title":"ordinary","blocks":[{"id":uuid::Uuid::new_v4().to_string(),"content":{"kind":"paragraph","text":"new structured note"}}]});
    rejected(
        "structured note",
        lib.add_structured_note(&id, &other, "new structured note", &[]),
    );
    rich["revision"] = serde_json::json!(2);
    rejected(
        "update structured note",
        lib.update_structured_note(&id, &rich_id, 1, &rich, "reviewed structured note", &[]),
    );
    rejected(
        "restore only note",
        lib.restore_note_revision(&id, &rich_id, live.revision, tombstone.revision),
    );
    rejected(
        "collection membership",
        lib.set_collection_membership(&id, tombstone.revision, &col, true),
    );
    rejected("legacy PDF page store", lib.store_page_text(&id, &page));
    rejected(
        "legacy PDF replace",
        lib.replace_page_text(&id, &a.id, a.version, &[page.clone()]),
    );
    let second = PageText {
        page: 2,
        text: text[1].clone(),
        ..page.clone()
    };
    rejected(
        "legacy PDF dense replace",
        lib.replace_page_text_complete(&id, &a.id, a.version, &[page.clone(), second], 2),
    );
    let mut corrected2 = corrected.clone();
    corrected2.extractor = format!(
        "lit-ocr-corrected-v1:{}:{}:2",
        a.sha256,
        hex::encode(Sha256::digest(page.text.as_bytes()))
    );
    rejected("OCR correction", lib.store_ocr_correction(&id, &corrected2));
    rejected(
        "OCR correction reset",
        lib.reset_ocr_correction(&id, &a.id, a.version, 1, 1),
    );
    rejected(
        "typed PDF task start",
        lib.start_pdf_index(
            &id,
            &a.id,
            a.version,
            2,
            PdfIndexOptions {
                reader: "fixture-native".into(),
                ocr: None,
            },
        ),
    );
    rejected(
        "typed PDF task reset",
        lib.reset_pdf_index(&id, &a.id, a.version),
    );

    // Exact physical inventory, cache and committed revision are unchanged.
    lib.delete(&id)?; // idempotent
    assert_eq!(tree(&unit)?, physical_before);
    assert_eq!(fs::read(&cache)?, cache_before);
    assert_eq!(fs::read(root.join("index-projection.json"))?, marker_before);
    assert_eq!(lib.load(&id)?, tombstone);
    assert_eq!(
        serde_json::to_value(lib.unit_pack_inventory(&id, true)?)?,
        inventory_before
    );
    assert_eq!(lib.load_revision(&id, live.revision)?, live);
    assert!(lib.list()?.is_empty());
    assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
    lib.verify_unit(&id)?;
    lib.verify_index()?;

    // Tombstones remain independently recoverable/synchronizable; reviewed
    // full revision restore is intentionally not blocked.
    let archive = td.path().join("deleted.lit");
    lib.export_lit(&id, &archive)?;
    let mut recovered = Library::open(td.path().join("restored"))?;
    assert_eq!(recovered.import_lit(&archive)?, id);
    assert!(recovered.load(&id)?.deleted);
    assert!(recovered.list()?.is_empty());
    recovered.verify_unit(&id)?;
    recovered.restore_revision(&id, live.revision)?;
    assert!(!recovered.load(&id)?.deleted);
    assert!(recovered.list_deleted_page(None, 10)?.items.is_empty());
    assert_eq!(recovered.search(note)?.len(), 1);
    recovered.add_note(&id, "ordinary live edit after restore")?;
    recovered.set_title(&id, "new restored title")?;
    recovered.add_snapshot(&id, &snapshot)?;
    recovered.verify_unit(&id)?;
    recovered.verify_index()?;
    assert_eq!(recovered.load_revision(&id, tombstone.revision)?, tombstone);
    Ok(())
}

#[test]
fn trash_pages_stable_cursor_and_no_active_items_leak() -> Result<()> {
    let td = tempfile::tempdir()?;
    let mut lib = Library::open(td.path())?;
    let mut deleted = vec![];
    for i in 0..7 {
        let id = lib.create(&format!("item {i}"))?;
        if i % 2 == 0 {
            lib.delete(&id)?;
            deleted.push(id);
        }
    }
    deleted.sort();
    let mut cursor = None::<String>;
    let mut all = vec![];
    loop {
        let page = lib.list_deleted_page(cursor.as_deref(), 2)?;
        assert!(page.items.len() <= 2);
        all.extend(page.items.into_iter().map(|i| i.id));
        if page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    assert_eq!(all, deleted);
    assert!(lib.list_deleted_page(Some("not-an-id"), 2).is_err());
    assert!(lib.list_deleted_page(None, 0).is_err());
    assert_eq!(lib.list()?.len(), 3);
    Ok(())
}
