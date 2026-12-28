//! Genuine official Zotero 4 migration regression. The binary fixture is not
//! bundled. Fetch the pinned official GitHub test data blob as documented.
use anyhow::{Context, Result};
use litshop_core::Library;
use litshop_import::import_zotero;
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
#[test]
#[ignore = "run explicitly with LIT_ZOTERO4_FIXTURE_DB set to the official unpacked test database"]
fn genuine_zotero4_sqlite() -> Result<()> {
    let source = PathBuf::from(
        std::env::var_os("LIT_ZOTERO4_FIXTURE_DB").context("LIT_ZOTERO4_FIXTURE_DB required")?,
    );
    let before = Sha256::digest(fs::read(&source)?);
    let conn = Connection::open_with_flags(
        &source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    assert_eq!(
        conn.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, i64>(0))?,
        2
    );
    let expected_title:String=conn.query_row("SELECT v.value FROM itemData d JOIN fields f ON f.fieldID=d.fieldID JOIN itemDataValues v ON v.valueID=d.valueID WHERE d.itemID=1 AND f.fieldName='title'",[],|r|r.get(0))?;
    let expected_creator:String=conn.query_row("SELECT cd.lastName FROM creatorData cd JOIN creators c ON c.creatorDataID=cd.creatorDataID JOIN itemCreators ic ON ic.creatorID=c.creatorID WHERE ic.itemID=1",[],|r|r.get(0))?;
    let expected_note: String =
        conn.query_row("SELECT note FROM itemNotes WHERE sourceItemID=1", [], |r| {
            r.get(0)
        })?;
    drop(conn);
    let target = tempfile::tempdir()?;
    let mut lib = Library::open(target.path())?;
    let report = import_zotero(&mut lib, &source)?;
    assert_eq!(report.imported_units, 1);
    assert_eq!(report.notes, 1);
    let row = lib.list()?.pop().context("imported unit missing")?;
    let manifest = lib.load(&row.id)?;
    assert_eq!(manifest.title, expected_title);
    assert_eq!(manifest.metadata.creators, vec![expected_creator]);
    assert_eq!(manifest.notes.len(), 1);
    let migration: serde_json::Value =
        serde_json::from_str(&manifest.metadata.extra["zotero_metadata"])?;
    let source_note = migration["legacy_children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["source_kind"] == "note")
        .unwrap();
    assert_eq!(source_note["source_note_html"], expected_note);
    assert!(manifest.notes[0].document.is_some());
    lib.verify_unit(&row.id)?;
    let again = import_zotero(&mut lib, &source)?;
    assert_eq!(again.imported_units, 0);
    assert_eq!(again.skipped_units, 1);
    assert_eq!(before, Sha256::digest(fs::read(&source)?));
    println!("Official Zotero 4 database: 2 legacy records -> 1 native unit, child note and literal creator preserved; source SHA unchanged; idempotent");
    Ok(())
}
