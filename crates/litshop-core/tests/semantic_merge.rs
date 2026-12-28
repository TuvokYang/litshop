use anyhow::Result;
use litshop_core::{
    inspect_unit_head, unit_inventory_digest, AnnotationInput, Library, Metadata, UnitConflictKind,
    UnitMergeChoice,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::Path};
use tempfile::tempdir;
use uuid::Uuid;

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn block(id: &str, text: &str) -> Value {
    json!({"id":id,"content":{"kind":"paragraph","content":[{"kind":"text","text":text}]}})
}
fn document(note: &str, revision: u64, blocks: Vec<Value>) -> Value {
    json!({"format_version":1,"note_id":note,"revision":revision,"title":"Research","blocks":blocks})
}
fn annotation(attachment: &str, text: &str, comment: &str, color: &str) -> AnnotationInput {
    AnnotationInput {
        attachment_id: attachment.into(),
        kind: "highlight".into(),
        text: text.into(),
        comment: comment.into(),
        page: Some(1),
        timestamp_ms: None,
        anchor: json!({"x":0.2}),
        color: Some(color.into()),
    }
}
fn fork(local: &Library, id: &str, base: &Path, remote_root: &Path) -> Result<Library> {
    local.export_unit_directory(id, base)?;
    let mut remote = Library::open(remote_root)?;
    remote.recover_unit_expected(base, id)?;
    Ok(remote)
}
fn pdf_fixture(path: &Path) -> Result<()> {
    fs::write(path, b"%PDF-1.7\nimmutable source bytes")?;
    Ok(())
}

