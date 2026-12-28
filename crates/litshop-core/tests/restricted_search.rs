use anyhow::Result;
use litshop_core::{Library, LibraryReader, Metadata};
use std::fs;

#[test]
fn restricted_source_search_excludes_raw_metadata_before_backend_selection_and_paging() -> Result<()>
{
    let td = tempfile::tempdir()?;
    let root = td.path().join("lib");
    let mut lib = Library::open(&root)?;
    let raw = lib.create("private raw field example")?;
    let mut meta = Metadata::default();
    meta.extra
        .insert("private-value".into(), "uniquesecretmetadatatoken".into());
    meta.extra
        .insert("private-collision".into(), "visiblepart".into());
    lib.set_metadata(&raw, meta)?;
    let source = lib.create("authorized evidence 1")?;
    // Source contains only a partial lexical match; a hidden raw metadata
    // exact FTS word must not suppress the trigram/literal source match.
    lib.add_note(&source, "prefixvisiblepartsuffix other authorized evidence")?;
    let second = lib.create("authorized evidence 2")?;
    lib.add_note(&second, "prefixvisiblepartsuffix repeated evidence")?;
    let reader = LibraryReader::open(&root)?;
    assert_eq!(lib.search("uniquesecretmetadatatoken")?[0].id, raw);
    assert!(reader
        .search_page_non_metadata("uniquesecretmetadatatoken", None, 10)?
        .items
        .is_empty());
    let first = reader.search_page_non_metadata("visiblepart", None, 1)?;
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].id, source);
    let next = first.next.expect("second source match");
    let page = reader.search_page_non_metadata("visiblepart", Some(&next), 1)?;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id, second);
    assert!(page.next.is_none());
    assert!(reader.search_page_non_metadata("", None, 1).is_err());
    assert!(reader
        .search_page_non_metadata("visiblepart", None, 0)
        .is_err());
    drop(lib);
    for f in ["library.sqlite", "library.sqlite-wal", "library.sqlite-shm"] {
        let p = root.join(f);
        if p.exists() {
            fs::remove_file(p)?;
        }
    }
    // Restricted integrations must not silently rebuild/search all sources
    // in memory when the scoped committed projection is absent.
    assert!(reader
        .search_page_non_metadata("visiblepart", None, 10)
        .is_err());
    assert!(reader.list_page_indexed_only(None, 10).is_err());
    assert!(!root.join("library.sqlite").exists());
    Ok(())
}

#[test]
fn scoped_source_mode_prefilter_excludes_moved_out_and_never_approved_collision() -> Result<()> {
    let td = tempfile::tempdir()?;
    let mut lib = Library::open(td.path())?;
    let allowed = lib.create_with_metadata(
        "allowed partial",
        Metadata {
            collections: vec!["live".into()],
            ..Default::default()
        },
    )?;
    lib.add_note(&allowed, "prefixcollisiontermsuffix")?;
    let allowed2 = lib.create_with_metadata(
        "allowed partial 2",
        Metadata {
            collections: vec!["live".into()],
            ..Default::default()
        },
    )?;
    lib.add_note(&allowed2, "prefixcollisiontermsuffix")?;
    let moved = lib.create_with_metadata(
        "moved out exact",
        Metadata {
            collections: vec!["removed".into()],
            ..Default::default()
        },
    )?;
    lib.add_note(&moved, "collisionterm")?;
    let private = lib.create_with_metadata(
        "unapproved exact",
        Metadata {
            collections: vec!["live".into()],
            ..Default::default()
        },
    )?;
    lib.add_note(&private, "collisionterm")?;
    let r = LibraryReader::open(td.path())?;
    let ids = vec![allowed.clone(), allowed2.clone(), moved.clone()];
    let live = vec!["live".into()];
    let hits =
        r.search_page_non_metadata_scoped("collisionterm", None, 20, Some(&ids), Some(&live))?;
    assert_eq!(
        hits.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec![allowed.as_str(), allowed2.as_str()]
    );
    let first = r.search_page_non_metadata_scoped("collisionterm", None, 1, Some(&ids), Some(&live))?;
    assert_eq!(first.items[0].id, allowed);
    let next = first.next.as_ref().expect("second scoped hit");
    let second = r.search_page_non_metadata_scoped(
        "collisionterm", Some(next), 1, Some(&ids), Some(&live),
    )?;
    assert_eq!(second.items[0].id, allowed2);
    assert!(second.next.is_none());
    let last = litshop_core::ListCursor { title: second.items[0].title.clone(),id: allowed2 };
    let exhausted = r.search_page_non_metadata_scoped(
        "collisionterm", Some(&last), 1, Some(&ids), Some(&live),
    )?;
    assert!(exhausted.items.is_empty() && exhausted.next.is_none());
    let meta = r.search_page_visible_metadata_scoped("exact", None, 20, Some(&live), Some(&ids))?;
    assert!(meta.items.is_empty());
    Ok(())
}
