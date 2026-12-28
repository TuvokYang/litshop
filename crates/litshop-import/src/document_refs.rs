//! Read-only manuscript URI mapping. No remote account, title/DOI/key guessing,
//! or itemData import. Original source SQLite/WAL are only copied and verified.
use super::*;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentReferenceRequest {
    pub api_version: u32,
    /// One ordered list of URI aliases per cited item.
    pub items: Vec<Vec<String>>,
}

pub fn resolve_document_references(
    library: &Library,
    input: &Path,
    request: &DocumentReferenceRequest,
) -> Result<Value> {
    if request.api_version != 1 || request.items.is_empty() || request.items.len() > 10000
        || request.items.iter().any(|v| v.is_empty() || v.len() > 16 || v.iter().any(|s| s.is_empty() || s.len() > 4096)) {
        bail!("invalid document reference request or bounds exceeded");
    }
    let source = Source::locate(input, &ImportOptions::default())?;
    let tmp = tempfile::tempdir().context("private document source snapshot")?;
    let db = snapshot(&source, tmp.path())?;
    let source_hash = hash(&db)?;
    let wal = sidecar(&db, "-wal");
    let wal_hash = wal.exists().then(|| hash(&wal)).transpose()?;
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let integrity: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if integrity != "ok" { bail!("source database snapshot integrity failed"); }
    let scopes = source_scope::Scopes::read(&conn)?;
    if conn.query_row("SELECT count(*) FROM items", [], |r| r.get::<_, u64>(0))? > 500_000 { bail!("source document reference lookup exceeds item bound"); }
    if table(&conn, "groups")? && conn.query_row("SELECT EXISTS(SELECT groupID FROM groups GROUP BY groupID HAVING count(*)<>1)",[],|r| r.get::<_,bool>(0))? { bail!("ambiguous source group scope"); }
    if table(&conn,"settings")? && conn.query_row("SELECT EXISTS(SELECT key FROM settings WHERE setting='account' AND key IN ('userID','localUserKey') GROUP BY key HAVING count(*)<>1)",[],|r|r.get::<_,bool>(0))? { bail!("ambiguous source account scope"); }
    let source_items = items(&conn)?;
    let mut counts = BTreeMap::<(i64, String), usize>::new();
    for item in source_items {
        if matches!(item.kind.as_str(), "attachment" | "note" | "annotation") { continue; }
        *counts.entry((item.library, item.key)).or_default() += 1;
    }
    let mut resolved = Vec::new();
    let mut wanted = BTreeSet::new();
    for aliases in &request.items {
        let targets = aliases.iter().map(|uri| scopes.document_target(uri)).collect::<Option<BTreeSet<_>>>();
        let target = targets.filter(|s| s.len()==1).and_then(|s| s.into_iter().next());
        if let Some(ref t) = target { wanted.insert(t.clone()); }
        resolved.push(target);
    }
    let ids = library.list_unit_ids()?; // fails closed on incomplete projection
    if ids.len() > 200000 { bail!("native document reference lookup exceeds unit bound"); }
    let mut native = BTreeMap::<(i64,String),Vec<Value>>::new();
    for id in ids {
        let m = library.load(&id)?;
        if m.deleted || matches!(m.metadata.item_type.as_deref(), Some("attachment" | "note" | "annotation")) { continue; }
        let Some(v) = m.metadata.extra.get("zotero_source").and_then(|s|serde_json::from_str::<Value>(s).ok()) else {continue};
        if v["namespace"].as_str()!=Some(source.namespace.as_str()) || v["format"].as_str()!=Some("zotero-sqlite") {continue}
        let (Some(l),Some(k))=(v["library"].as_i64(),v["key"].as_str()) else {continue};
        let t=(l,k.to_owned());
        if !wanted.contains(&t) {continue}
        library.verify_unit(&m.id)?;
        native.entry(t).or_default().push(json!({"unit_id":m.id,"revision":m.revision,"title":m.title}));
    }
    let items = resolved.into_iter().map(|target| {
        let Some(t)=target else {return json!({"status":"unavailable_or_conflicting_scope"})};
        if counts.get(&t)!=Some(&1) {return json!({"status":"missing_or_ambiguous_source_item"})}
        match native.get(&t).map(Vec::as_slice) {
            Some([value]) => json!({"status":"resolved","unit":value}),
            None => json!({"status":"not_migrated"}),
            _ => json!({"status":"ambiguous_native_unit"}),
        }
    }).collect::<Vec<_>>();
    // No raw account IDs, URI aliases, source filesystem paths or embedded
    // itemData are returned to the portable review document.
    Ok(json!({"api_version":1,"source_sha256":source_hash,"source_wal_sha256":wal_hash,"items":items}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_scope_duplicate_keys_missing_and_ambiguous_native() -> Result<()> {
        let root=tempfile::tempdir()?;
        let source=root.path().join("zotero.sqlite");
        let conn=Connection::open(&source)?;
        conn.execute_batch("CREATE TABLE libraries(libraryID INTEGER,type TEXT);INSERT INTO libraries VALUES(1,'user'),(2,'group');
CREATE TABLE settings(setting TEXT,key TEXT,value TEXT);INSERT INTO settings VALUES('account','userID','42'),('account','localUserKey','LOCALKEY');
CREATE TABLE groups(groupID INTEGER,libraryID INTEGER);INSERT INTO groups VALUES(99,2);
CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT);INSERT INTO itemTypes VALUES(1,'book');
CREATE TABLE items(itemID INTEGER,libraryID INTEGER,key TEXT,itemTypeID INTEGER);INSERT INTO items VALUES(1,1,'SAMEKEY1',1),(2,2,'SAMEKEY1',1),(3,1,'DELETED1',1),(4,1,'MISSING1',1);
CREATE TABLE deletedItems(itemID INTEGER);INSERT INTO deletedItems VALUES(3)")?;
        drop(conn);
        let sha=hash(&source)?;
        let ns=Source::locate(&source,&ImportOptions::default())?.namespace;
        let mut library=Library::open(root.path().join("library"))?;
        let make=|scope,key:&str| {
            let mut m=Metadata::default();m.item_type=Some("book".into());m.extra.insert("zotero_source".into(),json!({"namespace":ns,"library":scope,"key":key,"format":"zotero-sqlite"}).to_string());m
        };
        let personal=library.create_with_metadata("Personal",make(1,"SAMEKEY1"))?;
        let group=library.create_with_metadata("Group",make(2,"SAMEKEY1"))?;
        library.create_with_metadata("Deleted source",make(1,"DELETED1"))?;
        let u=|s:&str|format!("https://zotero.org/{s}");
        let req=DocumentReferenceRequest{api_version:1,items:vec![vec![u("users/42/items/SAMEKEY1"),u("users/local/LOCALKEY/items/SAMEKEY1")],vec![u("groups/99/items/SAMEKEY1")],vec![u("users/43/items/SAMEKEY1")],vec![u("users/42/items/SAMEKEY1"),u("groups/99/items/SAMEKEY1")],vec![u("users/42/items/DELETED1")],vec![u("users/42/items/MISSING1")]]};
        let r=resolve_document_references(&library,&source,&req)?;
        assert_eq!(r["items"][0]["unit"]["unit_id"],personal);assert_eq!(r["items"][1]["unit"]["unit_id"],group);
        assert_eq!(r["items"][2]["status"],"unavailable_or_conflicting_scope");assert_eq!(r["items"][3]["status"],"unavailable_or_conflicting_scope");
        assert_eq!(r["items"][4]["status"],"missing_or_ambiguous_source_item");assert_eq!(r["items"][5]["status"],"not_migrated");
        library.create_with_metadata("Duplicate provenance",make(1,"SAMEKEY1"))?;
        assert_eq!(resolve_document_references(&library,&source,&req)?["items"][0]["status"],"ambiguous_native_unit");
        assert_eq!(hash(&source)?,sha);assert!(!sidecar(&source,"-wal").exists());
        Ok(())
    }
}