#[test]
fn independent_field_block_annotation_merges_and_archive_roundtrip() -> Result<()> {
    let t = tempdir()?;
    let mut local = Library::open(t.path().join("local"))?;
    let unit = local.create_with_metadata(
        "Original",
        Metadata {
            tags: vec!["base".into()],
            doi: Some("10.1/base".into()),
            ..Default::default()
        },
    )?;
    let pdf = t.path().join("source.pdf");
    pdf_fixture(&pdf)?;
    local.add_attachment(&unit, &pdf)?;
    let attachment = local.load(&unit)?.attachments[0].id.clone();
    local.add_annotation(
        &unit,
        annotation(&attachment, "quote", "base comment", "yellow"),
    )?;
    let ann = local.load(&unit)?.annotations[0].id.clone();
    let note = id();
    let a = id();
    let b = id();
    let lnew = id();
    let rnew = id();
    local.add_structured_note(
        &unit,
        &document(
            &note,
            1,
            vec![block(&a, "base first"), block(&b, "base second")],
        ),
        "base first\nbase second",
        &[],
    )?;
    let mut remote = fork(
        &local,
        &unit,
        &t.path().join("base"),
        &t.path().join("remote"),
    )?;
    let base_revision = local.load(&unit)?.revision;
    local.set_title(&unit, "Local title")?;
    let mut lm = local.load(&unit)?.metadata;
    lm.tags.push("local tag".into());
    local.set_metadata(&unit, lm)?;
    let mut rm = remote.load(&unit)?.metadata;
    rm.tags.push("remote tag".into());
    rm.doi = Some("10.1/remote".into());
    remote.set_metadata(&unit, rm)?;
    local.update_structured_note(
        &unit,
        &note,
        1,
        &document(
            &note,
            2,
            vec![
                block(&a, "local first"),
                block(&lnew, "local inserted"),
                block(&b, "base second"),
            ],
        ),
        "local",
        &[],
    )?;
    remote.update_structured_note(
        &unit,
        &note,
        1,
        &document(
            &note,
            2,
            vec![
                block(&a, "base first"),
                block(&rnew, "remote inserted"),
                block(&b, "remote second"),
            ],
        ),
        "remote",
        &[],
    )?;
    local.update_annotation(
        &unit,
        &ann,
        annotation(&attachment, "quote", "base comment", "green"),
    )?;
    remote.update_annotation(
        &unit,
        &ann,
        annotation(&attachment, "quote", "remote comment", "yellow"),
    )?;
    let remote_manifest = remote.load(&unit)?;
    let staged = t.path().join("incoming");
    remote.export_unit_directory(&unit, &staged)?;
    assert_eq!(inspect_unit_head(&staged)?, remote_manifest);
    let preview = local.preview_unit_merge(&unit, &staged)?;
    assert_eq!(preview.base_revision, base_revision);
    assert!(preview.conflicts.is_empty(), "{:?}", preview.conflicts);
    let result = local.merge_unit(&preview, &staged, &BTreeMap::new())?;
    let merged = local.load(&unit)?;
    assert_eq!(merged.title, "Local title");
    assert_eq!(merged.metadata.doi.as_deref(), Some("10.1/remote"));
    assert!(
        merged.metadata.tags.contains(&"local tag".into())
            && merged.metadata.tags.contains(&"remote tag".into())
    );
    assert_eq!(merged.annotations[0].color.as_deref(), Some("green"));
    assert_eq!(merged.annotations[0].comment, "remote comment");
    let typed = local.load_note_document(&unit, &note)?.unwrap();
    assert_eq!(typed["revision"], json!(3));
    assert_eq!(typed["blocks"].as_array().unwrap().len(), 4);
    let text = &merged.notes[0].text;
    assert!(
        text.contains("local first")
            && text.contains("remote second")
            && text.contains("local inserted")
            && text.contains("remote inserted")
    );
    assert_eq!(
        fs::read(local.verified_attachment_path(&unit, &attachment)?)?,
        fs::read(&pdf)?
    );
    let expected_remote = remote.unit_inventory(&unit, true)?;
    let digest = unit_inventory_digest(&expected_remote.files)?;
    assert_eq!(result.remote_inventory_sha256, digest);
    local.verify_merge_provenance_inventory(
        &unit,
        &result.remote_manifest_sha256,
        Some(&digest),
    )?;
    assert!(local
        .verify_merge_provenance_inventory(
            &unit,
            &result.remote_manifest_sha256,
            Some(&"0".repeat(64))
        )
        .is_err());
    assert!(local
        .verify_merge_provenance(&unit, &"1".repeat(64))
        .is_err());
    // The complete archived branch can be recovered as its own independent .lit.
    let archive = t.path().join("remote-branch.lit");
    local.export_merge_branch(&unit, &digest, &archive)?;
    let mut archived = Library::open(t.path().join("archived"))?;
    archived.import_lit(&archive)?;
    assert_eq!(archived.load(&unit)?, remote_manifest);
    // The merged unit's archive and ancestry survive .lit export/import and library snapshot.
    let lit = t.path().join("merged.lit");
    local.export_lit(&unit, &lit)?;
    let mut restored = Library::open(t.path().join("restored"))?;
    restored.import_lit(&lit)?;
    assert_eq!(restored.load(&unit)?, merged);
    restored.verify_merge_provenance_inventory(
        &unit,
        &result.remote_manifest_sha256,
        Some(&digest),
    )?;
    let backup = t.path().join("backup");
    local.export_library_snapshot(&backup)?;
    let backup_restored = t.path().join("backup-restored");
    Library::restore_snapshot_new(&backup, &backup_restored)?;
    let recovered = Library::open(&backup_restored)?;
    recovered.verify_merge_provenance(&unit, &result.remote_manifest_sha256)?;
    Ok(())
}

