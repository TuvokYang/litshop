//! Actual modern Zotero database created by the official application from
//! synthetic benchmark references. No user data, source application code or
//! source fixture database is embedded here.
use anyhow::{Context, Result};
use litshop_core::{identifier::normalize_doi, Library};
use litshop_import::import_zotero;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::PathBuf, time::Instant};
#[test]
#[ignore = "requires LIT_ZOTERO11_FIXTURE_DB from official isolated synthetic benchmark"]
fn official_zotero11_migration() -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LIT_ZOTERO11_FIXTURE_DB").context("LIT_ZOTERO11_FIXTURE_DB required")?,
    );
    verify_database(&path, 1000)
}
#[test]
#[ignore = "requires LIT_ZOTERO11_SCALE_FIXTURE_DB from external synthetic fixture generator; 10k native integrity verifies"]
fn derived_zotero11_10000_migration() -> Result<()> {
    let path = PathBuf::from(
        std::env::var_os("LIT_ZOTERO11_SCALE_FIXTURE_DB")
            .context("LIT_ZOTERO11_SCALE_FIXTURE_DB required")?,
    );
    verify_database(&path, 10_000)
}
fn verify_database(path: &std::path::Path, expected_count: usize) -> Result<()> {
    let sha = Sha256::digest(fs::read(path)?);
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let count = conn.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, usize>(0))?;
    assert_eq!(count, expected_count);
    assert_eq!(
        conn.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))?,
        "ok"
    );
    let mut s=conn.prepare("SELECT i.key,f.fieldName,v.value FROM items i JOIN itemData d ON d.itemID=i.itemID JOIN fields f ON f.fieldID=d.fieldID JOIN itemDataValues v ON v.valueID=d.valueID")?;
    let mut fields: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for row in s.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (key, field, value) = row?;
        fields.entry(key).or_default().insert(field, value);
    }
    drop(s);
    let mut creators: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut s=conn.prepare("SELECT i.key,c.firstName,c.lastName FROM items i JOIN itemCreators ic ON ic.itemID=i.itemID JOIN creators c ON c.creatorID=ic.creatorID ORDER BY i.itemID,ic.orderIndex")?;
    for row in s.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (k, g, f) = row?;
        creators
            .entry(k)
            .or_default()
            .push(format!("{g} {f}").trim().to_owned());
    }
    drop(s);
    drop(conn);
    let target = tempfile::tempdir()?;
    let mut lib = Library::open(target.path())?;
    let now = Instant::now();
    let report = import_zotero(&mut lib, &path)?;
    let elapsed = now.elapsed();
    assert_eq!(report.imported_units, count);
    assert_eq!(lib.list()?.len(), count);
    assert_eq!(report.notes, 0);
    assert_eq!(report.attachments, 0);
    assert!(report.diagnostics.is_empty());
    let mut verified = 0usize;
    for row in lib.list()? {
        let manifest = lib.load(&row.id)?;
        let provenance: Value = serde_json::from_str(&manifest.metadata.extra["zotero_source"])?;
        let key = provenance["key"]
            .as_str()
            .context("missing provenance source key")?;
        let expected = &fields[key];
        assert_eq!(manifest.title, expected["title"]);
        assert_eq!(
            manifest.metadata.creators,
            creators.get(key).cloned().unwrap_or_default()
        );
        let doi = expected.get("DOI").and_then(|v| normalize_doi(v));
        assert_eq!(manifest.metadata.doi, doi);
        if let Some(date) = expected.get("date") {
            assert_eq!(manifest.metadata.date.as_ref(), Some(date));
        }
        lib.verify_unit(&manifest.id)?;
        verified += 1;
    }
    assert_eq!(verified, count);
    let again = import_zotero(&mut lib, &path)?;
    assert_eq!(again.imported_units, 0);
    assert_eq!(again.skipped_units, count);
    assert_eq!(sha, Sha256::digest(fs::read(&path)?));
    println!("Zotero 11 genuine schema synthetic database: {verified} units individually verified, exact title/creator/date and canonical DOI; source unchanged, idempotent; migration {:.3}s. For 10000 case initial 1000 official app-authored and 9000 independently SQL-authored.",elapsed.as_secs_f64());
    Ok(())
}
