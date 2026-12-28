//! Actual modern SQLite schema from the official Zotero 11 synthetic benchmark
//! plus independently SQL-authored rich fixture rows (not UI-authored).
//! Generate with make_zotero11_rich_fixture.py against the pinned synthetic DB.
//! No original application code or user data is embedded.
use anyhow::{Context, Result};
use litshop_core::{collection_id_from_membership, collection_path_hint, Library};
use litshop_import::import_zotero;
use litshop_pdf::notes::NoteDocument;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

fn hash(p: &Path) -> Result<String> {
    Ok(hex::encode(Sha256::digest(fs::read(p)?)))
}
fn verify_source(root: &Path, expected: &Value) -> Result<()> {
    for (name, sha) in expected["source_hashes"].as_object().unwrap() {
        assert_eq!(hash(&root.join(name))?, sha.as_str().unwrap(), "{name}");
    }
    Ok(())
}

#[test]
#[ignore = "requires LIT_ZOTERO11_RICH_FIXTURE plus trusted LIT_PDFIUM_PATH"]
fn modern_rich_schema_complete_native_migration() -> Result<()> {
    let fixture = PathBuf::from(
        std::env::var_os("LIT_ZOTERO11_RICH_FIXTURE").context("fixture directory required")?,
    );
    let expected: Value = serde_json::from_slice(&fs::read(fixture.join("expected.json"))?)?;
    assert!(
        expected["origin"].as_str().unwrap().contains("synthetic")
            || expected["origin"]
                .as_str()
                .unwrap()
                .contains("SQL-authored")
    );
    let source = fixture.join("source");
    verify_source(&source, &expected)?;
    let conn = Connection::open_with_flags(
        source.join("zotero.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    assert_eq!(
        conn.query_row(
            "SELECT value FROM settings WHERE setting='client' AND key='lastVersion'",
            [],
            |r| r.get::<_, String>(0)
        )?,
        "11.0"
    );
    assert_eq!(
        conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    assert_eq!(
        conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get::<_, usize>(0)
        })?,
        0
    );
    drop(conn);

    let dest = tempfile::tempdir()?;
    let mut lib = Library::open(dest.path())?;
    let independent_collection =
        lib.create_collection(lib.organization()?.revision, "Research", None)?;
    let start = Instant::now();
    let report = import_zotero(&mut lib, &source)?;
    let elapsed = start.elapsed();
    assert_eq!(report.imported_units, 4);
    assert_eq!(report.imported_collections, 3);
    assert_eq!(report.attachments, 3);
    assert_eq!(report.notes, 2);
    assert_eq!(report.annotations, 2);
    assert_eq!(
        report.unresolved_annotation_geometry, 1,
        "two PDF annotations normalize; missing PDF anchor retained unresolved"
    );
    assert_eq!(report.skipped_deleted, 1);
    let linked_images = expected["linked_images"].as_bool().unwrap_or(false);
    assert_eq!(report.resolved_relations, if linked_images { 8 } else { 7 });
    assert_eq!(
        report.unresolved_relations,
        if linked_images { 6 } else { 5 }
    );

    let rows = lib.list()?;
    assert_eq!(rows.len(), 4);
    let mut rich = None;
    let mut group_unit = None;
    let mut personal_unit = None;
    for row in rows {
        let m = lib.load(&row.id)?;
        lib.verify_unit(&row.id)?;
        if m.title == "Same-key synthetic group article" {
            group_unit = Some(m.id.clone());
        }
        if m.title.starts_with("Deterministic Research Report 000002") {
            personal_unit = Some(m.id.clone());
        }
        if m.metadata.tags.contains(&"Manual Tag".to_owned()) {
            rich = Some(m);
        }
    }
    let m = rich.context("root rich unit missing")?;
    assert_eq!(m.metadata.tags, ["Automatic Tag", "Manual Tag"]);
    assert_eq!(m.attachments.len(), 3);
    assert_eq!(m.annotations.len(), 2);
    assert_eq!(m.notes.len(), 1);
    let pdf = m
        .attachments
        .iter()
        .find(|a| a.file_name.ends_with(".pdf"))
        .unwrap();
    assert_eq!(pdf.sha256, expected["pdf_sha256"].as_str().unwrap());
    let html = m
        .attachments
        .iter()
        .find(|a| a.file_name.ends_with(".html"))
        .unwrap();
    assert_eq!(html.sha256, expected["html_sha256"].as_str().unwrap());
    assert!(html
        .resources
        .iter()
        .any(|r| r.relative_path.ends_with("style.css")
            && r.sha256 == expected["css_sha256"].as_str().unwrap()));
    assert!(!html
        .resources
        .iter()
        .any(|r| r.relative_path.contains(".zotero")));
    for ann in &m.annotations {
        assert_eq!(ann.attachment_id, pdf.id);
        assert_eq!(ann.page, Some(0));
        assert_eq!(ann.anchor["geometry_status"], "normalized");
        assert_eq!(
            ann.anchor["coordinate_space"],
            "normalized-visible-top-left-v1"
        );
        let absolute = ann.anchor["position"]["rects"][0]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect::<Vec<_>>();
        let normalized = ann.anchor["rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .collect::<Vec<_>>();
        let expected = [
            absolute[0] / 612.0,
            1.0 - absolute[3] / 792.0,
            absolute[2] / 612.0,
            1.0 - absolute[1] / 792.0,
        ];
        for (actual, target) in normalized.into_iter().zip(expected) {
            assert!((actual - target).abs() < 0.002, "{actual} {target}");
        }
        assert_eq!(ann.anchor["authorName"], "Synthetic Author");
        assert_eq!(ann.anchor["commentNormalized"], "Own synthetic comment");
    }
    let meta: Value = serde_json::from_str(&m.metadata.extra["zotero_metadata"])?;
    // Original note HTML remains exact and may contain old URI identifiers;
    // native link metadata must not export them or misresolve their scope.
    for f in [
        "relations",
        "note_reference_links",
        "annotation_reference_links",
    ] {
        let text = meta[f].to_string();
        assert!(!text.contains("users/local/"));
        assert!(!text.contains("WRONGLOCAL"));
        assert!(!text.contains(&expected["group_scope_id"].to_string()));
        assert!(!text.contains(&expected["wrong_group_scope_id"].to_string()));
    }
    assert!(meta["tags"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "Automatic Tag" && t["automatic"] == true));
    let children = meta["legacy_children"].as_array().unwrap();
    let source_note = children
        .iter()
        .find(|x| x["source_key"] == "NOTE0001")
        .unwrap();
    assert_eq!(source_note["source_note_html"], expected["note"]);
    assert_eq!(source_note["note_projection"], "structured-inert-v1");
    assert!(m.notes[0].text.contains("Own synthetic note"));
    assert!(!m.notes[0].text.contains("<div"));
    let doc: NoteDocument = serde_json::from_value(
        lib.load_note_document(&m.id, &m.notes[0].id)?
            .context("typed note missing")?,
    )?;
    doc.validate()?;
    assert_eq!(doc.to_markdown()?, m.notes[0].text);
    let group_unit = group_unit.context("group unit missing")?;
    let personal_unit = personal_unit.context("personal unit missing")?;
    assert_ne!(group_unit, personal_unit);
    let native_refs = doc.references();
    assert_eq!(native_refs.len(), if linked_images { 4 } else { 3 });
    let styled_runs = doc.blocks.iter().flat_map(|b| match &b.content {
        litshop_pdf::notes::BlockContent::Paragraph { content } => content.as_slice(),
        _ => &[],
    });
    let mut verified_marked_refs = 0;
    for run in styled_runs {
        if let Some(source) = run.source_ref() {
            if source.label == "related" {
                assert!(run.marks().bold && run.marks().italic);
                verified_marked_refs += 1;
            }
            if source.label == "group reference" {
                assert!(run.marks().underline);
                verified_marked_refs += 1;
            }
        }
    }
    assert_eq!(verified_marked_refs, 2);

    let related = &native_refs
        .iter()
        .find(|(_, r)| r.label == "related")
        .unwrap()
        .1;
    assert_eq!(related.unit_id, personal_unit);
    let group_ref = &native_refs
        .iter()
        .find(|(_, r)| r.label == "group reference")
        .unwrap()
        .1;
    assert_eq!(group_ref.unit_id, group_unit);
    let annotation_ref = &native_refs
        .iter()
        .find(|(_, r)| r.label == "exact annotation")
        .unwrap()
        .1;
    assert_eq!(annotation_ref.unit_id, m.id);
    assert_eq!(
        annotation_ref.attachment_id.as_deref(),
        Some(pdf.id.as_str())
    );
    assert_eq!(annotation_ref.page, Some(1));
    assert!(annotation_ref.anchor.is_some());
    assert_eq!(
        annotation_ref.annotation_id.as_deref(),
        m.annotations
            .iter()
            .find(|a| a.anchor["source_key"] == "ANN00001")
            .map(|a| a.id.as_str())
    );
    assert!(m.notes[0].text.contains("wrong attachment"));
    assert!(m.notes[0].text.contains("wrong account"));
    assert!(!m.notes[0].text.contains("zotero://"));
    assert!(meta["note_reference_links"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["projection"]["label"] == "wrong attachment"
            && l["native_target"]["status"] == "missing_target"));
    assert!(meta["note_reference_links"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["projection"]["label"] == "wrong account"
            && l["native_target"]["status"] == "unresolved_source_scope_or_locator"));
    assert_eq!(
        meta["annotation_reference_links"][0]["relations"][0]["native_target"]["unit_id"],
        group_unit
    );

    assert_eq!(m.notes[0].resources.len(), 1);
    assert_eq!(m.notes[0].resources[0].resource_id, "IMG00001");
    assert_eq!(
        m.notes[0].resources[0].sha256,
        expected["image_sha256"].as_str().unwrap()
    );
    assert!(m.notes[0].text.contains("lit-resource:IMG00001"));
    if linked_images {
        let images = doc
            .blocks
            .iter()
            .filter_map(|block| match &block.content {
                litshop_pdf::notes::BlockContent::Image {
                    resource_id,
                    alt,
                    source,
                } => Some((resource_id, alt, source)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(images.len(), 2);
        let exact = images
            .iter()
            .find(|(_, alt, _)| *alt == "Synthetic figure")
            .unwrap();
        assert_eq!(exact.0, "IMG00001");
        let source = exact.2.as_ref().context("exact image provenance missing")?;
        assert_eq!(source.unit_id, m.id);
        assert_eq!(source.attachment_id.as_deref(), Some(pdf.id.as_str()));
        assert_eq!(source.annotation_id, annotation_ref.annotation_id);
        assert_eq!(source.anchor, annotation_ref.anchor);
        assert_eq!(source.page, Some(1));
        assert!(images
            .iter()
            .find(|(_, alt, _)| *alt == "Wrong attachment figure")
            .unwrap()
            .2
            .is_none());
        assert!(meta["note_reference_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["projection"]["label"] == "Synthetic figure"
                && l["projection_status"] == "native_image_reference"));
        assert!(meta["note_reference_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["projection"]["label"] == "Wrong attachment figure"
                && l["native_target"]["status"] == "missing_target"));
        println!("Actual linked local image pixels retained, exact PDF annotation SourceLink resolved, wrong attachment image stays inert");
    }

    assert!(children.iter().any(|x| x["source_key"] == "LINKURL1"
        && x["attachment"]["status"] == "link_only"
        && x["attachment"]["url"] == "https://example.invalid/synthetic-link"));
    assert!(meta["unresolved_annotations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["source_key"] == "ANN00003" && x["attachment_missing"] == true));
    let collection_id =
        collection_id_from_membership(&m.metadata.collections[0]).context("native membership")?;
    let native_path = lib.collection_path(collection_id)?;
    assert!(native_path.ends_with("/Methods"));
    assert_eq!(
        collection_path_hint(&m.metadata, collection_id),
        Some(native_path.as_str())
    );
    assert_eq!(lib.collection_members(collection_id)?.len(), 1);
    let org = lib.organization()?;
    assert_eq!(org.collections.len(), 4);
    assert!(org
        .collections
        .iter()
        .any(|x| x.id == independent_collection && x.name == "Research"));
    let parent = org
        .collections
        .iter()
        .find(|x| x.name.starts_with("Research [Zotero"))
        .unwrap();
    let empty = org
        .collections
        .iter()
        .find(|x| x.name == "Empty folder")
        .unwrap();
    assert_eq!(empty.parent_id.as_deref(), Some(parent.id.as_str()));
    // User's later rename/deletion must survive a retry, with no new native IDs.
    lib.rename_collection(org.revision, &parent.id, "Renamed research")?;
    lib.delete_collection(lib.organization()?.revision, &empty.id)?;
    let org_before = lib.organization()?;
    // A user edit after initial native citation projection must survive reimport.
    let previous_doc_revision = doc.revision;
    let edited = doc.apply(
        previous_doc_revision,
        &[litshop_pdf::notes::NoteOperation::Insert {
            after: doc.blocks.last().map(|b| b.id),
            block: litshop_pdf::notes::NoteBlock::paragraph("User's later explicit edit"),
        }],
    )?;
    let edit_markdown = edited.to_markdown()?;
    lib.update_structured_note(
        &m.id,
        &m.notes[0].id,
        previous_doc_revision,
        &serde_json::to_value(&edited)?,
        &edit_markdown,
        &[],
    )?;
    let edited_digest = lib.load(&m.id)?.notes[0]
        .document
        .as_ref()
        .unwrap()
        .sha256
        .clone();
    let repeat = import_zotero(&mut lib, &source)?;
    assert_eq!(repeat.imported_units, 0);
    assert_eq!(repeat.skipped_units, 4);
    assert_eq!(repeat.imported_collections, 0);
    assert_eq!(lib.organization()?, org_before);
    assert_eq!(
        lib.collection_path(collection_id)?,
        "Renamed research/Methods"
    );
    lib.verify_unit(&m.id)?;
    let m = lib.load(&m.id)?;
    assert_eq!(m.notes[0].document.as_ref().unwrap().sha256, edited_digest);
    // The immutable document SHA is exact above. Compare the actual typed
    // f32 geometry after JSON parsing (generic Value's f64 decimal parser can
    // differ by one ULP without changing either bytes or typed coordinates).
    let restored_doc: NoteDocument =
        serde_json::from_value(lib.load_note_document(&m.id, &m.notes[0].id)?.unwrap())?;
    assert_eq!(restored_doc, edited);
    assert!(m.notes[0].text.contains("User's later explicit edit"));

    let archive = dest.path().join("independent.lit");
    lib.export_lit(&m.id, &archive)?;
    let recovered = tempfile::tempdir()?;
    let mut recovery = Library::open(recovered.path())?;
    let id = recovery.import_lit(&archive)?;
    recovery.rebuild_index()?;
    recovery.verify_unit(&id)?;
    let restored = recovery.load(&id)?;
    assert_eq!(restored.attachments, m.attachments);
    assert_eq!(restored.annotations, m.annotations);
    assert_eq!(restored.notes, m.notes);
    assert!(collection_path_hint(&restored.metadata, collection_id).is_some());
    verify_source(&source, &expected)?;
    println!("Actual Zotero11 schema rich migration: 4 units, 3 native collection definitions incl empty, 3 exact attachments, 2 structured notes incl exact local embedded image, 2 normalized PDF anchors, 1 missing anchor retained, {} scoped resolved + {} unresolved references, {} native typed references incl combined marks, wrong account/group/attachment rejected, user edit preserved; original hashes unchanged, reimport idempotent and .lit recovery verified, {:.3}s",report.resolved_relations,report.unresolved_relations,if linked_images{4}else{3},elapsed.as_secs_f64());
    Ok(())
}