#[test]
fn overlapping_edit_delete_conflicts_require_all_explicit_choices_and_reject_stale_preview(
) -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("local"))?;
    let unit = l.create("Base")?;
    let pdf = t.path().join("source.pdf");
    pdf_fixture(&pdf)?;
    l.add_attachment(&unit, &pdf)?;
    let a = l.load(&unit)?.attachments[0].id.clone();
    l.add_annotation(&unit, annotation(&a, "base", "base", "yellow"))?;
    let ann = l.load(&unit)?.annotations[0].id.clone();
    l.add_note(&unit, "plain base")?;
    let plain = l.load(&unit)?.notes[0].id.clone();
    let note = id();
    let block_id = id();
    l.add_structured_note(
        &unit,
        &document(&note, 1, vec![block(&block_id, "base block")]),
        "base block",
        &[],
    )?;
    let mut r = fork(&l, &unit, &t.path().join("base"), &t.path().join("remote"))?;
    l.set_title(&unit, "local title")?;
    r.set_title(&unit, "remote title")?;
    l.remove_annotation(&unit, &ann)?;
    r.update_annotation(
        &unit,
        &ann,
        annotation(&a, "remote edit", "comment", "blue"),
    )?;
    l.remove_note(&unit, &plain)?;
    r.update_note(&unit, &plain, "remote plain")?;
    l.update_structured_note(
        &unit,
        &note,
        1,
        &document(&note, 2, vec![block(&block_id, "local block")]),
        "local block",
        &[],
    )?;
    r.update_structured_note(
        &unit,
        &note,
        1,
        &document(&note, 2, vec![block(&block_id, "remote block")]),
        "remote block",
        &[],
    )?;
    let incoming = t.path().join("incoming");
    r.export_unit_directory(&unit, &incoming)?;
    let p = l.preview_unit_merge(&unit, &incoming)?;
    assert!(p.conflicts.iter().any(|c| c.id == "title"));
    assert!(
        p.conflicts
            .iter()
            .any(|c| c.id == format!("annotation/{ann}")
                && c.kind == UnitConflictKind::DeletionVsEdit)
    );
    assert!(p
        .conflicts
        .iter()
        .any(|c| c.id == format!("note/{plain}") && c.kind == UnitConflictKind::DeletionVsEdit));
    assert!(p
        .conflicts
        .iter()
        .any(|c| c.id == format!("note/{note}/block/{block_id}")));
    let before = l.load(&unit)?;
    assert!(l.merge_unit(&p, &incoming, &BTreeMap::new()).is_err());
    assert_eq!(l.load(&unit)?, before);
    let mut choices = p
        .conflicts
        .iter()
        .map(|c| (c.id.clone(), UnitMergeChoice::Remote))
        .collect::<BTreeMap<_, _>>();
    choices.insert("extra".into(), UnitMergeChoice::Local);
    assert!(l.merge_unit(&p, &incoming, &choices).is_err());
    choices.remove("extra");
    l.set_title(&unit, "newer local title")?;
    assert!(
        l.merge_unit(&p, &incoming, &choices).is_err(),
        "stale approval rejected"
    );
    let fresh = l.preview_unit_merge(&unit, &incoming)?;
    let mut choices = fresh
        .conflicts
        .iter()
        .map(|c| (c.id.clone(), UnitMergeChoice::Remote))
        .collect::<BTreeMap<_, _>>();
    choices.insert("title".into(), UnitMergeChoice::Local);
    choices.insert(format!("note/{plain}"), UnitMergeChoice::Base);
    choices.insert(
        format!("note/{note}/block/{block_id}"),
        UnitMergeChoice::Local,
    );
    l.merge_unit(&fresh, &incoming, &choices)?;
    let merged = l.load(&unit)?;
    assert_eq!(merged.title, "newer local title");
    assert_eq!(merged.annotations[0].text, "remote edit");
    assert_eq!(
        merged.notes.iter().find(|n| n.id == plain).unwrap().text,
        "plain base"
    );
    assert_eq!(
        l.load_note_document(&unit, &note)?.unwrap()["blocks"][0]["content"]["content"][0]["text"],
        json!("local block")
    );
    l.verify_unit(&unit)?;
    Ok(())
}

#[test]
fn deletion_vs_edit_and_attachment_dependency_never_silently_drop_content() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("local"))?;
    let unit = l.create("Base")?;
    let mut r = fork(&l, &unit, &t.path().join("base"), &t.path().join("remote"))?;
    l.delete(&unit)?;
    r.add_note(&unit, "remote important note")?;
    let incoming = t.path().join("incoming");
    r.export_unit_directory(&unit, &incoming)?;
    let p = l.preview_unit_merge(&unit, &incoming)?;
    assert_eq!(p.conflicts.len(), 1);
    assert_eq!(p.conflicts[0].id, "unit/deletion");
    let result = l.merge_unit(
        &p,
        &incoming,
        &BTreeMap::from([("unit/deletion".into(), UnitMergeChoice::Local)]),
    )?;
    assert!(result.deleted && l.load(&unit)?.deleted);
    assert!(l.list()?.is_empty());
    assert_eq!(l.list_unit_ids()?, vec![unit.clone()]);
    let branch = t.path().join("preserved-remote.lit");
    l.export_merge_branch(&unit, &result.remote_inventory_sha256, &branch)?;
    let mut preserved = Library::open(t.path().join("preserved"))?;
    preserved.import_lit(&branch)?;
    assert_eq!(
        preserved.load(&unit)?.notes[0].text,
        "remote important note"
    );
    // Dependency conflict: local deletes attachment, remote adds an annotation anchored to it.
    let item = l.create("Attachment case")?;
    let pdf = t.path().join("source.pdf");
    pdf_fixture(&pdf)?;
    l.add_attachment(&item, &pdf)?;
    let aid = l.load(&item)?.attachments[0].id.clone();
    let mut r2 = fork(
        &l,
        &item,
        &t.path().join("base2"),
        &t.path().join("remote2"),
    )?;
    l.remove_attachment(&item, &aid, false)?;
    r2.add_annotation(&item, annotation(&aid, "anchored", "keep", "yellow"))?;
    let incoming2 = t.path().join("incoming2");
    r2.export_unit_directory(&item, &incoming2)?;
    let p2 = l.preview_unit_merge(&item, &incoming2)?;
    assert_eq!(p2.conflicts.len(), 1);
    assert_eq!(p2.conflicts[0].kind, UnitConflictKind::Dependency);
    l.merge_unit(
        &p2,
        &incoming2,
        &BTreeMap::from([("unit/dependencies".into(), UnitMergeChoice::Remote)]),
    )?;
    let m = l.load(&item)?;
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.annotations[0].attachment_id, aid);
    Ok(())
}

