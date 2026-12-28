use anyhow::Result;
use litshop_core::{Library, PageText};
use std::fs;

#[test]
fn consolidated_derived_pdf_cache_replaces_legacy_json_and_rebuilds_index() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("lib");
    let source = tmp.path().join("source.pdf");
    fs::write(&source, b"%PDF-1.4\n% synthetic indexing fixture\n%%EOF\n")?;
    let mut lib = Library::open(&root)?;
    let mut units = Vec::new();
    for name in ["One", "Two", "Legacy"] {
        let id = lib.create(name)?;
        lib.add_attachment(&id, &source)?;
        let a = lib.load(&id)?.attachments[0].clone();
        units.push((id, a));
    }
    let page = |a: &litshop_core::Attachment, text: &str| PageText {
        attachment_id: a.id.clone(),
        attachment_version: a.version,
        page: 1,
        text: text.into(),
        extractor: "fixture-native-v1".into(),
    };
    for ((id, a), word) in units.iter().take(2).zip(["cachewordone", "cachewordtwo"]) {
        lib.store_page_text(id, &page(a, word))?;
        assert_eq!(lib.page_text(id, &a.id, a.version)?[0].text, word);
        assert_eq!(lib.search(word)?[0].id, *id);
    }
    let cache = root.join("indexes/page-text.sqlite");
    assert!(cache.is_file());
    assert!(!root.join("indexes/page-text").exists());
    let (legacy_id, legacy_a) = &units[2];
    let legacy_dir = root.join("indexes/page-text").join(legacy_id);
    fs::create_dir_all(&legacy_dir)?;
    let legacy = legacy_dir.join(format!("{}-v{}.json", legacy_a.id, legacy_a.version));
    fs::write(
        &legacy,
        serde_json::to_vec(
            &serde_json::json!({"format_version":1,"attachment_sha256":legacy_a.sha256,
        "attachment_id":legacy_a.id,"attachment_version":legacy_a.version,"pages":[page(legacy_a,"legacycachetoken")]}),
        )?,
    )?;
    lib.rebuild_index()?;
    assert_eq!(lib.search("legacycachetoken")?[0].id, *legacy_id);
    lib.store_page_text(legacy_id, &page(legacy_a, "migratedcachetoken"))?;
    assert!(
        !legacy.exists(),
        "verified replacement must retire obsolete derived JSON"
    );
    assert!(lib.search("legacycachetoken")?.is_empty());
    assert_eq!(lib.search("migratedcachetoken")?[0].id, *legacy_id);
    lib.verify_index()?;
    drop(lib);
    for name in [
        "library.sqlite",
        "library.sqlite-wal",
        "library.sqlite-shm",
        "index-projection.json",
    ] {
        if root.join(name).exists() {
            fs::remove_file(root.join(name))?;
        }
    }
    let reopened = Library::open(&root)?;
    for ((id, _), word) in units
        .iter()
        .zip(["cachewordone", "cachewordtwo", "migratedcachetoken"])
    {
        assert_eq!(reopened.search(word)?[0].id, *id);
    }
    reopened.verify_index()?;
    drop(reopened);
    assert_eq!(
        fs::read_dir(root.join("indexes"))?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().unwrap().is_file())
            .count(),
        1
    );
    eprintln!("Consolidated three PDF page caches: one SQLite file, no per-attachment JSON; exact rebuild/query success");
    Ok(())
}
