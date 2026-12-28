//! Official modern schema copy with independent, schema-validated synthetic item types.
use anyhow::{Context, Result};
use litshop_core::Library;
use litshop_import::import_zotero;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
#[test]
#[ignore = "requires LIT_ZOTERO11_TYPES_FIXTURE from make_zotero11_type_fixture.py"]
fn official_schema_multi_type_metadata() -> Result<()> {
    let root =
        PathBuf::from(std::env::var_os("LIT_ZOTERO11_TYPES_FIXTURE").context("fixture required")?);
    let expected: Value = serde_json::from_slice(&fs::read(root.join("expected.json"))?)?;
    let source = root.join("source");
    let db = source.join("zotero.sqlite");
    let before = hex::encode(Sha256::digest(fs::read(&db)?));
    assert_eq!(before, expected["source_sha256"].as_str().unwrap());
    let rows = expected["items"].as_array().unwrap();
    let temp = tempfile::tempdir()?;
    let mut lib = Library::open(temp.path())?;
    let report = import_zotero(&mut lib, &source)?;
    assert_eq!(report.imported_units, rows.len());
    for native in lib.list()? {
        let m = lib.load(&native.id)?;
        let md = &m.metadata;
        let provenance: Value = serde_json::from_str(&md.extra["zotero_source"])?;
        let row = rows.iter().find(|r| r["key"] == provenance["key"]).unwrap();
        assert_eq!(md.item_type.as_deref(), row["kind"].as_str());
        for (k, v) in row["fields"].as_object().unwrap() {
            assert_eq!(md.extra[k], v.as_str().unwrap(), "{} {k}", row["kind"]);
        }
        let meta: Value = serde_json::from_str(&md.extra["zotero_metadata"])?;
        let original = meta["creators"].as_array().unwrap();
        let creators = row["creators"].as_array().unwrap();
        assert_eq!(original.len(), creators.len());
        for (a, b) in original.iter().zip(creators) {
            assert_eq!(a["role"], b[0]);
            assert_eq!(a["given"], b[1]);
            assert_eq!(a["family"], b[2]);
            assert_eq!(a["literal_name"], b[3]);
        }
        if let Some(key) = match row["kind"].as_str() {
            Some("case") => Some("dateDecided"),
            Some("patent") => Some("issueDate"),
            Some("statute") => Some("dateEnacted"),
            _ => None,
        } {
            assert_eq!(md.date.as_deref(), row["fields"][key].as_str());
            let aliases: Value = serde_json::from_str(&md.extra["zotero_base_fields"])?;
            assert_eq!(aliases["date"], key);
        }
        if matches!(
            row["kind"].as_str(),
            Some("case" | "statute" | "conferencePaper" | "forumPost" | "podcast")
        ) {
            assert_eq!(
                md.publication.as_deref(),
                row["expected_csl"]["container-title"].as_str()
            );
            assert_eq!(
                md.extra["zotero_native_publication_field"],
                "container-title"
            );
        }
        if matches!(
            row["kind"].as_str(),
            Some("thesis" | "report" | "dataset" | "film" | "computerProgram")
        ) {
            assert_eq!(
                md.publication.as_deref(),
                row["expected_csl"]["publisher"].as_str()
            );
            assert_eq!(md.extra["zotero_native_publication_field"], "publisher");
        }
        lib.verify_unit(&native.id)?;
    }
    let again = import_zotero(&mut lib, &source)?;
    assert_eq!(again.skipped_units, rows.len());
    assert_eq!(again.imported_units, 0);
    assert_eq!(hex::encode(Sha256::digest(fs::read(&db)?)), before);
    println!("Actual official Zotero11 schema, {} synthetic typed records: exact original field values and creator roles, native date/publication alias values, per-unit verifies, idempotent and source bytes unchanged",rows.len());
    Ok(())
}