#[test]
fn independent_block_order_conflict_keeps_all_blocks_and_repeated_remote_ancestry() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("local"))?;
    let unit = l.create("Base")?;
    let note = id();
    let a = id();
    let b = id();
    let c = id();
    let extra = id();
    l.add_structured_note(
        &unit,
        &document(
            &note,
            1,
            vec![block(&a, "A"), block(&b, "B"), block(&c, "C")],
        ),
        "A B C",
        &[],
    )?;
    let mut r = fork(&l, &unit, &t.path().join("base"), &t.path().join("remote"))?;
    l.update_structured_note(
        &unit,
        &note,
        1,
        &document(
            &note,
            2,
            vec![block(&b, "B"), block(&a, "A"), block(&c, "C")],
        ),
        "B A C",
        &[],
    )?;
    r.update_structured_note(
        &unit,
        &note,
        1,
        &document(
            &note,
            2,
            vec![
                block(&a, "A"),
                block(&c, "C"),
                block(&extra, "Extra"),
                block(&b, "B"),
            ],
        ),
        "A C Extra B",
        &[],
    )?;
    let incoming = t.path().join("incoming");
    r.export_unit_directory(&unit, &incoming)?;
    let p = l.preview_unit_merge(&unit, &incoming)?;
    assert!(p
        .conflicts
        .iter()
        .any(|c| c.id == format!("note/{note}/order") && c.kind == UnitConflictKind::BlockOrder));
    let choices = p
        .conflicts
        .iter()
        .map(|c| (c.id.clone(), UnitMergeChoice::Local))
        .collect();
    let first = l.merge_unit(&p, &incoming, &choices)?;
    let typed = l.load_note_document(&unit, &note)?.unwrap();
    let ids = typed["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[0], b);
    assert!(ids.contains(&extra.as_str()));
    // Remote moves forward from its previous archived head; that exact SHA is a
    // valid later common ancestor, despite different local/remote revision numbers.
    let mut lm = l.load(&unit)?.metadata;
    lm.tags.push("local later".into());
    l.set_metadata(&unit, lm)?;
    let mut rm = r.load(&unit)?.metadata;
    rm.tags.push("remote later".into());
    r.set_metadata(&unit, rm)?;
    let second_dir = t.path().join("incoming2");
    r.export_unit_directory(&unit, &second_dir)?;
    let p2 = l.preview_unit_merge(&unit, &second_dir)?;
    assert_eq!(p2.base_sha256, first.remote_manifest_sha256);
    assert!(p2.conflicts.is_empty());
    let second = l.merge_unit(&p2, &second_dir, &BTreeMap::new())?;
    let m = l.load(&unit)?;
    assert_eq!(m.merge_branches.len(), 2);
    assert!(
        m.metadata.tags.contains(&"local later".into())
            && m.metadata.tags.contains(&"remote later".into())
    );
    l.verify_merge_provenance(&unit, &first.remote_manifest_sha256)?;
    l.verify_merge_provenance(&unit, &second.remote_manifest_sha256)?;
    Ok(())
}

