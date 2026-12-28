//! Data-only official Zotero test export fixtures, not bundled. See provenance
//! document for exact GitHub blob IDs and SHA256 values.
use anyhow::{Context, Result};
use litshop_capture::import_bibliography;
use litshop_core::Library;
use serde_json::Value;
use std::{fs, path::PathBuf};
#[test]
#[ignore = "requires LIT_GENUINE_FORMAT_FIXTURES directory with official source data exports"]
fn genuine_mods_ris_rdf_citavi() -> Result<()> {
    let source = PathBuf::from(
        std::env::var_os("LIT_GENUINE_FORMAT_FIXTURES").context("fixture directory required")?,
    );
    let target = tempfile::tempdir()?;
    let mut lib = Library::open(target.path())?;
    let ris = import_bibliography(&mut lib, &source.join("book_and_child_note.ris"))?;
    assert_eq!(ris.len(), 1);
    let m = lib.load(&ris[0])?;
    assert_eq!(m.title, "Parent");
    assert_eq!(m.notes.len(), 1);
    assert_eq!(m.notes[0].text, "<p>Child</p>");
    let mods = import_bibliography(&mut lib, &source.join("mods.xml"))?;
    assert_eq!(mods.len(), 1);
    let m = lib.load(&mods[0])?;
    assert_eq!(m.title, "Test");
    assert_eq!(m.metadata.item_type.as_deref(), Some("article-journal"));
    let rdf = import_bibliography(&mut lib, &source.join("zotero_rdf.xml"))?;
    assert_eq!(rdf.len(), 2);
    let a = lib.load(&rdf[0])?;
    let b = lib.load(&rdf[1])?;
    assert_eq!(a.notes.len(), 2);
    assert_eq!(a.notes[0].text, "C");
    assert_eq!(a.notes[1].text, "D");
    let relations: Vec<Value> = serde_json::from_str(&a.metadata.extra["rdf_relations"])?;
    assert!(relations.iter().any(|r| r["native_unit_id"] == b.id));
    assert!(relations
        .iter()
        .any(|r| r.get("native_note_id").is_some() && r.get("native_from_note_id").is_some()));
    let cite = import_bibliography(&mut lib, &source.join("citavi-test-project.ctv6"))?;
    assert!(!cite.is_empty());
    let mut refs = 0;
    let mut note_count = 0;
    for id in cite {
        let m = lib.load(&id)?;
        note_count += m.notes.len();
        if m.metadata.extra.contains_key("citavi_source_key") {
            refs += 1;
            assert!(!m.metadata.creators.is_empty());
            assert_eq!(m.attachments.len(), 0);
            assert_eq!(m.metadata.extra["citavi_unresolved_locations"], "1");
            let items: Vec<Value> =
                serde_json::from_str(&m.metadata.extra["citavi_knowledge_items"])?;
            let unresolved: Vec<Value> =
                serde_json::from_str(&m.metadata.extra["citavi_unresolved_annotations"])?;
            assert_eq!(items.len(), 5);
            assert_eq!(
                items
                    .iter()
                    .filter(|v| v.get("native_note_id").is_some())
                    .count(),
                4
            );
            assert_eq!(unresolved.len(), 5);
            assert!(m.annotations.is_empty());
        }
    }
    assert_eq!(refs, 1);
    assert!(note_count >= 3);
    for id in lib.list()?.into_iter().map(|i| i.id) {
        lib.verify_unit(&id)?;
    }
    println!("Official data exports: RIS child note; MODS genre/title; RDF two units, linked child notes and native relations; Citavi one reference, {note_count} knowledge notes, unresolved location; all units verified");
    // Source fixture bytes remain present; no source manager or remote account required.
    assert!(fs::metadata(source.join("citavi-test-project.ctv6"))?.len() > 0);
    Ok(())
}