#[test]
fn unrelated_or_tampered_remote_history_fails_closed() -> Result<()> {
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("local"))?;
    let unit = l.create("base")?;
    let mut r = fork(&l, &unit, &t.path().join("base"), &t.path().join("remote"))?;
    l.set_title(&unit, "local branch")?;
    r.set_title(&unit, "remote branch")?;
    let incoming = t.path().join("incoming");
    r.export_unit_directory(&unit, &incoming)?;
    let path = incoming.join("revisions/00000000000000000001/manifest.json");
    let mut modified: Value = serde_json::from_slice(&fs::read(&path)?)?;
    modified["title"] = json!("unrelated first revision");
    fs::write(&path, serde_json::to_vec_pretty(&modified)?)?;
    let original = l.load(&unit)?;
    assert!(l.preview_unit_merge(&unit, &incoming).is_err());
    assert_eq!(l.load(&unit)?, original);
    Ok(())
}

#[test]
fn authoritative_ocr_correction_conflicts_and_reset_survive_semantic_merge() -> Result<()> {
    use litshop_core::{ocr_corrections::CORRECTED_EXTRACTOR, PageText};
    use sha2::{Digest, Sha256};
    let t = tempdir()?;
    let mut l = Library::open(t.path().join("local"))?;
    let unit = l.create("OCR research")?;
    let pdf = t.path().join("scan.pdf");
    pdf_fixture(&pdf)?;
    l.add_attachment(&unit, &pdf)?;
    let a = l.load(&unit)?.attachments[0].clone();
    let machine = "machine text";
    let machine_hash = hex::encode(Sha256::digest(machine.as_bytes()));
    l.store_page_text(
        &unit,
        &PageText {
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            page: 1,
            text: machine.into(),
            extractor: "test-ocr".into(),
        },
    )?;
    let corrected = |text: &str, rev: u64| PageText {
        attachment_id: a.id.clone(),
        attachment_version: a.version,
        page: 1,
        text: text.into(),
        extractor: format!("{CORRECTED_EXTRACTOR}{}:{machine_hash}:{rev}", a.sha256),
    };
    l.store_page_text(&unit, &corrected("base correction", 1))?;
    let mut r = fork(&l, &unit, &t.path().join("base"), &t.path().join("remote"))?;
    l.store_page_text(&unit, &corrected("local correction", 2))?;
    r.store_page_text(&unit, &corrected("remote correction", 2))?;
    let incoming = t.path().join("incoming");
    r.export_unit_directory(&unit, &incoming)?;
    let p = l.preview_unit_merge(&unit, &incoming)?;
    let key = format!("ocr-correction/{}/v{}/p1", a.id, a.version);
    assert!(p.conflicts.iter().any(|c| c.id == key));
    l.merge_unit(
        &p,
        &incoming,
        &BTreeMap::from([(key.clone(), UnitMergeChoice::Remote)]),
    )?;
    let m = l.load(&unit)?;
    assert_eq!(m.ocr_corrections[0].revision, 3);
    assert_eq!(m.ocr_corrections[0].corrected_text, "remote correction");
    assert_eq!(l.search("remote correction")?[0].id, unit);
    assert!(l
        .store_page_text(&unit, &corrected("stale pending correction", 3))
        .is_err());
    let mut r2 = fork(
        &l,
        &unit,
        &t.path().join("base2"),
        &t.path().join("remote2"),
    )?;
    l.reset_ocr_correction(&unit, &a.id, a.version, 1, 3)?;
    r2.store_page_text(&unit, &corrected("remote after reset", 4))?;
    let incoming2 = t.path().join("incoming2");
    r2.export_unit_directory(&unit, &incoming2)?;
    let p2 = l.preview_unit_merge(&unit, &incoming2)?;
    assert!(p2
        .conflicts
        .iter()
        .any(|c| c.id == key && c.kind == UnitConflictKind::DeletionVsEdit));
    l.merge_unit(
        &p2,
        &incoming2,
        &BTreeMap::from([(key, UnitMergeChoice::Local)]),
    )?;
    assert!(l.load(&unit)?.ocr_corrections.is_empty());
    assert!(!l
        .page_text(&unit, &a.id, a.version)?
        .iter()
        .any(|p| p.extractor.starts_with(CORRECTED_EXTRACTOR)));
    l.verify_unit(&unit)?;
    Ok(())
}
