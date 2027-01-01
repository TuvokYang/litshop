//! Zotero's on-disk schema is used *only as an input format*. No Zotero
//! application code is run. The source is copied and verified, not opened by
//! SQLite, so even WAL/shm and original attachment files are left untouched.
mod note_html;
mod parallel_import;
mod source_scope;
mod document_refs;
mod legacy_annotation_records;
mod saved_search_receipts;
mod feed_receipts;
mod annotation_position;
mod citation_key;
pub use document_refs::{resolve_document_references, DocumentReferenceRequest};
use anyhow::{anyhow, bail, Context, Result};
use litshop_core::{
    canonical_organization_snapshot, collection_membership_key,
    identifier::{normalize_arxiv, normalize_doi, normalize_isbn, normalize_pmid},
    AnnotationInput, CollectionDefinition, ImportUnitStage, Library, Metadata,
};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub imported_units: usize,
    pub skipped_units: usize,
    pub attachments: usize,
    pub notes: usize,
    pub annotations: usize,
    #[serde(default)]
    pub resolved_relations: usize,
    #[serde(default)]
    pub unresolved_relations: usize,
    #[serde(default)]
    pub skipped_deleted: usize,
    #[serde(default)]
    pub unsupported_records: usize,
    #[serde(default)]
    pub imported_collections: usize,
    #[serde(default)]
    pub unresolved_annotation_geometry: usize,
    pub diagnostics: Vec<String>,
    /// Library-wide, verified-original derivation warnings at final reconciliation.
    /// Empty does not imply that deferred extraction (e.g. OCR) has finished.
    #[serde(default)]
    pub index_warnings: Vec<ImportIndexWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportIndexWarning {
    pub unit_id: String,
    pub attachment_id: String,
    pub detail: String,
}

impl ImportIndexWarning {
    fn from_verified_warning(raw: &str) -> Result<Self> {
        let mut parts = raw.splitn(4, ' ');
        let unit = parts.next().unwrap_or_default();
        let tag = parts.next().unwrap_or_default();
        let attachment = parts.next().and_then(|s| s.strip_suffix(':')).unwrap_or_default();
        let detail = parts.next().unwrap_or_default();
        anyhow::ensure!(matches!(tag, "[verified-derived-source]" | "[verified-derived-epub]")
            && !unit.is_empty() && !attachment.is_empty() && !detail.trim().is_empty(),
            "unclassified index or recovery warning: {raw}");
        Ok(Self { unit_id: unit.into(), attachment_id: attachment.into(), detail: detail.into() })
    }
}

/// External linked roots are not inferred from Zotero DB or raw attachment
/// paths. The user must supply directory roots explicitly; they are never
/// included in the output metadata or shared library state.
#[derive(Debug, Default, Clone)]
pub struct ImportOptions {
    pub linked_base: Option<PathBuf>,
    pub approved_linked_roots: Vec<PathBuf>,
}
struct Source {
    db: PathBuf,
    root: PathBuf,
    namespace: String,
    linked_base: Option<PathBuf>,
    approved_linked_roots: Vec<PathBuf>,
}
impl Source {
    fn locate(input: &Path, options: &ImportOptions) -> Result<Self> {
        let db = if input.is_dir() {
            input.join("zotero.sqlite")
        } else {
            input.to_owned()
        };
        let db = db.canonicalize().context("locate Zotero sqlite database")?;
        if !db.is_file() {
            bail!("Zotero source is not a file")
        }
        let root = db
            .parent()
            .ok_or_else(|| anyhow!("source database has no parent"))?
            .to_owned();
        // Avoid embedding the user's absolute path or cloud account ID in exported units.
        let namespace = hex::encode(Sha256::digest(db.to_string_lossy().as_bytes()));
        let canonical_dir = |p: &Path| -> Result<PathBuf> {
            let canonical = p
                .canonicalize()
                .context("explicit linked attachment directory unavailable")?;
            if !canonical.is_dir() {
                bail!("approved linked root must be a directory")
            };
            Ok(canonical)
        };
        let linked_base = options
            .linked_base
            .as_deref()
            .map(canonical_dir)
            .transpose()?;
        let mut approved_linked_roots = options
            .approved_linked_roots
            .iter()
            .map(|p| canonical_dir(p))
            .collect::<Result<Vec<_>>>()?;
        if let Some(base) = &linked_base {
            if !approved_linked_roots.contains(base) {
                approved_linked_roots.push(base.clone());
            }
        }
        Ok(Self {
            db,
            root,
            namespace,
            linked_base,
            approved_linked_roots,
        })
    }
}
fn hash(path: &Path) -> Result<String> {
    hash_checked(path, &|| Ok(()))
}
fn hash_checked(path: &Path, check: &dyn Fn() -> Result<()>) -> Result<String> {
    hash_checked_bounded(path,None,check)
}
fn hash_checked_bounded(path:&Path,limit:Option<u64>,check:&dyn Fn()->Result<()>)->Result<String>{
    check()?;
    let file=File::open(path)?;
    if let Some(limit)=limit {
        anyhow::ensure!(file.metadata()?.len()<=limit,"Zotero snapshot resource exceeds attachment size limit");
    }
    let mut reader = BufReader::new(file);
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1024*1024];
    let mut size=0u64;
    loop {
        check()?;
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if let Some(limit)=limit {
            size=size.checked_add(n as u64).context("Zotero snapshot resource size overflow")?;
            anyhow::ensure!(size<=limit,"Zotero snapshot resource exceeds attachment size limit");
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}
fn sidecar(base: &Path, suffix: &str) -> PathBuf {
    let mut p = base.as_os_str().to_os_string();
    p.push(suffix);
    PathBuf::from(p)
}
/// Destination is a private newly-created snapshot file. Chunk checkpoints
/// let cancel stop a large Zotero database/WAL copy without touching source.
fn copy_checked(source: &Path, target: &Path, check: &dyn Fn() -> Result<()>) -> Result<()> {
    check()?;
    let mut input = File::open(source)?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(target)?;
    let mut buffer = vec![0u8; 1024*1024];
    loop {
        check()?;
        let n=input.read(&mut buffer)?;
        if n==0 { break; }
        output.write_all(&buffer[..n])?;
    }
    check()?;
    Ok(())
}
fn snapshot(source: &Source, temp: &Path) -> Result<PathBuf> {
    snapshot_checked(source, temp, &|| Ok(()))
}
fn snapshot_checked(source: &Source, temp: &Path, check: &dyn Fn() -> Result<()>) -> Result<PathBuf> {
    let target = temp.join("snapshot.sqlite");
    let wal = sidecar(&source.db, "-wal");
    let target_wal = sidecar(&target, "-wal");
    let journal = sidecar(&source.db, "-journal");
    // A hot rollback journal must be resolved by the original application's SQLite.
    if journal.exists() {
        bail!("Zotero source has a rollback journal; close Zotero before importing")
    }
    let before = hash_checked(&source.db,check)?;
    let wal_before = if wal.exists() {
        Some(hash_checked(&wal,check)?)
    } else {
        None
    };
    copy_checked(&source.db,&target,check)?;
    if wal_before.is_some() {
        copy_checked(&wal,&target_wal,check)?;
    }
    let after = hash_checked(&source.db,check)?;
    let wal_after = if wal.exists() {
        Some(hash_checked(&wal,check)?)
    } else {
        None
    };
    if before != after
        || before != hash_checked(&target,check)?
        || wal_before != wal_after
        || journal.exists()
        || match &wal_before {
            Some(h) => *h != hash_checked(&target_wal,check)?,
            None => target_wal.exists(),
        }
    {
        bail!("Zotero source changed while copying; close Zotero and retry. No destination items were written.");
    }
    Ok(target)
}
fn table(conn: &Connection, name: &str) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type IN ('table','view') AND name=?1",
        [name],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}
fn column(conn: &Connection, table: &str, name: &str) -> Result<bool> {
    // `table` values are constants selected inside this importer, never user input.
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(names.iter().any(|n| n == name))
}
#[derive(Clone, Debug)]
struct LegacyItem {
    id: i64,
    library: i64,
    key: String,
    kind: String,
    date_added: Option<String>,
    date_modified: Option<String>,
}
fn items(conn: &Connection) -> Result<Vec<LegacyItem>> {
    if !table(conn, "items")? {
        bail!("Not a recognized Zotero database: items table missing")
    }
    let combined = table(conn, "itemTypesCombined")?;
    let base = table(conn, "itemTypes")?;
    if !combined && !base {
        bail!("Not a recognized Zotero database: item types missing")
    }
    let (type_sql,kind_sql)=match(combined,base){(true,true)=>("LEFT JOIN itemTypesCombined tc ON tc.itemTypeID=i.itemTypeID LEFT JOIN itemTypes t ON t.itemTypeID=i.itemTypeID","coalesce(tc.typeName,t.typeName,'unknown')"),(true,false)=>("LEFT JOIN itemTypesCombined t ON t.itemTypeID=i.itemTypeID","coalesce(t.typeName,'unknown')"),_=>("LEFT JOIN itemTypes t ON t.itemTypeID=i.itemTypeID","coalesce(t.typeName,'unknown')")};
    let deleted = if table(conn, "deletedItems")? {
        "WHERE NOT EXISTS(SELECT 1 FROM deletedItems d WHERE d.itemID=i.itemID)"
    } else {
        ""
    };
    let added = if column(conn, "items", "dateAdded")? {
        "i.dateAdded"
    } else {
        "NULL"
    };
    let modified = if column(conn, "items", "dateModified")? {
        "i.dateModified"
    } else {
        "NULL"
    };
    let sql = format!("SELECT i.itemID,coalesce(i.libraryID,0),i.key,{kind_sql},{added},{modified} FROM items i {type_sql} {deleted} ORDER BY i.itemID");
    let mut s = conn.prepare(&sql)?;
    let rows = s
        .query_map([], |r| {
            Ok(LegacyItem {
                id: r.get(0)?,
                library: r.get(1)?,
                key: r.get(2)?,
                kind: r.get(3)?,
                date_added: r.get(4)?,
                date_modified: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
#[derive(Clone, Debug)]
struct Note {
    parent: Option<i64>,
    text: String,
    title: String,
}
#[derive(Clone, Debug)]
struct Attachment {
    parent: Option<i64>,
    path: Option<String>,
    mime: Option<String>,
    link_mode: Option<i64>,
    last_read: Option<i64>,
    charset: Option<i64>,
}
#[derive(Clone, Debug)]
struct Annotation {
    parent: i64,
    data: Value,
    position_receipt_bytes: usize,
}
struct LegacyData {
    items: Vec<LegacyItem>,
    notes: HashMap<i64, Note>,
    attachments: HashMap<i64, Attachment>,
    annotations: HashMap<i64, Annotation>,
    legacy_annotation_records: legacy_annotation_records::LegacyAnnotationRecords,
    feed_data: feed_receipts::FeedData,
}
impl LegacyData {
    fn read(conn: &Connection, check: &dyn Fn()->Result<()>) -> Result<Self> {
        let items = items(conn)?;
        let mut notes = HashMap::new();
        if table(conn, "itemNotes")? {
            // Zotero 4 stored the source item relationship under sourceItemID.
            let parent = if column(conn, "itemNotes", "parentItemID")? {
                "parentItemID"
            } else if column(conn, "itemNotes", "sourceItemID")? {
                "sourceItemID"
            } else {
                "NULL"
            };
            let mut s = conn.prepare(&format!(
                "SELECT itemID,{parent},coalesce(note,''),coalesce(title,'') FROM itemNotes"
            ))?;
            for row in s.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Note {
                        parent: r.get(1)?,
                        text: r.get(2)?,
                        title: r.get(3)?,
                    },
                ))
            })? {
                let (id, n) = row?;
                if notes.insert(id, n).is_some() {
                    bail!("Duplicate Zotero note item identity; source unchanged")
                }
            }
        }
        let mut attachments = HashMap::new();
        if table(conn, "itemAttachments")? {
            let last_read = if column(conn, "itemAttachments", "lastRead")? {
                "lastRead"
            } else {
                "NULL"
            };
            let charset = if column(conn, "itemAttachments", "charsetID")? {
                "charsetID"
            } else {
                "NULL"
            };
            let parent = if column(conn, "itemAttachments", "parentItemID")? {
                "parentItemID"
            } else if column(conn, "itemAttachments", "sourceItemID")? {
                "sourceItemID"
            } else {
                "NULL"
            };
            let mime = if column(conn, "itemAttachments", "contentType")? {
                "contentType"
            } else if column(conn, "itemAttachments", "mimeType")? {
                "mimeType"
            } else {
                "NULL"
            };
            let mut s = conn.prepare(&format!("SELECT itemID,{parent},path,{mime},linkMode,{last_read},{charset} FROM itemAttachments"))?;
            for row in s.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    Attachment {
                        parent: r.get(1)?,
                        path: r.get(2)?,
                        mime: r.get(3)?,
                        link_mode: r.get(4)?,
                        last_read: r.get(5)?,
                        charset: r.get(6)?,
                    },
                ))
            })? {
                let (id, a) = row?;
                if attachments.insert(id, a).is_some() {
                    bail!("Duplicate Zotero attachment item identity; source unchanged")
                }
            }
        }
        let mut annotations = HashMap::new();
        if table(conn, "itemAnnotations")? {
            // Explicit optional columns avoid version-dependent SELECT * layouts.
            let candidates = [
                "type",
                "authorName",
                "text",
                "textNormalized",
                "comment",
                "commentNormalized",
                "color",
                "pageLabel",
                "sortIndex",
                "position",
                "isExternal",
            ];
            let cols = candidates
                .iter()
                .map(|c| -> Result<String> {
                    Ok(if column(conn, "itemAnnotations", c)? {
                        (*c).to_owned()
                    } else {
                        "NULL".into()
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let mut s = conn.prepare(&format!(
                "SELECT itemID,parentItemID,{} FROM itemAnnotations",
                cols.join(",")
            ))?;
            let mut rows = s.query([])?;
            let mut source_position_bytes=0usize;
            while let Some(row)=rows.next()? {
                check()?;
                let mut data=Map::new();
                let mut receipt_bytes=0usize;
                for (i,k) in candidates.iter().enumerate() {
                    if *k=="position" {
                        let evidence=annotation_position::capture(row.get_ref(i+2)?,cols[i]!="NULL")?;
                        receipt_bytes=evidence.receipt_bytes;
                        source_position_bytes=annotation_position::checked_total(
                            source_position_bytes,receipt_bytes,annotation_position::MAX_SOURCE_RECEIPTS)?;
                        data.insert("position".into(),evidence.projection);
                        data.insert("source_position_v1".into(),evidence.source);
                        data.insert("source_position_status".into(),json!(evidence.status));
                    } else {
                        data.insert((*k).to_owned(),read_value(row,i+2)?);
                    }
                }
                let id=row.get::<_,i64>(0)?;
                let ann=Annotation {parent:row.get(1)?,data:Value::Object(data),position_receipt_bytes:receipt_bytes};
                if annotations.insert(id,ann).is_some() {
                    bail!("Duplicate Zotero annotation item identity; source unchanged")
                }
            }
        }
        let legacy_annotation_records = legacy_annotation_records::LegacyAnnotationRecords::read(conn, &items, &attachments)?;
        let feed_data = feed_receipts::FeedData::read(conn,&items,check)?;
        Ok(Self {
            items,
            notes,
            attachments,
            annotations,
            legacy_annotation_records,
            feed_data,
        })
    }
    fn parent(&self, id: i64) -> Option<i64> {
        self.annotations
            .get(&id)
            .map(|a| a.parent)
            .or_else(|| self.attachments.get(&id).and_then(|a| a.parent))
            .or_else(|| self.notes.get(&id).and_then(|n| n.parent))
    }
    fn root(&self, id: i64, known: &BTreeMap<i64, i64>) -> Option<i64> {
        let source_library = *known.get(&id)?;
        let mut seen = BTreeSet::new();
        let mut current = id;
        loop {
            if known.get(&current).copied() != Some(source_library) || !seen.insert(current) {
                return None;
            }
            match self.parent(current) {
                Some(p) => current = p,
                None => return Some(current),
            }
        }
    }
}
fn read_value(row: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<Value> {
    use rusqlite::types::ValueRef;
    Ok(match row.get_ref(idx)? {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(n) => json!(n),
        ValueRef::Real(n) => json!(n),
        ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
        ValueRef::Blob(b) => json!({"encoding":"hex","data":hex::encode(b)}),
    })
}
/// Inspect version-dependent metadata schema once per immutable source snapshot.
/// Statement cache then avoids preparing/join-planning identical queries per item.
struct MetadataReader<'a> {
    conn: &'a Connection,
    columns: BTreeMap<String, BTreeSet<String>>,
    base_aliases: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}
impl<'a> MetadataReader<'a> {
    fn new(conn: &'a Connection) -> Result<Self> {
        let mut columns = BTreeMap::new();
        for name in [
            "fields",
            "fieldsCombined",
            "itemTypes",
            "itemTypesCombined",
            "baseFieldMappings",
            "baseFieldMappingsCombined",
            "itemData",
            "itemDataValues",
            "itemCreators",
            "creators",
            "creatorTypes",
            "creatorData",
            "itemTags",
            "tags",
            "collectionItems",
            "collections",
            "itemRelations",
            "relationPredicates",
            "itemSeeAlso",
        ] {
            if table(conn, name)? {
                let mut stmt = conn.prepare(&format!("PRAGMA table_info({name})"))?;
                let values = stmt
                    .query_map([], |r| r.get::<_, String>(1))?
                    .collect::<rusqlite::Result<BTreeSet<_>>>()?;
                columns.insert(name.to_owned(), values);
            }
        }
        // Read the schema's declared base-field aliases once; never alter the
        // source DB or assume all item kinds use the same physical field.
        let mut base_aliases: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        let mapping = if columns.contains_key("baseFieldMappingsCombined")
            && columns.contains_key("fieldsCombined")
            && columns.contains_key("itemTypesCombined")
        {
            Some((
                "baseFieldMappingsCombined",
                "fieldsCombined",
                "itemTypesCombined",
            ))
        } else if columns.contains_key("baseFieldMappings")
            && columns.contains_key("fields")
            && columns.contains_key("itemTypes")
        {
            Some(("baseFieldMappings", "fields", "itemTypes"))
        } else {
            None
        };
        if let Some((mapping, fields, types)) = mapping {
            let mut statement=conn.prepare(&format!("SELECT t.typeName,b.fieldName,f.fieldName FROM {mapping} m JOIN {types} t ON t.itemTypeID=m.itemTypeID JOIN {fields} b ON b.fieldID=m.baseFieldID JOIN {fields} f ON f.fieldID=m.fieldID ORDER BY t.typeName,b.fieldName,f.fieldName"))?;
            for row in statement.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })? {
                let (kind, base, alias) = row?;
                if base != alias {
                    base_aliases
                        .entry(kind)
                        .or_default()
                        .entry(base)
                        .or_default()
                        .push(alias);
                }
            }
        }
        conn.set_prepared_statement_cache_capacity(32);
        Ok(Self {
            conn,
            columns,
            base_aliases,
        })
    }
    fn table(&self, name: &str) -> Result<bool> {
        Ok(self.columns.contains_key(name))
    }
    fn column(&self, name: &str, column: &str) -> Result<bool> {
        Ok(self
            .columns
            .get(name)
            .is_some_and(|cols| cols.contains(column)))
    }
}
fn fields(reader: &MetadataReader, id: i64) -> Result<Map<String, Value>> {
    read_fields(reader,id,None)
}
fn read_fields(reader:&MetadataReader,id:i64,mut keys:Option<&mut citation_key::SourceCitationKeys>)->Result<Map<String,Value>>{
    let conn = reader.conn;
    let mut fields = Map::new();
    let combined = reader.table("fieldsCombined")?;
    let base = reader.table("fields")?;
    if reader.table("itemData")? && reader.table("itemDataValues")? && (combined || base) {
        let (joins,name)=match(combined,base){(true,true)=>("LEFT JOIN fieldsCombined fc ON fc.fieldID=d.fieldID LEFT JOIN fields f ON f.fieldID=d.fieldID","coalesce(fc.fieldName,f.fieldName,'unknown-field-' || d.fieldID)"),(true,false)=>("LEFT JOIN fieldsCombined f ON f.fieldID=d.fieldID","coalesce(f.fieldName,'unknown-field-' || d.fieldID)"),_=>("LEFT JOIN fields f ON f.fieldID=d.fieldID","coalesce(f.fieldName,'unknown-field-' || d.fieldID)")};
        let mut s=conn.prepare_cached(&format!("SELECT {name},v.value,d.fieldID,d.valueID FROM itemData d {joins} LEFT JOIN itemDataValues v ON v.valueID=d.valueID WHERE d.itemID=?1"))?;
        let mut rows=s.query([id])?;
        while let Some(row)=rows.next()?{
            let k:String=row.get(0)?;
            if let Some(keys)=keys.as_deref_mut(){
                if matches!(k.as_str(),"citationKey"|"extra"){
                    keys.observe(&k,row.get(2)?,row.get(3)?,row.get_ref(1)?)?;
                }
            }
            fields.insert(k,read_value(row,1)?);
        }
    }
    Ok(fields)
}
fn nonblank_field(fields: &Map<String, Value>, key: &str) -> Option<String> {
    fields
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .map(str::to_owned)
}
/// Keep only unambiguous aliases present on this exact source record. The
/// underlying source names/values remain intact in the migration metadata.
fn source_base_fields(
    reader: &MetadataReader,
    kind: &str,
    fields: &Map<String, Value>,
) -> BTreeMap<String, String> {
    let mut aliases = BTreeMap::new();
    if let Some(mapping) = reader.base_aliases.get(kind) {
        for (base, candidates) in mapping {
            if nonblank_field(fields, base).is_some() {
                continue;
            }
            let mut present = candidates
                .iter()
                .filter_map(|name| nonblank_field(fields, name).map(|v| (name, v)));
            if let Some((name, value)) = present.next() {
                if present.all(|(_, other)| other == value) {
                    aliases.insert(base.clone(), name.clone());
                }
            }
        }
    } else {
        // Historical schemas can lack the mapping table. Use only the
        // well-established type-specific base names, no arbitrary inference.
        let fallback: &[(&str, &str)] = match kind {
            "bookSection" => &[("publicationTitle", "bookTitle")],
            "blogPost" => &[("publicationTitle", "blogTitle")],
            "webpage" => &[("publicationTitle", "websiteTitle")],
            "conferencePaper" => &[("publicationTitle", "proceedingsTitle")],
            "dictionaryEntry" => &[("publicationTitle", "dictionaryTitle")],
            "encyclopediaArticle" => &[("publicationTitle", "encyclopediaTitle")],
            "forumPost" => &[("publicationTitle", "forumTitle")],
            "case" => &[
                ("date", "dateDecided"),
                ("number", "docketNumber"),
                ("authority", "court"),
                ("pages", "firstPage"),
                ("volume", "reporterVolume"),
            ],
            "patent" => &[
                ("date", "issueDate"),
                ("number", "patentNumber"),
                ("authority", "issuingAuthority"),
                ("originalDate", "priorityDate"),
                ("status", "legalStatus"),
            ],
            "statute" => &[("date", "dateEnacted"), ("number", "publicLawNumber")],
            "report" => &[
                ("publisher", "institution"),
                ("number", "reportNumber"),
                ("type", "reportType"),
            ],
            "thesis" => &[("publisher", "university"), ("type", "thesisType")],
            "computerProgram" => &[("publisher", "company")],
            "dataset" => &[
                ("publisher", "repository"),
                ("place", "repositoryLocation"),
                ("number", "identifier"),
                ("medium", "format"),
            ],
            "preprint" => &[
                ("publisher", "repository"),
                ("number", "archiveID"),
                ("type", "genre"),
            ],
            _ => &[],
        };
        for (base, alias) in fallback {
            if nonblank_field(fields, base).is_none() && nonblank_field(fields, alias).is_some() {
                aliases.insert((*base).into(), (*alias).into());
            }
        }
    }
    aliases
}
fn native_publication(
    kind: &str,
    fields: &Map<String, Value>,
    base_aliases: &BTreeMap<String, String>,
) -> (Option<String>, &'static str) {
    let base = |key: &str| {
        nonblank_field(fields, key).or_else(|| {
            base_aliases
                .get(key)
                .and_then(|field| nonblank_field(fields, field))
        })
    };
    let container = base("publicationTitle").or_else(|| match kind {
        "case" => nonblank_field(fields, "reporter"),
        "bill" | "statute" => nonblank_field(fields, "code"),
        "audioRecording" | "podcast" => nonblank_field(fields, "seriesTitle"),
        _ => None,
    });
    if container.is_some() {
        return (container, "container-title");
    }
    let publisher = base("publisher");
    if publisher.is_some() {
        return (publisher, "publisher");
    }
    let dest = if matches!(
        kind,
        "book"
            | "report"
            | "thesis"
            | "dataset"
            | "computerProgram"
            | "manuscript"
            | "preprint"
            | "standard"
            | "film"
            | "videoRecording"
            | "audioRecording"
            | "podcast"
    ) {
        "publisher"
    } else {
        "container-title"
    };
    (None, dest)
}
fn creators(reader: &MetadataReader, id: i64) -> Result<Vec<Value>> {
    let conn = reader.conn;
    if !reader.table("itemCreators")? || !reader.table("creators")? {
        return Ok(vec![]);
    }
    let (join, kind) = if reader.table("creatorTypes")? {
        (
            "LEFT JOIN creatorTypes t ON t.creatorTypeID=ic.creatorTypeID",
            "coalesce(t.creatorType,'unknown')",
        )
    } else {
        ("", "CAST(ic.creatorTypeID AS TEXT)")
    };
    let (data_alias, data_join) = if reader.column("creators", "firstName")? {
        ("c", "")
    } else if reader.table("creatorData")? && reader.column("creators", "creatorDataID")? {
        (
            "cd",
            "LEFT JOIN creatorData cd ON cd.creatorDataID=c.creatorDataID",
        )
    } else {
        return Ok(vec![]);
    };
    let mut s=conn.prepare_cached(&format!("SELECT coalesce({data_alias}.firstName,''),coalesce({data_alias}.lastName,''),coalesce({data_alias}.fieldMode,0),{kind} FROM itemCreators ic JOIN creators c ON c.creatorID=ic.creatorID {data_join} {join} WHERE ic.itemID=?1 ORDER BY ic.orderIndex"))?;
    let rows=s.query_map([id],|r|Ok(json!({"given":r.get::<_,String>(0)?,"family":r.get::<_,String>(1)?,"literal_name":r.get::<_,i64>(2)?!=0,"role":r.get::<_,String>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
fn tags(reader: &MetadataReader, id: i64) -> Result<Vec<Value>> {
    let conn = reader.conn;
    if !reader.table("itemTags")? || !reader.table("tags")? {
        return Ok(vec![]);
    }
    let tag_type = if reader.column("itemTags", "type")? {
        "it.type"
    } else if reader.column("tags", "type")? {
        "t.type"
    } else {
        "0"
    };
    let mut s=conn.prepare_cached(&format!("SELECT t.name,coalesce({tag_type},0) FROM itemTags it JOIN tags t ON t.tagID=it.tagID WHERE it.itemID=?1 ORDER BY t.name"))?;
    let rows = s
        .query_map([id], |r| {
            Ok(json!({"name":r.get::<_,String>(0)?,"automatic":r.get::<_,i64>(1)?!=0}))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
fn collections(reader: &MetadataReader, id: i64) -> Result<Vec<Value>> {
    let conn = reader.conn;
    if !reader.table("collectionItems")? || !reader.table("collections")? {
        return Ok(vec![]);
    }
    let order = if reader.column("collectionItems", "orderIndex")? {
        "ci.orderIndex,c.collectionID"
    } else {
        "c.collectionID"
    };
    let mut s=conn.prepare_cached(&format!("SELECT c.collectionID,c.key,c.collectionName,c.parentCollectionID FROM collectionItems ci JOIN collections c ON c.collectionID=ci.collectionID WHERE ci.itemID=?1 ORDER BY {order}"))?;
    let rows = s
        .query_map([id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (cid, key, name, mut parent) in rows {
        let mut seen = BTreeSet::from([cid]);
        let mut path = vec![name.clone()];
        let mut parent_keys = vec![];
        while let Some(p) = parent {
            if !seen.insert(p) {
                break;
            }
            let result=conn.query_row("SELECT key,collectionName,parentCollectionID FROM collections WHERE collectionID=?1",[p],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,Option<i64>>(2)?)));
            match result {
                Ok((k, n, next)) => {
                    parent_keys.push(k);
                    path.push(n);
                    parent = next;
                }
                Err(rusqlite::Error::QueryReturnedNoRows) => break,
                Err(e) => return Err(e.into()),
            }
        }
        path.reverse();
        parent_keys.reverse();
        out.push(json!({"source_id":cid,"source_key":key,"name":name,"path":path,"ancestor_keys":parent_keys}));
    }
    Ok(out)
}
/// Native collection IDs are deterministic within one source migration namespace
/// (including the Zotero library ID). Existing destination definitions, even
/// renamed/moved/deleted ones, are never overwritten on an initialization retry.
fn native_collection_id(source: &Source, library: i64, key: &str) -> String {
    let bytes = Sha256::digest(format!(
        "lit-zotero-collection-v1:{}:{library}:{key}",
        source.namespace
    ));
    let mut uuid = [0u8; 16];
    uuid.copy_from_slice(&bytes[..16]);
    uuid[6] = (uuid[6] & 0x0f) | 0x80; // RFC 9562 custom version 8 UUID
    uuid[8] = (uuid[8] & 0x3f) | 0x80;
    let h = hex::encode(uuid);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

/// Materialize even empty source collections without conflating them with local
/// collections of equal names. One CAS organization publication is used, not a
/// separate revision per folder. The old metadata path remains in migration
/// evidence; rejected branches retain a legacy membership path.
fn migrate_collections(
    reader: &MetadataReader,
    source: &Source,
    library: &mut Library,
    report: &mut ImportReport,
    check: &dyn Fn() -> Result<()>,
) -> Result<BTreeMap<i64, (String, String)>> {
    check()?;
    if !reader.table("collections")? {
        return Ok(BTreeMap::new());
    }
    let lib = if reader.column("collections", "libraryID")? {
        "coalesce(libraryID,0)"
    } else {
        "0"
    };
    let mut stmt = reader.conn.prepare(&format!(
        "SELECT collectionID,key,collectionName,parentCollectionID,{lib} FROM collections ORDER BY collectionID"
    ))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(BTreeMap::new());
    }
    let before = library.organization_snapshot()?;
    let mut proposed = before.clone();
    let mut existing: BTreeMap<String, CollectionDefinition> = proposed
        .collections
        .iter()
        .map(|c| (c.id.clone(), c.clone()))
        .collect();
    let other_ids: BTreeSet<_> = proposed
        .saved_searches
        .iter()
        .map(|s| s.id.clone())
        .collect();
    let mut names: BTreeSet<_> = proposed
        .collections
        .iter()
        .filter(|c| !c.deleted)
        .map(|c| (c.parent_id.clone(), c.name.to_lowercase()))
        .collect();
    let mut source_to_native = BTreeMap::new();
    let mut pending = rows;
    let mut used_source_ids = BTreeSet::new();
    // Every pass handles only nodes whose source parent is already known.
    // Core also enforces 128 levels, and malformed/cyclic paths remain legacy.
    for _ in 0..128 {
        let mut next = Vec::new();
        let mut progressed = false;
        for row @ (sid, _, _, parent, lib) in pending {
            check()?;
            let (_, key, raw, _, _) = &row;
            let parent_id: Option<String> = match parent {
                Some(p) => match source_to_native.get(&p) {
                    Some(parent) => Some(String::clone(parent)),
                    None => {
                        next.push(row);
                        continue;
                    }
                },
                None => None,
            };
            let id = native_collection_id(source, lib, key);
            if !used_source_ids.insert(id.clone()) {
                report.diagnostics.push(format!(
                    "collection {key}: duplicate source identity; retained as legacy path"
                ));
                continue;
            }
            if let Some(old) = existing.get(&id) {
                if !old.deleted {
                    source_to_native.insert(sid, id);
                    progressed = true;
                } else {
                    report.diagnostics.push(format!(
                        "collection {key}: destination definition was deleted; not restored"
                    ));
                }
                continue;
            }
            if other_ids.contains(&id) {
                report.diagnostics.push(format!(
                    "collection {key}: destination ID collision; retained as legacy path"
                ));
                continue;
            }
            let mut name: String = raw
                .trim()
                .chars()
                .map(|c| {
                    if c.is_control() || c == '/' || c == '\\' {
                        '�'
                    } else {
                        c
                    }
                })
                .collect();
            while name.len() > 400 {
                name.pop();
            }
            if name.trim().is_empty() {
                name = "Untitled Zotero collection".into();
            }
            name = name.trim().to_owned();
            let base = name.clone();
            let mut number = 1usize;
            while names.contains(&(parent_id.clone(), name.to_lowercase())) {
                name = format!("{base} [Zotero {}-{number}]", &id[..8]);
                number += 1;
            }
            if name != *raw {
                report.diagnostics.push(format!("collection {key}: native display name adapted; source name retained in item metadata"));
            }
            let def = CollectionDefinition {
                id: id.clone(),
                parent_id,
                name,
                deleted: false,
            };
            names.insert((def.parent_id.clone(), def.name.to_lowercase()));
            existing.insert(id.clone(), def.clone());
            proposed.collections.push(def);
            source_to_native.insert(sid, id);
            progressed = true;
        }
        pending = next;
        if pending.is_empty() || !progressed {
            break;
        }
    }
    for (_, key, _, _, _) in pending {
        report.diagnostics.push(format!("collection {key}: unavailable/deleted parent, cycle, or excessive depth; retained as legacy path"));
    }
    // The canonical validator rejects malformed parent graphs, too many folders,
    // etc. Preserve all source memberships as plain paths rather than partially
    // publishing an invalid organization.
    match canonical_organization_snapshot(&proposed) {
        Ok(snapshot) => {
            report.imported_collections = snapshot.collections.len() - before.collections.len();
            check()?;
            library.apply_organization_snapshot(&before, &snapshot)?;
        }
        Err(_) => {
            report.diagnostics.push("Source collection organization exceeds native limits; collection paths retained without new definitions".into());
            return Ok(BTreeMap::new());
        }
    }
    let mut result = BTreeMap::new();
    for (source_id, native_id) in source_to_native {
        check()?;
        let mut parts = vec![];
        let mut cursor = Some(native_id.as_str());
        while let Some(id) = cursor {
            let def = &existing[id];
            parts.push(def.name.as_str());
            cursor = def.parent_id.as_deref();
        }
        parts.reverse();
        result.insert(source_id, (native_id.clone(), parts.join("/")));
    }
    Ok(result)
}

fn relations(reader: &MetadataReader, id: i64) -> Result<Vec<Value>> {
    let conn = reader.conn;
    let mut rows = Vec::new();
    if reader.table("itemRelations")?
        && reader.table("relationPredicates")?
        && reader.column("relationPredicates", "predicate")?
    {
        let mut s=conn.prepare_cached("SELECT p.predicate,r.object FROM itemRelations r JOIN relationPredicates p ON p.predicateID=r.predicateID WHERE r.itemID=?1")?;
        rows.extend(s.query_map([id],|r|Ok(json!({"predicate":r.get::<_,String>(0)?,"unresolved_legacy_target":r.get::<_,String>(1)?})))?.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    if reader.table("itemSeeAlso")? && reader.column("itemSeeAlso", "linkedItemID")? {
        let mut s=conn.prepare_cached("SELECT i.key,coalesce(i.libraryID,0) FROM itemSeeAlso a JOIN items i ON i.itemID=a.linkedItemID WHERE a.itemID=?1")?;
        rows.extend(s.query_map([id],|r|Ok(json!({"predicate":"dc:relation","unresolved_legacy_target":{"legacy_item_key":r.get::<_,String>(0)?,"legacy_library_id":r.get::<_,i64>(1)?,"scope_status":"local_database_reference"}})))?.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    Ok(rows)
}
/// Prepare only raw, bounded position data; this never opens the original.
fn annotation_geometry_request(ann:&Value)->Result<litshop_pdf::PdfPointAnchorRequest>{
    if ann["source_position_status"] != "parsed" {
        bail!("source annotation position is unavailable or ambiguous ({})",
            ann["source_position_status"].as_str().unwrap_or("invalid"));
    }
    let pos = ann
        .get("position")
        .ok_or_else(|| anyhow!("no source position"))?;
    let page = pos["pageIndex"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .and_then(|p| p.checked_add(1))
        .ok_or_else(|| anyhow!("invalid page index"))?;
    if pos.get("paths").is_some() {
        bail!("path/ink geometry is not representable as native rectangular annotation")
    }
    if pos["rects"].as_array().is_some_and(|r|r.len()>10_000){
        bail!("empty or excessive source rectangles");
    }
    let rects = serde_json::from_value::<Vec<[f32; 4]>>(pos["rects"].clone())
        .context("invalid or unavailable source rectangles")?;
    if rects.is_empty() || rects.len() > 10_000 {
        bail!("empty or excessive source rectangles")
    }
    let quote=ann.get("text").and_then(Value::as_str);
    anyhow::ensure!(quote.is_none_or(|q|q.len()<=64*1024),"source coordinates could not safely map to original PDF visible page");
    Ok(litshop_pdf::PdfPointAnchorRequest{page,rects,quote:quote.map(str::to_owned)})
}
fn apply_annotation_geometry(ann:&mut Value,anchor:litshop_pdf::PdfAnchor){
    ann["source"] = json!("zotero-import");
    ann["coordinate_space"] = json!("normalized-visible-top-left-v1");
    ann["rect"] = json!(anchor.rect);
    ann["rects"] = json!(anchor.effective_rects());
    ann["quote"] = json!(anchor.quote);
    ann["geometry_status"] = json!("normalized");
}

/// One bounded, consecutive window of source records. Only the exact
/// already copied and verified staged attachment is opened, with no source
/// URL/path inference. Geometry results are indexed by source item ID so
/// publication and progress can retain original record order. Unsupported
/// data remains an independent error for the existing inert raw fallback.
fn annotation_geometry_window<'a>(
    stage:&ImportUnitStage,
    input:impl IntoIterator<Item=(i64,&'a str,&'a Value)>,
    engine:&mut Option<Result<litshop_pdf::PdfEngine>>,
    check:&dyn Fn()->Result<()>,
)->Result<HashMap<i64,Result<litshop_pdf::PdfAnchor>>>{
    use litshop_pdf::{PdfPointAnchorRequest,PDF_POINT_ANCHOR_BATCH_ITEMS,PDF_POINT_ANCHOR_BATCH_RECTS};
    let mut results=HashMap::new();
    let mut groups=BTreeMap::<&str,(Vec<i64>,Vec<PdfPointAnchorRequest>)>::new();
    let mut count=0usize;
    for (id,attachment,ann) in input{
        check()?;
        count+=1;
        anyhow::ensure!(count<=PDF_POINT_ANCHOR_BATCH_ITEMS,"annotation geometry window limit");
        match annotation_geometry_request(ann){
            Ok(request)=>{
                let (ids,requests)=groups.entry(attachment).or_default();
                ids.push(id);requests.push(request);
            }
            Err(error)=>{results.insert(id,Err(error));}
        }
    }
    if groups.is_empty(){return Ok(results);}
    let manifest=stage.load();
    let root=stage.unit_path();
    for (attachment_id,(ids,requests)) in groups{
        check()?;
        let source=(||->Result<PathBuf>{
            let manifest=manifest.as_ref().map_err(|e|anyhow!(e.to_string()))?;
            let attachment=manifest.attachments.iter().find(|a|a.id==attachment_id)
                .context("staged source attachment missing")?;
            anyhow::ensure!(attachment.media_type=="application/pdf","source attachment is not a PDF");
            let root=root.as_ref().map_err(|e|anyhow!(e.to_string()))?;
            Ok(root.join(&attachment.relative_path))
        })();
        let path=match source{
            Ok(path)=>path,
            Err(error)=>{
                for id in ids{results.insert(id,Err(anyhow!(error.to_string())));}
                continue;
            }
        };
        let engine=match engine.get_or_insert_with(||litshop_pdf::PdfEngine::bind(None)).as_ref(){
            Ok(engine)=>engine,
            Err(_)=>{
                for id in ids{results.insert(id,Err(anyhow!("trusted PDFium runtime unavailable")));}
                continue;
            }
        };
        let mut start=0;
        while start<requests.len(){
            let mut end=start;
            let mut rect_count=0;
            while end<requests.len()&&rect_count+requests[end].rects.len()<=PDF_POINT_ANCHOR_BATCH_RECTS{
                rect_count+=requests[end].rects.len();end+=1;
            }
            anyhow::ensure!(end>start,"annotation geometry request exceeds batch capacity");
            check()?;
            let converted=engine.anchors_from_pdf_points(&path,&requests[start..end]);
            // Never commit any of this window if an owner cancelled while
            // the bounded native transform held the PDFium document.
            check()?;
            let diagnostic=||anyhow!("source coordinates could not safely map to original PDF visible page");
            match converted{
                Ok(items) if items.len()==end-start=>{
                    for (&id,item) in ids[start..end].iter().zip(items){
                        results.insert(id,item.map_err(|_|diagnostic()));
                    }
                }
                _=>{
                    for &id in &ids[start..end]{results.insert(id,Err(diagnostic()));}
                }
            }
            start=end;
        }
    }
    Ok(results)
}

fn safe_relative(s: &str) -> Result<PathBuf> {
    let clean = s.replace('\\', "/");
    if clean.contains(':') || clean.starts_with('/') || clean.is_empty() {
        bail!("unsafe stored relative path")
    }
    let p = PathBuf::from(clean);
    if p.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("invalid relative path")
    };
    Ok(p)
}
fn resolve_attachment(
    source: &Source,
    item: &LegacyItem,
    attachment: &Attachment,
) -> Result<Option<PathBuf>> {
    let Some(path) = attachment.path.as_deref() else {
        return Ok(None);
    };
    if path.is_empty() {
        return Ok(None);
    }
    let candidate = if let Some(relative) = path.strip_prefix("storage:") {
        let key = safe_relative(&item.key)?;
        if key.components().count() != 1 {
            bail!("invalid Zotero attachment key")
        }
        source
            .root
            .join("storage")
            .join(key)
            .join(safe_relative(relative)?)
    } else if let Some(relative) = path.strip_prefix("attachments:") {
        // Resolve this Zotero preference only when user supplied an explicit
        // authorized base directory. Never infer it from the source DB.
        let Some(base) = source.linked_base.as_ref() else {
            return Ok(None);
        };
        base.join(safe_relative(relative)?)
    } else {
        let p = PathBuf::from(path);
        if !p.is_absolute() {
            return Ok(None);
        };
        p
    };
    let resolved = candidate
        .canonicalize()
        .with_context(|| format!("attachment {} is missing or unavailable", item.key))?;
    if !resolved.starts_with(&source.root)
        && !source
            .approved_linked_roots
            .iter()
            .any(|root| resolved.starts_with(root))
    {
        bail!("linked attachment lies outside explicitly authorized source/linked directories")
    }
    if path.starts_with("attachments:")
        && !source
            .linked_base
            .as_ref()
            .is_some_and(|base| resolved.starts_with(base))
    {
        bail!("base-relative linked attachment escaped its approved directory");
    }
    if path.starts_with("storage:") {
        let expected = source.root.join("storage").join(&item.key);
        if expected.canonicalize().ok().as_ref() != Some(&expected)
            || !resolved.starts_with(&expected)
        {
            bail!("managed attachment escaped its source storage directory")
        }
    }
    if !resolved.is_file() {
        bail!("attachment is not a regular file")
    }
    Ok(Some(resolved))
}

/// Verify every HTML snapshot resource remains stable during import, and never
/// follow symlinks out of the Zotero-managed snapshot directory.
fn snapshot_files(root:&Path,entry:&Path,check:&dyn Fn()->Result<()>)->Result<BTreeMap<PathBuf,String>>{
    snapshot_files_with_limit(root,entry,ImportUnitStage::MAX_VERIFIED_SNAPSHOT_RESOURCES,check)
}
fn snapshot_files_with_limit(root:&Path,primary:&Path,max_files:usize,check:&dyn Fn()->Result<()>)->Result<BTreeMap<PathBuf,String>>{
    fn walk(root:&Path,dir:&Path,primary:&Path,max_files:usize,out:&mut BTreeMap<PathBuf,String>,check:&dyn Fn()->Result<()>)->Result<()>{
        check()?;
        for entry in fs::read_dir(dir)? {
            check()?;
            let entry = entry?;
            let path = entry.path();
            let ty = entry.file_type()?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".zotero") || name == ".DS_Store" || name == "Thumbs.db" {
                continue;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if fs::symlink_metadata(&path)?.file_attributes() & 0x400 != 0 {
                    bail!("reparse point inside Zotero HTML snapshot");
                }
            }
            if ty.is_symlink() {
                bail!("symbolic link inside Zotero HTML snapshot")
            }
            if ty.is_dir() {
                walk(root,&path,primary,max_files,out,check)?;
            } else if ty.is_file() {
                anyhow::ensure!(out.len()<max_files,"reviewed snapshot resource count");
                let rel=path.strip_prefix(root)?.to_owned();
                let limit=ImportUnitStage::verified_snapshot_resource_byte_limit(&path,rel.as_path()==primary);
                out.insert(rel,hash_checked_bounded(&path,Some(limit),check)?);
            } else {
                bail!("nonregular file inside Zotero snapshot")
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(root,root,primary,max_files,&mut out,check)?;
    Ok(out)
}
/// The complete before-inventory already contains the primary HTML digest.
/// It is the same reviewed source authority used by the stage copy and
/// compared against the complete after-inventory; no extra primary pass.
fn review_snapshot(root:&Path,primary:&Path,check:&dyn Fn()->Result<()>)->Result<(BTreeMap<PathBuf,String>,String)>{
    let tree=snapshot_files(root,primary,check)?;
    let digest=tree.get(primary).context("Zotero snapshot primary entry missing from reviewed inventory")?.clone();
    Ok((tree,digest))
}
fn verify_snapshot_after(root:&Path,primary:&Path,before:&BTreeMap<PathBuf,String>,check:&dyn Fn()->Result<()>)->Result<()>{
    anyhow::ensure!(before==&snapshot_files(root,primary,check)?,"Zotero snapshot changed while copying");
    Ok(())
}

fn title_from(item: &LegacyItem, f: &Map<String, Value>, data: &LegacyData) -> String {
    for name in ["title", "caseName", "nameOfAct", "subject"] {
        if let Some(t) = f
            .get(name)
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
        {
            return t.to_owned();
        }
    }
    if let Some(n) = data.notes.get(&item.id) {
        if !n.title.trim().is_empty() {
            return n.title.clone();
        }
    }
    format!("Untitled {} ({})", item.kind, item.key)
}
fn provenance(source: &Source, item: &LegacyItem) -> Value {
    json!({"namespace":source.namespace,"library":item.library,"key":item.key,"format":"zotero-sqlite"})
}
fn note_link_targets(text: &str, scopes: &source_scope::Scopes, source_library: i64) -> Vec<Value> {
    if text.len() > 1024 * 1024 {
        return vec![];
    }
    // Scraper only parses the fragment, never opens the URL. This decodes
    // HTML entity-escaped ampersands in actual open-pdf href attributes.
    let html = scraper::Html::parse_fragment(text);
    let selector = scraper::Selector::parse("a[href]").unwrap();
    let mut canonical = BTreeMap::<String, Value>::new();
    for a in html.select(&selector) {
        if let Some(target) = a
            .value()
            .attr("href")
            .and_then(|uri| scopes.target(uri, source_library))
        {
            canonical.insert(target.to_string(), target);
        }
    }
    let selector = scraper::Selector::parse("[data-citation]").unwrap();
    for el in html.select(&selector) {
        for uri in note_html::citation_uris(el) {
            if let Some(target) = scopes.target(&uri, source_library) {
                canonical.insert(target.to_string(), target);
            }
        }
    }
    canonical.into_values().collect()
}
#[derive(Clone, Debug)]
struct NativeTarget {
    unit: String,
    internal: Option<String>,
    kind: String,
    source_library: i64,
    source_attachment_key: Option<String>,
    attachment_id: Option<String>,
    attachment_version: Option<u64>,
    page: Option<u32>,
    anchor: Option<litshop_pdf::PdfAnchor>,
}
fn normalized_native_anchor(
    annotation: &litshop_core::Annotation,
) -> Option<litshop_pdf::PdfAnchor> {
    if annotation.anchor["coordinate_space"] != "normalized-visible-top-left-v1" {
        return None;
    }
    let page = annotation.page?.checked_add(1)?;
    let rect = serde_json::from_value(annotation.anchor["rect"].clone()).ok()?;
    let rects = serde_json::from_value(annotation.anchor["rects"].clone()).unwrap_or_default();
    let anchor = litshop_pdf::PdfAnchor {
        page,
        rect,
        rects,
        quote: Some(annotation.text.clone()),
        prefix: None,
        suffix: None,
    };
    anchor.validate_geometry().ok()?;
    Some(anchor)
}
fn has_legacy_references(meta: &Value) -> bool {
    [
        "relations",
        "note_reference_links",
        "annotation_reference_links",
    ]
    .iter()
    .any(|f| meta[*f].as_array().is_some_and(|v| !v.is_empty()))
        || ["unresolved_annotations", "legacy_children"]
            .iter()
            .any(|f| {
                meta[*f]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|v| v["relations"].as_array().is_some_and(|v| !v.is_empty()))
            })
}
fn resolve_native_relations(library: &mut Library, namespace: &str, check: &dyn Fn() -> Result<()>) -> Result<(usize, usize)> {
    let mut targets: BTreeMap<String, Vec<NativeTarget>> = BTreeMap::new();
    let mut selected = Vec::new();
    for summary in library.list()? {
        check()?;
        let m = library.load(&summary.id)?;
        let Some(source) = m
            .metadata
            .extra
            .get("zotero_source")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            continue;
        };
        if source["namespace"].as_str() != Some(namespace) {
            continue;
        }

        let root_key = source["key"].as_str().unwrap_or("");
        let source_library = source["library"].as_i64().unwrap_or(0);
        let standalone_child =
            matches!(m.metadata.item_type.as_deref(), Some("attachment" | "note"));
        if !root_key.is_empty() && !standalone_child {
            targets
                .entry(root_key.to_owned())
                .or_default()
                .push(NativeTarget {
                    unit: m.id.clone(),
                    internal: Some(m.id.clone()),
                    kind: "literature_unit".into(),
                    source_library,
                    source_attachment_key: None,
                    attachment_id: None,
                    attachment_version: None,
                    page: None,
                    anchor: None,
                });
        }
        if let Some(meta) = m
            .metadata
            .extra
            .get("zotero_metadata")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            if has_legacy_references(&meta) {
                selected.push(m.id.clone());
            }
            for child in meta["legacy_children"].as_array().into_iter().flatten() {
                let Some(key) = child["source_key"].as_str() else {
                    continue;
                };
                if key == root_key && !standalone_child {
                    continue;
                }
                let source_kind = child["source_kind"].as_str().unwrap_or("unknown");
                let attachment = child
                    .get("attachment")
                    .and_then(|a| a.get("attachment_id"))
                    .and_then(Value::as_str)
                    .and_then(|id| m.attachments.iter().find(|a| a.id == id));
                let note = child
                    .get("note_id")
                    .and_then(Value::as_str)
                    .and_then(|id| m.notes.iter().find(|n| n.id == id));
                let id = attachment
                    .map(|a| a.id.clone())
                    .or_else(|| note.map(|n| n.id.clone()));
                targets
                    .entry(key.to_owned())
                    .or_default()
                    .push(NativeTarget {
                        unit: m.id.clone(),
                        internal: id,
                        kind: source_kind.to_owned(),
                        source_library,
                        source_attachment_key: None,
                        attachment_id: attachment.map(|a| a.id.clone()),
                        attachment_version: attachment.map(|a| a.version),
                        page: None,
                        anchor: None,
                    });
            }
        }
        for a in &m.annotations {
            if let Some(key) = a.anchor.get("source_key").and_then(Value::as_str) {
                if key != root_key {
                    targets
                        .entry(key.to_owned())
                        .or_default()
                        .push(NativeTarget {
                            unit: m.id.clone(),
                            internal: Some(a.id.clone()),
                            kind: "annotation".into(),
                            source_library,
                            source_attachment_key: a
                                .anchor
                                .get("attachment_source_key")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            attachment_id: Some(a.attachment_id.clone()),
                            attachment_version: Some(a.attachment_version),
                            page: a.page.and_then(|p| p.checked_add(1)),
                            anchor: normalized_native_anchor(a),
                        });
                }
            }
        }
    }
    let mut resolved = 0usize;
    let mut unresolved = 0usize;
    fn resolve_list(
        list: Option<&mut Value>,
        targets: &BTreeMap<String, Vec<NativeTarget>>,
        resolved: &mut usize,
        unresolved: &mut usize,
        source_library: i64,
    ) {
        for r in list.and_then(Value::as_array_mut).into_iter().flatten() {
            let target = r
                .get("unresolved_legacy_target")
                .cloned()
                .unwrap_or(Value::Null);
            let key = target.get("legacy_item_key").and_then(Value::as_str);
            if let Some(k) = key {
                let scope = target.get("scope_status").and_then(Value::as_str);
                let local = matches!(
                    scope,
                    Some("resolved_local_scope" | "local_database_reference")
                );
                let historical_unscoped = scope.is_none();
                if !local && !historical_unscoped {
                    r["native_target"] = json!({"status":"unresolved_source_scope_or_locator"});
                    *unresolved += 1;
                    continue;
                }
                let scope_id = target["legacy_library_id"].as_i64();
                let expected_attachment = target["legacy_attachment_key"].as_str();
                let expected_kind = target["expected_kind"].as_str();
                let expected_page = target["page"].as_u64().and_then(|p| u32::try_from(p).ok());
                let found = targets
                    .get(k)
                    .into_iter()
                    .flatten()
                    .filter(|candidate| {
                        (scope_id == Some(candidate.source_library)
                            || historical_unscoped && candidate.source_library == source_library)
                            && expected_attachment.is_none_or(|key| {
                                candidate.source_attachment_key.as_deref() == Some(key)
                            })
                            && expected_kind.is_none_or(|kind| candidate.kind == kind)
                            && expected_page.is_none_or(|page| {
                                candidate.kind != "annotation" || candidate.page == Some(page)
                            })
                    })
                    .collect::<Vec<_>>();
                match found.as_slice() {
                    [found] if found.internal.is_some() => {
                        r["native_target"] = json!({"status":"resolved","unit_id":found.unit,"target_id":found.internal,"kind":found.kind,
                            "attachment_id":found.attachment_id,"attachment_version":found.attachment_version,"page":found.page,"anchor":found.anchor});
                        *resolved += 1;
                    }
                    [found] => {
                        r["native_target"] = json!({"status":"metadata_only","unit_id":found.unit,"kind":found.kind});
                        *unresolved += 1;
                    }
                    [] => {
                        r["native_target"] = json!({"status":"missing_target"});
                        *unresolved += 1;
                    }
                    _ => {
                        r["native_target"] = json!({"status":"ambiguous_source_key"});
                        *unresolved += 1;
                    }
                }
            } else if target.get("external_uri").is_some() {
                r["native_target"] = json!({"status":"external_link"});
            } else {
                r["native_target"] = json!({"status":"unrecognized_legacy_target"});
                *unresolved += 1;
            }
        }
    }
    for id in selected {
        check()?;
        let manifest = library.load(&id)?;
        let mut md = manifest.metadata;
        let source_library = md
            .extra
            .get("zotero_source")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|s| s["library"].as_i64())
            .unwrap_or(0);
        let Some(raw) = md.extra.get("zotero_metadata").cloned() else {
            continue;
        };
        let mut meta: Value = serde_json::from_str(&raw)?;
        resolve_list(
            meta.get_mut("relations"),
            &targets,
            &mut resolved,
            &mut unresolved,
            source_library,
        );
        resolve_list(
            meta.get_mut("note_reference_links"),
            &targets,
            &mut resolved,
            &mut unresolved,
            source_library,
        );
        for child in meta
            .get_mut("legacy_children")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            resolve_list(
                child.get_mut("relations"),
                &targets,
                &mut resolved,
                &mut unresolved,
                source_library,
            );
        }
        for field in ["annotation_reference_links", "unresolved_annotations"] {
            for ann in meta
                .get_mut(field)
                .and_then(Value::as_array_mut)
                .into_iter()
                .flatten()
            {
                resolve_list(
                    ann.get_mut("relations"),
                    &targets,
                    &mut resolved,
                    &mut unresolved,
                    source_library,
                );
            }
        }
        project_note_links(library, &id, &mut meta)?;
        let updated = serde_json::to_string(&meta)?;
        if updated != raw {
            md.extra.insert("zotero_metadata".into(), updated);
            library.set_metadata(&id, md)?;
        }
    }
    Ok((resolved, unresolved))
}
/// Convert a located inert run into an actual native typed citation only if the
/// current immutable note document is still exactly the last importer projection.
/// This supports retry after interruption without overwriting a user's later
/// edits. Unresolved/unsupported locations remain visible inert labels.
fn project_note_links(library: &mut Library, unit: &str, meta: &mut Value) -> Result<()> {
    use litshop_pdf::notes::{BlockContent, Inline, InlineMarks, NoteDocument, SourceLink};
    let Some(links) = meta.get("note_reference_links").and_then(Value::as_array) else {
        return Ok(());
    };
    let mut by_note: BTreeMap<String, Vec<(usize, Value)>> = BTreeMap::new();
    for (index, link) in links.iter().enumerate() {
        if link.get("projection").is_some() && link["native_target"]["status"] == "resolved" {
            if let Some(note) = link["native_note_id"].as_str() {
                by_note
                    .entry(note.to_owned())
                    .or_default()
                    .push((index, link.clone()));
            }
        }
    }
    for (note_id, links) in by_note {
        let manifest = library.load(unit)?;
        let Some(note) = manifest.notes.iter().find(|n| n.id == note_id) else {
            continue;
        };
        let Some(expected) = meta["legacy_children"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|child| child["note_id"].as_str() == Some(&note_id))
            .and_then(|c| c["note_projection_document_sha256"].as_str())
            .map(str::to_owned)
        else {
            continue;
        };
        if note.document.as_ref().is_none_or(|d| d.sha256 != expected) {
            for (index, _) in links {
                meta["note_reference_links"][index]["projection_status"] =
                    json!("user_or_interrupted_document_changed");
            }
            continue;
        }
        let Some(raw) = library.load_note_document(unit, &note_id)? else {
            continue;
        };
        let mut doc: NoteDocument = serde_json::from_value(raw)?;
        let mut changed = false;
        for (index, link) in links {
            let target = &link["native_target"];
            let projection = &link["projection"];
            let Some(label) = projection["label"].as_str() else {
                continue;
            };
            let Some(target_unit) = target["unit_id"].as_str() else {
                continue;
            };
            let kind = target["kind"].as_str().unwrap_or("");
            if !matches!(kind, "literature_unit" | "attachment" | "annotation") {
                meta["note_reference_links"][index]["projection_status"] =
                    json!("native_note_target_not_inline_addressable");
                continue;
            }
            let attachment_id = target["attachment_id"].as_str().map(str::to_owned);
            let page = target["page"]
                .as_u64()
                .or_else(|| link["unresolved_legacy_target"]["page"].as_u64())
                .and_then(|p| u32::try_from(p).ok())
                .filter(|_| attachment_id.is_some());
            let anchor =
                serde_json::from_value::<litshop_pdf::PdfAnchor>(target["anchor"].clone()).ok();
            let source = SourceLink {
                unit_id: target_unit.to_owned(),
                attachment_id,
                attachment_version: target["attachment_version"].as_u64(),
                delta_id: None,
                page,
                timestamp_ms: None,
                end_timestamp_ms: None,
                chapter: None,
                fragment: None,
                annotation_id: if kind == "annotation" {
                    target["target_id"].as_str().map(str::to_owned)
                } else {
                    None
                },
                unit_revision:None,annotation_sha256:None,source_sha256:None,
                block_id: None,
                anchor,
                label: label.to_owned(),
            };
            let Some(block_id) = projection["block_id"].as_str() else {
                continue;
            };
            let Some(block) = doc.blocks.iter_mut().find(|b| b.id.to_string() == block_id) else {
                continue;
            };
            if let Some(resource_id) = projection["image_resource_id"].as_str() {
                // An image's provenance must identify an exact attachment or
                // annotation. Generic item links are retained in legacy
                // metadata but cannot establish the image's source locator.
                if !matches!(kind, "attachment" | "annotation") || source.attachment_id.is_none() {
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("image_source_not_attachment");
                    continue;
                }
                let BlockContent::Image {
                    resource_id: current_id,
                    alt,
                    source: current,
                } = &mut block.content
                else {
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("projection_position_changed");
                    continue;
                };
                if current_id != resource_id || alt != label {
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("projection_position_changed");
                    continue;
                }
                if current.as_ref() == Some(&source) {
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("native_image_reference");
                    continue;
                }
                if current.is_some() {
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("projection_position_changed");
                    continue;
                }
                *current = Some(source);
                if doc.validate().is_err() {
                    if let Some(block) =
                        doc.blocks.iter_mut().find(|b| b.id.to_string() == block_id)
                    {
                        if let BlockContent::Image { source, .. } = &mut block.content {
                            *source = None;
                        }
                    }
                    meta["note_reference_links"][index]["projection_status"] =
                        json!("unsupported_native_locator");
                    continue;
                }
                meta["note_reference_links"][index]["projection_status"] =
                    json!("native_image_reference");
                changed = true;
                continue;
            }
            let items = match &mut block.content {
                BlockContent::Paragraph { content }
                | BlockContent::Heading { content, .. }
                | BlockContent::Quote { content, .. }
                | BlockContent::Task { content, .. }
                    if projection["list_item"].is_null() =>
                {
                    Some(content)
                }
                BlockContent::Bulleted { items } | BlockContent::Numbered { items } => projection
                    ["list_item"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| items.get_mut(n)),
                _ => None,
            };
            let Some(run) = items.and_then(|v| {
                projection["run"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .and_then(|n| v.get_mut(n))
            }) else {
                continue;
            };
            if run.source_ref() == Some(&source) {
                meta["note_reference_links"][index]["projection_status"] =
                    json!("native_reference");
                continue;
            }
            // Do not overwrite another existing citation or unexpected text.
            let exact = matches!(run.clone().set_marks(InlineMarks::default()),Inline::Text{text}|Inline::Code{text} if text.as_str()==label);
            if !exact {
                meta["note_reference_links"][index]["projection_status"] =
                    json!("projection_position_changed");
                continue;
            }
            let previous = run.clone();
            *run = Inline::Citation { source }.add_marks(previous.marks());
            if doc.validate().is_err() {
                // The immutable projection remains authoritative on unsupported
                // locator/geometry/IDs. Restore this in-memory run, not the note.
                let block = doc
                    .blocks
                    .iter_mut()
                    .find(|b| b.id.to_string() == block_id)
                    .unwrap();
                let items = match &mut block.content {
                    BlockContent::Paragraph { content }
                    | BlockContent::Heading { content, .. }
                    | BlockContent::Quote { content, .. }
                    | BlockContent::Task { content, .. } => content,
                    BlockContent::Bulleted { items } | BlockContent::Numbered { items } => {
                        &mut items[projection["list_item"].as_u64().unwrap() as usize]
                    }
                    _ => unreachable!(),
                };
                items[projection["run"].as_u64().unwrap() as usize] = previous;
                meta["note_reference_links"][index]["projection_status"] =
                    json!("unsupported_native_locator");
                continue;
            }
            meta["note_reference_links"][index]["projection_status"] = json!("native_reference");
            changed = true;
        }
        if changed {
            let prior = doc.revision;
            doc.revision = prior
                .checked_add(1)
                .ok_or_else(|| anyhow!("note revision overflow"))?;
            let markdown = doc.to_markdown()?;
            library.update_structured_note(
                unit,
                &note_id,
                prior,
                &serde_json::to_value(doc)?,
                &markdown,
                &[],
            )?;
            let updated = library.load(unit)?;
            let digest = updated
                .notes
                .iter()
                .find(|n| n.id == note_id)
                .and_then(|n| n.document.as_ref())
                .map(|d| d.sha256.clone())
                .ok_or_else(|| anyhow!("updated native note missing"))?;
            if let Some(child) = meta["legacy_children"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .find(|c| c["note_id"].as_str() == Some(&note_id))
            {
                child["note_projection_document_sha256"] = json!(digest);
            }
        }
    }
    Ok(())
}
fn existing_sources(
    library: &Library,
    namespace: &str,
    check: &dyn Fn() -> Result<()>,
) -> Result<(BTreeSet<(String, i64, String)>, bool)> {
    let mut out = BTreeSet::new();
    let mut has_references = false;
    for item in library.list()? {
        check()?;
        let m = library.load(&item.id)?;
        if let Some(v) = m
            .metadata
            .extra
            .get("zotero_source")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        {
            if let (Some(ns), Some(lib), Some(key)) = (
                v.get("namespace").and_then(Value::as_str),
                v.get("library").and_then(Value::as_i64),
                v.get("key").and_then(Value::as_str),
            ) {
                out.insert((ns.to_owned(), lib, key.to_owned()));
                if ns == namespace && !has_references {
                    has_references = m
                        .metadata
                        .extra
                        .get("zotero_metadata")
                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                        .as_ref()
                        .is_some_and(has_legacy_references);
                }
            }
        }
    }
    Ok((out, has_references))
}
/// Import a Zotero data directory or sqlite file into independent native units.
/// The source is never modified. Existing migrated items are skipped by local
/// source namespace + source library + item key. This is initialization, not sync.
pub fn import_zotero(library: &mut Library, source: &Path) -> Result<ImportReport> {
    import_zotero_with_options(library, source, &ImportOptions::default())
}
pub fn import_zotero_with_options(
    library: &mut Library,
    source: &Path,
    options: &ImportOptions,
) -> Result<ImportReport> {
    import_zotero_with_progress(library, source, options, |_| Ok(()))
}
/// The observer is called with actual completed or beginning work. Errors from
/// cancellation boundaries stop import before another publication; detailed
/// completion notifications cannot retroactively cancel already completed work.
/// File/note/annotation results describe isolated staging, not committed units.
/// Conversion details may interleave across independent units; Units and
/// UnitFinished remain source-ordered, and only the coordinator invokes the observer.
/// Only UnitFinished::Imported counts as a durable independent unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentProgressStatus {
    Verified,
    LinkOnly,
    Unresolved,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnnotationProgressStatus {
    Converted,
    UnresolvedGeometry,
    MissingAttachment,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitProgressStatus {
    Imported,
    AlreadyImported,
    UnattachedAnnotation,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportProgress {
    Snapshot,
    Grouped {
        total: usize,
    },
    Units {
        done: usize,
        total: usize,
    },
    UnitStarted {
        key: String,
        title: String,
    },
    AttachmentStarted {
        key: String,
        name: Option<String>,
    },
    AttachmentFinished {
        key: String,
        name: Option<String>,
        status: AttachmentProgressStatus,
    },
    NoteFinished {
        key: String,
        structured: bool,
    },
    AnnotationFinished {
        key: String,
        status: AnnotationProgressStatus,
    },
    UnitFinished {
        key: String,
        title: String,
        status: UnitProgressStatus,
        attachments: usize,
        notes: usize,
        annotations: usize,
    },
    Relations,
    RelationsFinished {
        resolved: usize,
        unresolved: usize,
    },
    Index,
    /// Emitted after durable import and verified projection reconciliation. Counts
    /// come from the actual report, not estimates or file-copy percentages.
    Finished {
        imported: usize,
        skipped: usize,
        attachments: usize,
        notes: usize,
        annotations: usize,
        unresolved: usize,
        skipped_deleted: usize,
        index_warning_count: usize,
    },
}
impl ImportProgress {
    pub fn is_cancel_boundary(&self) -> bool {
        matches!(
            self,
            Self::Snapshot
                | Self::Grouped { .. }
                | Self::Units { .. }
                | Self::UnitStarted { .. }
                | Self::AttachmentStarted { .. }
                | Self::Relations
                | Self::Index
        )
    }
    /// Display labels are metadata only; never show attachment paths, arbitrary
    /// error strings, note bodies, or absolute source paths in the live log.
    /// Bound even callers' constructed events so the consumer's ring is safe.
    pub fn bounded_for_display(mut self) -> Self {
        match &mut self {
            Self::UnitStarted { key, title } | Self::UnitFinished { key, title, .. } => {
                *key = progress_key(key);
                *title = progress_title(title);
            }
            Self::AttachmentStarted { key, name } | Self::AttachmentFinished { key, name, .. } => {
                *key = progress_key(key);
                *name = name.as_deref().and_then(progress_attachment_name);
            }
            Self::NoteFinished { key, .. } | Self::AnnotationFinished { key, .. } => {
                *key = progress_key(key)
            }
            _ => {}
        }
        self
    }
}
fn progress_key(raw: &str) -> String {
    if !raw.is_empty()
        && raw.len() <= 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        raw.to_owned()
    } else {
        "[invalid key]".to_owned()
    }
}
fn path_like_label(raw: &str) -> bool {
    raw.split_whitespace().any(|part| {
        let part = part.trim_start_matches(['"', '\'', '(', '[']);
        let b = part.as_bytes();
        (part.len() > 1 && (part.starts_with('/') || part.starts_with('\\')))
            || part
                .get(..5)
                .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
            || (b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'/' | b'\\'))
    })
}
fn progress_title(raw: &str) -> String {
    if path_like_label(raw) {
        return "[title omitted]".to_owned();
    }
    let mut title = String::new();
    for ch in raw.chars() {
        // Strip controls and bidi/invisible formatting characters to avoid
        // multi-line log spoofing, keeping ordinary Unicode titles readable.
        let ch = if ch.is_control()
            || matches!(ch,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
        {
            ' '
        } else {
            ch
        };
        if title.len() + ch.len_utf8() > 253 {
            title.push('…');
            break;
        }
        title.push(ch);
    }
    title.trim().to_owned()
}
fn progress_attachment_name(raw: &str) -> Option<String> {
    // A basename is allowed only after path resolution or for the managed
    // storage: field; never derive display names from denied external paths.
    if raw.contains(['/', '\\']) || raw == "." || raw == ".." || path_like_label(raw) {
        return None;
    }
    let name = progress_title(raw);
    (!name.is_empty()).then_some(name)
}
fn notify_progress(
    progress: &mut impl FnMut(ImportProgress) -> Result<()>,
    event: ImportProgress,
) -> Result<()> {
    let boundary = event.is_cancel_boundary();
    let result = progress(event.bounded_for_display());
    if boundary {
        result
    } else {
        Ok(())
    }
}
/// Finalize against durable unit heads; derived parser limits do not roll back
/// publication. Never relax integrity, pending-recovery, or identity checks.
fn finish_import_index(library: &mut Library) -> Result<Vec<ImportIndexWarning>> {
    let mut refresh = library.refresh_projection(false)?;
    // A broken projection or a pending unit can require a full reconciliation.
    // Verified parser limitations alone never trigger an expensive second pass.
    if refresh.pending != 0 || library.verify_index().is_err() {
        refresh = library.refresh_projection(true)?;
        library.verify_index()?;
    }
    anyhow::ensure!(refresh.pending == 0, "import index still has pending units");
    if refresh.warnings.is_empty() {
        return Ok(vec![]);
    }
    anyhow::ensure!(library.projection_has_only_verified_derived_source_warnings()?,
        "some units could not be indexed: {}", refresh.warnings.join("; "));
    // This public check includes the recovery journal guard and compares indexed
    // IDs with the authoritative heads when derived warnings are present.
    library.list_unit_ids()?;
    // refresh may also carry recovery diagnostics outside the persisted index
    // generation. Never downgrade those to an attachment parser warning.
    refresh.warnings.iter().map(|w| ImportIndexWarning::from_verified_warning(w)).collect()
}

pub fn import_zotero_with_progress(
    library: &mut Library,
    source: &Path,
    options: &ImportOptions,
    progress: impl FnMut(ImportProgress) -> Result<()>,
) -> Result<ImportReport> {
    import_zotero_with_progress_and_cancel(library, source, options, progress, || Ok(()))
}

/// Cancellation is a read-only, thread-safe owner checkpoint, independent
/// of detail callbacks. Workers never invoke the progress observer. The
/// caller may return a typed cancellation error that remains intact.
pub fn import_zotero_with_progress_and_cancel(
    library: &mut Library, source: &Path, options: &ImportOptions,
    progress: impl FnMut(ImportProgress) -> Result<()>,
    check: impl Fn() -> Result<()> + Sync,
) -> Result<ImportReport> {
    import_zotero_with_workers_impl(
        library, source, options, progress, parallel_import::default_workers(), &check,
        #[cfg(test)]
        None,
    )
}

#[cfg(test)]
fn import_zotero_with_workers(
    library: &mut Library,
    source: &Path,
    options: &ImportOptions,
    progress: impl FnMut(ImportProgress) -> Result<()>,
    workers: usize,
) -> Result<ImportReport> {
    import_zotero_with_workers_impl(
        library, source, options, progress, workers, &|| Ok(()),
        #[cfg(test)]
        None,
    )
}

fn import_zotero_with_workers_impl(
    library: &mut Library,
    source: &Path,
    options: &ImportOptions,
    mut progress: impl FnMut(ImportProgress) -> Result<()>,
    workers: usize,
    check: &(dyn Fn() -> Result<()> + Sync),
    #[cfg(test)] panic_on_key: Option<&str>,
) -> Result<ImportReport> {
    check()?;
    // Authority can be independently durable but absent from the SQLite
    // view after a failed projection. Recover before reading source
    // identities or creating new authority; never dedup a dirty view.
    library.reconcile_import_retry()?;
    check()?;
    notify_progress(&mut progress, ImportProgress::Snapshot)?;
    let source = Source::locate(source, options)?;
    let temp = tempfile::tempdir().context("create private migration staging")?;
    let db = snapshot_checked(&source, temp.path(), check).context("create source snapshot")?;
    let conn = Connection::open_with_flags(
        &db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let integrity: String = conn.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if integrity != "ok" {
        bail!("Zotero snapshot integrity check failed: {integrity}")
    }
    check()?;
    let data = LegacyData::read(&conn,check)?;
    check()?;
    let reader = MetadataReader::new(&conn)?;
    let scopes = source_scope::Scopes::read(&conn)?;
    let known = data
        .items
        .iter()
        .map(|i| (i.id, i.library))
        .collect::<BTreeMap<_, _>>();
    let mut groups: BTreeMap<i64, Vec<&LegacyItem>> = BTreeMap::new();
    let mut report = ImportReport::default();
    if table(&conn, "deletedItems")? {
        report.skipped_deleted = conn.query_row("SELECT count(*) FROM deletedItems", [], |r| {
            r.get::<_, i64>(0)
        })? as usize;
    }
    for item in &data.items {
        check()?;
        if let Some(root) = data.root(item.id, &known) {
            groups.entry(root).or_default().push(item);
        } else {
            report.diagnostics.push(format!(
                "{}: orphaned/deleted-parent, circular or cross-library relation; not auto-imported",
                item.key
            ));
        }
    }
    // Legacy records remain unsupported for rendering, even where their raw
    // evidence can be preserved in the owning unit. Count unbound and
    // orphaned-parent records separately rather than claim they were migrated.
    let legacy = &data.legacy_annotation_records;
    if legacy.total > 0 {
        let grouped = groups.values().flat_map(|members| members.iter())
            .map(|item| legacy.for_attachment(item.id).len()).sum::<usize>();
        report.unsupported_records += legacy.total;
        report.diagnostics.push(format!(
            "{} legacy annotation/highlight records: {} eligible for exact inert unit receipts (no native geometry); {} cannot be bound to imported units ({} missing/nonattachment/deleted item IDs). Older completed imports are not rewritten automatically.",
            legacy.total, grouped, legacy.total - grouped, legacy.unbound
        ));
    }
    let total = groups.len();
    notify_progress(&mut progress, ImportProgress::Grouped { total })?;
    let native_collections = migrate_collections(&reader, &source, library, &mut report, check)?;
    saved_search_receipts::migrate(&conn, &source, library, &mut report, check)?;
    data.feed_data.report_and_migrate(&source,library,&mut report,&groups,check)?;
    let has_references = parallel_import::import_units(
        library, &db, &source, &data, &reader, &scopes,
        &native_collections, groups, &mut report, &mut progress, workers, check,
        #[cfg(test)]
        panic_on_key,
    )?;
    // Source hashes, durable publication, and final index reconstruction are
    // unchanged. The bounded conversion pipeline has already closed all workers.
    if has_references {
        notify_progress(&mut progress, ImportProgress::Relations)?;
        let (resolved, unresolved) = resolve_native_relations(library, &source.namespace, check)?;
        report.resolved_relations = resolved;
        report.unresolved_relations = unresolved;
        notify_progress(
            &mut progress,
            ImportProgress::RelationsFinished {
                resolved,
                unresolved,
            },
        )?;
    }
    check()?;
    notify_progress(&mut progress, ImportProgress::Index)?;
    report.index_warnings = finish_import_index(library)?;
    notify_progress(
        &mut progress,
        ImportProgress::Finished {
            imported: report.imported_units,
            skipped: report.skipped_units,
            attachments: report.attachments,
            notes: report.notes,
            annotations: report.annotations,
            unresolved: report
                .unresolved_annotation_geometry
                .saturating_add(report.unresolved_relations),
            skipped_deleted: report.skipped_deleted,
            index_warning_count: report.index_warnings.len(),
        },
    )?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(conn: &Connection) -> Result<()> {
        // Minimal synthetic schema with the documented input table/column names.
        // This is a test fixture, not Zotero's schema or any application code.
        conn.execute_batch("CREATE TABLE items(itemID INTEGER PRIMARY KEY,libraryID INTEGER,itemTypeID INTEGER,key TEXT,dateAdded TEXT,dateModified TEXT);
        CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT); CREATE TABLE itemTypesCombined(itemTypeID INTEGER,typeName TEXT);
        INSERT INTO itemTypes VALUES(1,'journalArticle'),(2,'attachment'),(3,'note'),(4,'annotation');
        INSERT INTO items VALUES (1,1,1,'ARTICLE1','2024','2025'),(2,1,2,'PDF00001','2024','2025'),(3,1,3,'NOTE0001','2024','2025'),(4,1,4,'ANN00001','2024','2025'),(5,1,2,'HTML0001','2024','2025'),(6,1,2,'MISSING1','2024','2025'),(7,1,3,'STANDAL1','2024','2025'),(8,1,1,'DELETED1','2024','2025');
        CREATE TABLE deletedItems(itemID INTEGER); INSERT INTO deletedItems VALUES(8);
        CREATE TABLE itemData(itemID INTEGER,fieldID INTEGER,valueID INTEGER);
        CREATE TABLE itemDataValues(valueID INTEGER,value TEXT);
        CREATE TABLE fields(fieldID INTEGER,fieldName TEXT); CREATE TABLE fieldsCombined(fieldID INTEGER,fieldName TEXT);
        INSERT INTO fields VALUES(1,'title'),(2,'DOI'),(3,'publicationTitle'),(4,'ISBN'),(5,'extra');
        INSERT INTO itemDataValues VALUES(1,'Study A'),(2,'https://doi.org/10.1000/EXAMPLE'),(3,'Journal A'),(4,'ISBN-10: 0-306-40615-2'),(5,'PMID: 000123
arXiv: 2401.01234v2
Citation Key: Doe2024'),(6,'Opaque schema field');
        INSERT INTO itemData VALUES(1,1,1),(1,2,2),(1,3,3),(1,4,4),(1,5,5),(1,999,6);
        CREATE TABLE itemNotes(itemID INTEGER,parentItemID INTEGER,note TEXT,title TEXT);
        INSERT INTO itemNotes VALUES(3,1,'<p>note <a href=\"zotero://select/library/items/STANDAL1\">link</a></p>','Note'),(7,NULL,'<p>standalone</p>','Standalone');
        CREATE TABLE itemAttachments(itemID INTEGER,parentItemID INTEGER,path TEXT,contentType TEXT,linkMode INTEGER);
        INSERT INTO itemAttachments VALUES(2,1,'storage:source.pdf','application/pdf',0),(5,1,'storage:page.html','text/html',1),(6,1,'storage:missing.pdf','application/pdf',0);
        CREATE TABLE itemAnnotations(itemID INTEGER,parentItemID INTEGER,type INTEGER,text TEXT,comment TEXT,color TEXT,position TEXT);
        INSERT INTO itemAnnotations VALUES(4,2,1,'text','comment','#abcdef','{\"pageIndex\":0,\"rects\":[]}');
        CREATE TABLE creators(creatorID INTEGER,firstName TEXT,lastName TEXT,fieldMode INTEGER);
        CREATE TABLE itemCreators(itemID INTEGER,creatorID INTEGER,creatorTypeID INTEGER,orderIndex INTEGER);
        CREATE TABLE creatorTypes(creatorTypeID INTEGER,creatorType TEXT);
        INSERT INTO creators VALUES(1,'Alice','Example',0);INSERT INTO creatorTypes VALUES(1,'author');INSERT INTO itemCreators VALUES(1,1,1,0);
        CREATE TABLE tags(tagID INTEGER,name TEXT); CREATE TABLE itemTags(itemID INTEGER,tagID INTEGER,type INTEGER);
        INSERT INTO tags VALUES(1,'research'); INSERT INTO itemTags VALUES(1,1,0);
        CREATE TABLE collections(collectionID INTEGER,key TEXT,collectionName TEXT,parentCollectionID INTEGER);
        CREATE TABLE collectionItems(collectionID INTEGER,itemID INTEGER,orderIndex INTEGER);
        INSERT INTO collections VALUES(1,'PARENT01','Parent',NULL),(2,'CHILD001','Child',1);
        INSERT INTO collectionItems VALUES(2,1,0);
        CREATE TABLE itemRelations(itemID INTEGER,predicateID INTEGER,object TEXT); CREATE TABLE relationPredicates(predicateID INTEGER,predicate TEXT);
        INSERT INTO relationPredicates VALUES(1,'dc:relation');INSERT INTO itemRelations VALUES(1,1,'http://zotero.org/users/999/items/DELETED1'),(1,1,'http://zotero.org/users/999/items/STANDAL1');")?;
        Ok(())
    }
    #[test]
    fn managed_snapshot_primary_review_bounds_and_mutation_are_exact()->Result<()>{
        let temp=tempfile::tempdir()?;
        let mut lib=Library::open(temp.path().join("library"))?;
        let source=temp.path().join("snapshot");
        fs::create_dir_all(source.join("nested"))?;
        let primary=Path::new("index.html");
        let html=b"<p>first</p>";
        let resource=b"body{}";
        fs::write(source.join(primary),html)?;
        fs::write(source.join("nested/site.css"),resource)?;
        fs::write(source.join(".zotero-private"),b"ignored")?;
        let check=||Ok(());
        let (before,primary_sha)=review_snapshot(&source,primary,&check)?;
        assert_eq!(before.len(),2);
        assert_eq!(primary_sha,hex::encode(Sha256::digest(html)));
        assert_eq!(before[primary],primary_sha);
        assert!(review_snapshot(&source,Path::new("missing.html"),&check).is_err());
        assert!(snapshot_files_with_limit(&source,primary,1,&check).is_err());
        assert_eq!(snapshot_files_with_limit(&source,primary,2,&check)?,before);
        assert!(hash_checked_bounded(&source.join(primary),Some((html.len()-1) as u64),&check).is_err());
        assert_eq!(hash_checked_bounded(&source.join(primary),Some(html.len() as u64),&check)?,primary_sha);
        assert_eq!(ImportUnitStage::verified_snapshot_resource_byte_limit(primary,true),litshop_core::MAX_HTML_ATTACHMENT_BYTES);

        // A primary change after the before-inventory cannot be accepted by
        // Core even if its byte length stays the same.
        let changed=b"<p>other</p>";
        assert_eq!(changed.len(),html.len());
        fs::write(source.join(primary),changed)?;
        let mut stage=lib.begin_import_unit("Changed primary")?;
        assert!(stage.add_verified_snapshot_checked(&source,primary,&before,&check).is_err());
        assert!(stage.load()?.attachments.is_empty());
        drop(stage);
        fs::write(source.join(primary),html)?;

        // The full post-copy inventory still rejects changed/added resources.
        let mut stage=lib.begin_import_unit("Changed resource")?;
        stage.add_verified_snapshot_checked(&source,primary,&before,&check)?;
        fs::write(source.join("nested/site.css"),b"body[]")?;
        assert!(verify_snapshot_after(&source,primary,&before,&check).is_err());
        fs::write(source.join("nested/site.css"),resource)?;
        fs::write(source.join("added.css"),b"x")?;
        assert!(verify_snapshot_after(&source,primary,&before,&check).is_err());
        fs::remove_file(source.join("added.css"))?;
        drop(stage);
        assert!(lib.list_unit_ids()?.is_empty());

        let mut stage=lib.begin_import_unit("Verified snapshot")?;
        stage.add_verified_snapshot_checked(&source,primary,&before,&check)?;
        verify_snapshot_after(&source,primary,&before,&check)?;
        let id=lib.publish_import_unit(stage,Metadata::default())?;
        let m=lib.load(&id)?;
        assert_eq!(m.attachments[0].sha256,primary_sha);
        assert_eq!(m.attachments[0].resources.len(),2);
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(source.join(primary))?,html);
        assert_eq!(fs::read(source.join("nested/site.css"))?,resource);
        assert_eq!(fs::read(source.join(".zotero-private"))?,b"ignored");
        Ok(())
    }

    #[test]
    fn zotero_annotation_relation_uses_exact_committed_ids()->Result<()>{
        let src=tempfile::tempdir()?;
        let db=src.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        fixture(&conn)?;
        conn.execute_batch(r#"INSERT INTO items VALUES(9,1,4,'ANN00002','2024','2025');
            INSERT INTO itemAnnotations VALUES(9,2,1,'second','comment','#abcdef','{"pageIndex":0,"rects":[]}');
            INSERT INTO itemRelations VALUES(4,1,'http://zotero.org/users/999/items/STANDAL1'),
                (9,1,'http://zotero.org/users/999/items/ARTICLE1');"#)?;
        drop(conn);
        let pdf=src.path().join("storage/PDF00001/source.pdf");
        fs::create_dir_all(pdf.parent().unwrap())?;
        let source_bytes=b"%PDF-1.7\nsynthetic original\n";
        fs::write(&pdf,source_bytes)?;
        let page=src.path().join("storage/HTML0001/page.html");
        fs::create_dir_all(page.parent().unwrap())?;
        fs::write(page,b"<p>managed snapshot</p>")?;
        let dst=tempfile::tempdir()?;
        let mut lib=Library::open(dst.path())?;
        let report=import_zotero(&mut lib,&db)?;
        assert_eq!(report.annotations,2);
        let item=lib.search("Study A")?.into_iter().find(|row|row.title=="Study A").context("fixture root missing")?;
        let unit=lib.load(&item.id)?;
        assert_eq!(unit.annotations.len(),2);
        assert_ne!(unit.annotations[0].id,unit.annotations[1].id);
        let meta:Value=serde_json::from_str(&unit.metadata.extra["zotero_metadata"])?;
        let links=meta["annotation_reference_links"].as_array().context("annotation references missing")?;
        assert_eq!(links.len(),2);
        for link in links {
            let stored=unit.annotations.iter().find(|a|
                a.anchor["source_key"]==link["source_annotation_key"]).context("committed annotation missing")?;
            assert_eq!(link["native_annotation_id"],stored.id);
            let relations=link["relations"].as_array().context("link relations missing")?;
            let raw=stored.anchor["relations"].as_array().context("stored annotation relations missing")?;
            assert_eq!(relations.len(),raw.len());
            for (r,a) in relations.iter().zip(raw){
                assert_eq!(r["unresolved_legacy_target"],a["unresolved_legacy_target"]);
                assert_eq!(r["predicate"],a["predicate"]);
            }
        }
        lib.verify_unit(&unit.id)?;
        lib.verify_index()?;
        assert_eq!(fs::read(pdf)?,source_bytes);
        Ok(())
    }

    #[test]
    fn duplicate_modern_annotation_item_identity_fails_before_publication() -> Result<()> {
        let source=tempfile::tempdir()?;
        let db=source.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        fixture(&conn)?;
        // Official schema uses itemID as primary key. Corrupted/manual
        // schemas must not silently choose one of two source records.
        conn.execute("INSERT INTO itemAnnotations SELECT * FROM itemAnnotations WHERE itemID=4",[])?;
        drop(conn);
        let before=hash(&db)?;
        let target=tempfile::tempdir()?;
        let mut lib=Library::open(target.path())?;
        let result=import_zotero(&mut lib,source.path());
        assert!(format!("{:#}",result.expect_err("ambiguous record identity")).contains("Duplicate Zotero annotation item identity"));
        assert!(lib.list()?.is_empty());
        assert_eq!(hash(&db)?,before);
        Ok(())
    }

    #[test]
    fn duplicate_note_or_attachment_identity_fails_before_publication() -> Result<()> {
        // The genuine Zotero schema normally prevents these duplicates with
        // a primary key. A readable hand-edited/legacy database need not.
        // Choosing either row would silently lose a note, file or parent.
        for (duplicate, error) in [
            (
                "INSERT INTO itemNotes VALUES(3,7,'<p>different note</p>','Different')",
                "Duplicate Zotero note item identity",
            ),
            (
                "INSERT INTO itemAttachments VALUES(2,7,'storage:different.pdf','application/pdf',0)",
                "Duplicate Zotero attachment item identity",
            ),
        ] {
            let source = tempfile::tempdir()?;
            let db = source.path().join("zotero.sqlite");
            let conn = Connection::open(&db)?;
            let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
            conn.execute_batch("PRAGMA wal_autocheckpoint=0")?;
            fixture(&conn)?;
            conn.execute(duplicate, [])?;
            let db_hash = hash(&db)?;
            let wal = sidecar(&db, "-wal");
            let wal_hash = hash(&wal)?;
            let target = tempfile::tempdir()?;
            let mut lib = Library::open(target.path())?;
            let organization = lib.organization_snapshot()?;
            let result = import_zotero(&mut lib, &db);
            assert!(
                format!("{:#}", result.expect_err("ambiguous child identity")).contains(error)
            );
            assert!(lib.list()?.is_empty());
            assert_eq!(fs::read_dir(target.path().join("units"))?.count(), 0);
            assert_eq!(lib.organization_snapshot()?, organization);
            assert_eq!(hash(&db)?, db_hash);
            assert_eq!(hash(&wal)?, wal_hash);
        }
        Ok(())
    }

    #[test]
    fn managed_video_bytes_survive_the_same_unit_and_independent_lit_recovery() -> Result<()> {
        let source = tempfile::tempdir()?;
        let db = rich_progress_source(source.path())?;
        let conn = Connection::open(&db)?;
        conn.execute_batch("INSERT INTO items VALUES(11,1,2,'VIDEO001','2024','2025');
            INSERT INTO itemAttachments VALUES(11,1,'storage:clip.mp4','video/mp4',0);")?;
        drop(conn);
        let clip = source.path().join("storage/VIDEO001/clip.mp4");
        fs::create_dir_all(clip.parent().unwrap())?;
        // An opaque, synthetic MP4-header file, not a decodable video.
        // This checks independent storage fidelity, not media playback.
        let bytes = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        fs::write(&clip, bytes)?;
        let db_hash = hash(&db)?;
        let clip_hash = hash(&clip)?;
        let target = tempfile::tempdir()?;
        let mut lib = Library::open(target.path())?;
        let report = import_zotero(&mut lib, &db)?;
        assert_eq!(report.imported_units, 2);
        assert_eq!(report.attachments, 3);
        let article = lib.list()?.into_iter().find(|i| i.title == "Study A").unwrap();
        let unit = lib.load(&article.id)?;
        let video = unit.attachments.iter().find(|a| a.file_name == "clip.mp4")
            .context("managed video is missing from parent literature unit")?;
        assert_eq!(video.media_type, "video/mp4");
        assert_eq!(video.sha256, clip_hash);
        assert_eq!(fs::read(lib.unit_path(&article.id)?.join(&video.relative_path))?.as_slice(), bytes.as_slice());
        assert_eq!(unit.attachments.len(), 3);
        assert_eq!(hash(&db)?, db_hash);
        assert_eq!(hash(&clip)?, clip_hash);
        lib.verify_unit(&article.id)?;
        let archive = target.path().join("study.lit");
        lib.export_lit(&article.id, &archive)?;
        let destination = tempfile::tempdir()?;
        let mut recovered = Library::open(destination.path())?;
        let id = recovered.import_lit(&archive)?;
        recovered.verify_unit(&id)?;
        let replica = recovered.load(&id)?;
        let recovered_video = replica.attachments.iter().find(|a| a.id == video.id)
            .context("video missing from independently restored unit")?;
        assert_eq!(recovered_video.sha256, clip_hash);
        assert_eq!(recovered_video.media_type, "video/mp4");
        assert_eq!(fs::read(recovered.unit_path(&id)?.join(&recovered_video.relative_path))?.as_slice(), bytes.as_slice());
        let repeat = import_zotero(&mut lib, source.path())?;
        assert_eq!(repeat.imported_units, 0);
        assert_eq!(repeat.skipped_units, 2);
        assert_eq!(hash(&db)?, db_hash);
        assert_eq!(hash(&clip)?, clip_hash);
        Ok(())
    }

    #[test]
    #[ignore = "requires trusted native PDFium"]
    fn modern_annotation_position_receipts_preserve_ambiguity_and_native_pdf_geometry() -> Result<()> {
        // Self-authored valid one-page PDF (not a Zotero source fixture).
        fn pdf_bytes()->Vec<u8>{
            let stream="BT /F1 18 Tf 20 60 Td (Synthetic original) Tj ET\n";
            let objects=[
                "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
                "<< /Type /Pages /Count 1 /Kids [3 0 R] >>".to_owned(),
                "<< /Type /Page /Parent 2 0 R /MediaBox [10 5 230 125] /CropBox [15 20 210 110] /Rotate 90 /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
                format!("<< /Length {} >>\nstream\n{}endstream",stream.len(),stream),
            ];
            let mut out=b"%PDF-1.4\n".to_vec();
            let mut offsets=Vec::new();
            for (i,object) in objects.iter().enumerate(){
                offsets.push(out.len());
                out.extend_from_slice(format!("{} 0 obj\n{}\nendobj\n",i+1,object).as_bytes());
            }
            let xref=out.len();
            out.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
            for offset in offsets {out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());}
            out.extend_from_slice(format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
            out
        }
        let source=tempfile::tempdir()?;
        let db=source.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        fixture(&conn)?;
        let valid=r#"{ "pageIndex":0, "rects":[[20.00,55,70,73]] }"#;
        let duplicate=r#"{"pageIndex":1,"\u0070ageIndex":0,"rects":[[20,55,70,73]]}"#;
        let malformed=r#"{"pageIndex":0,"rects":[[20,55,70,73]]"#;
        let nested=r#"{"pageIndex":0,"rects":[[20,55,70,73]],"meta":{"id":1,"id":2}}"#;
        conn.execute("UPDATE itemAnnotations SET position=?1 WHERE itemID=4",[valid])?;
        conn.execute_batch("INSERT INTO items VALUES
            (9,1,4,'ANN00002','2024','2025'),(10,1,4,'ANN00003','2024','2025'),
            (11,1,4,'ANN00004','2024','2025'),(12,1,4,'ANN00005','2024','2025'),
            (13,1,4,'ANN00006','2024','2025'),(14,1,4,'ANN00007','2024','2025'),
            (15,1,4,'ANN00008','2024','2025'),(16,1,4,'ANN00009','2024','2025');")?;
        for (id,parent,text,position) in [
            (9,2,"Ambiguous annotation",duplicate),
            (11,2,"Malformed annotation",malformed),
            (12,2,"Nested ambiguous annotation",nested),
            (13,6,"Missing original annotation",valid),
            (14,2,"second exact",r#"{"pageIndex":0,"rects":[[50,40,80,55]]}"#),
            (15,2,"off-crop invalid",r#"{"pageIndex":0,"rects":[[5,40,80,55]]}"#),
            (16,2,"third exact",r#"{"pageIndex":0,"rects":[[80,60,90,75]]}"#),
        ] {
            conn.execute("INSERT INTO itemAnnotations VALUES(?1,?2,1,?3,'comment','#abcdef',?4)",rusqlite::params![id,parent,text,position])?;
        }
        conn.execute("INSERT INTO itemAnnotations VALUES(10,2,1,'Encoding annotation','comment','#abcdef',CAST(X'ff00' AS TEXT))",[])?;
        drop(conn);
        let path=source.path().join("storage/PDF00001/source.pdf");
        fs::create_dir_all(path.parent().unwrap())?;
        let pdf=pdf_bytes();
        fs::write(&path,&pdf)?;
        let db_hash=hash(&db)?;
        let source_pdf_hash=hash(&path)?;
        let engine=litshop_pdf::PdfEngine::bind(None)?;
        let reference=engine.anchor_from_pdf_points(&path,1,&[[20.,55.,70.,73.]],Some("text".into()))?;
        let dest=tempfile::tempdir()?;
        let mut library=Library::open(dest.path())?;
        let report=import_zotero(&mut library,source.path())?;
        assert_eq!(report.annotations,8);
        assert_eq!(report.unresolved_annotation_geometry,6,"four unsafe positions, one off-crop rectangle, one unavailable original");
        let id=library.list()?.into_iter().find(|r|r.title=="Study A").unwrap().id;
        let m=library.load(&id)?;
        let find=|key:&str|m.annotations.iter().find(|a|a.anchor["source_key"]==key).unwrap();
        // Renderer/export consume normalized native Rect=[f32;4]. JSON's
        // decimal text -> f64 parser can move one f64 ULP even when the
        // original f32 is identical. Require the exact native bits, shape,
        // count and order after decoding, not an epsilon comparison.
        fn assert_rect_bits(stored:&Value,expected:&litshop_pdf::Rect){
            let coords=stored.as_array().expect("stored native rectangle");
            assert_eq!(coords.len(),expected.len());
            for (coord,native) in coords.iter().zip(expected){
                let parsed=coord.as_f64().expect("numeric native coordinate");
                assert!(parsed.is_finite()&&native.is_finite());
                assert_eq!((parsed as f32).to_bits(),native.to_bits());
            }
        }
        fn assert_rects_bits(stored:&Value,expected:&[litshop_pdf::Rect]){
            let rects=stored.as_array().expect("stored native rectangles");
            assert_eq!(rects.len(),expected.len());
            for (rect,native) in rects.iter().zip(expected){assert_rect_bits(rect,native);}
        }
        let good=find("ANN00001");
        assert_eq!(good.page,Some(0));
        assert_eq!(good.anchor["geometry_status"],"normalized");
        assert_eq!(good.anchor["source_position_status"],"parsed");
        assert_eq!(good.anchor["source_position_v1"]["value"],valid);
        assert_eq!(good.anchor["position"],serde_json::from_str::<Value>(valid)?);
        assert_rect_bits(&good.anchor["rect"],&reference.rect);
        assert_rects_bits(&good.anchor["rects"],reference.effective_rects());
        for (key,rect,quote) in [
            ("ANN00007",[50.,40.,80.,55.],"second exact"),
            ("ANN00009",[80.,60.,90.,75.],"third exact"),
        ]{
            let expected=engine.anchor_from_pdf_points(&path,1,&[rect],Some(quote.into()))?;
            let actual=find(key);
            assert_eq!(actual.anchor["geometry_status"],"normalized");
            assert_rect_bits(&actual.anchor["rect"],&expected.rect);
            assert_rects_bits(&actual.anchor["rects"],expected.effective_rects());
            assert_eq!(actual.anchor["quote"],json!(expected.quote));
        }
        let off_crop=find("ANN00008");
        assert_eq!(off_crop.anchor["source_position_status"],"parsed");
        assert_eq!(off_crop.anchor["geometry_status"],"unresolved");
        assert_eq!(off_crop.anchor["position"]["rects"],json!([[5,40,80,55]]));
        assert!(off_crop.anchor.get("coordinate_space").is_none());
        assert_eq!(m.annotations.iter().map(|a|a.anchor["source_key"].as_str().unwrap()).collect::<Vec<_>>(),
            vec!["ANN00001","ANN00002","ANN00003","ANN00004","ANN00005","ANN00007","ANN00008","ANN00009"]);
        assert_eq!(m.annotations.iter().map(|a|&a.id).collect::<BTreeSet<_>>().len(),8);
        for (key,status,raw) in [
            ("ANN00002","ambiguous_duplicate_key",Some(duplicate)),
            ("ANN00003","invalid_utf8",None),
            ("ANN00004","invalid_json",Some(malformed)),
            ("ANN00005","ambiguous_duplicate_key",Some(nested)),
        ] {
            let a=find(key);
            assert_eq!(a.anchor["geometry_status"],"unresolved");
            assert_eq!(a.anchor["source_position_status"],status);
            assert!(a.page.is_none());
            assert!(a.anchor["position"].is_null());
            assert!(a.anchor.get("coordinate_space").is_none());
            assert!(a.anchor.get("rects").is_none());
            if let Some(raw)=raw {assert_eq!(a.anchor["source_position_v1"]["value"],raw);}
            else {assert_eq!(a.anchor["source_position_v1"],json!({"type":"text","encoding":"hex","value":"ff00"}));}
        }
        let extra:Value=serde_json::from_str(&m.metadata.extra["zotero_metadata"])?;
        let missing=extra["unresolved_annotations"].as_array().unwrap().iter().find(|a|a["source_key"]=="ANN00006").unwrap();
        assert_eq!(missing["source_position_v1"]["value"],valid);
        assert_eq!(missing["geometry_status"],"unresolved_missing_attachment");
        let attachment=m.attachments.iter().find(|a|a.file_name=="source.pdf").unwrap();
        assert_eq!(attachment.sha256,source_pdf_hash);
        library.verify_unit(&id)?;
        let before=library.search("Ambiguous annotation")?.into_iter().map(|r|r.id).collect::<Vec<_>>();
        assert!(before.contains(&id));
        let export=tempfile::tempdir()?;
        let archive=export.path().join("paper.lit");
        library.export_lit(&id,&archive)?;
        let restore=tempfile::tempdir()?;
        let mut independent=Library::open(restore.path())?;
        assert_eq!(independent.import_lit(&archive)?,id);
        independent.rebuild_index()?;
        independent.verify_index()?;
        independent.verify_unit(&id)?;
        let restored=independent.load(&id)?;
        assert_eq!(serde_json::to_value(&restored.annotations)?,serde_json::to_value(&m.annotations)?);
        assert_eq!(restored.metadata.extra["zotero_metadata"],m.metadata.extra["zotero_metadata"]);
        assert_eq!(independent.search("Ambiguous annotation")?.into_iter().map(|r|r.id).collect::<Vec<_>>(),before);
        assert_eq!(hash(&db)?,db_hash);
        assert_eq!(hash(&path)?,source_pdf_hash);
        assert_eq!(fs::read(&path)?,pdf);
        Ok(())
    }

    #[test]
    fn feed_receipts_preserve_entry_and_subscription_state_without_url_credentials() -> Result<()> {
        use litshop_core::FeedArchiveCell;
        let source=tempfile::tempdir()?;
        let db=source.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        fixture(&conn)?;
        conn.execute_batch("DELETE FROM items; DELETE FROM itemData; DELETE FROM collections;
            INSERT INTO items VALUES(10,10,1,'FEED0001','2024','2025'),(11,20,1,'FEED0002','2024','2025'),(12,99,1,'FEED0003','2024','2025'),(8,10,1,'DELETED1','2024','2025');
            INSERT INTO fields VALUES(6,'url');
            INSERT INTO itemDataValues VALUES(101,'Feed paper one'),(102,'Feed paper two'),(103,'Feed paper three'),(104,'https://example.org/public-paper'),(105,'10.1000/feed-public');
            INSERT INTO itemData VALUES(10,1,101),(11,1,102),(12,1,103),(10,6,104),(10,2,105);
            CREATE TABLE feeds(libraryID INTEGER PRIMARY KEY,name TEXT NOT NULL,url TEXT NOT NULL,lastUpdate TIMESTAMP,lastCheck TIMESTAMP,lastCheckError TEXT,cleanupReadAfter INT,cleanupUnreadAfter INT,refreshInterval INT);
            INSERT INTO feeds VALUES(10,'Science daily','https://user:secret-feed-pass@example.invalid/private/feed?token=secret-feed-token','2026-01-02 03:04:05','2026-01-03 09:00:00','failed https://example.invalid/?token=secret-error-token',7,30,60),
                (20,'https://example.invalid/secret-name-token','https://example.invalid/secret-path-token',NULL,NULL,NULL,0,15,30),
                (30,'Empty feed','https://example.invalid/secret-empty-token',NULL,NULL,NULL,NULL,NULL,NULL);
            CREATE TABLE feedItems(itemID INTEGER PRIMARY KEY,guid TEXT NOT NULL UNIQUE,readTime TIMESTAMP,translatedTime TIMESTAMP);
            INSERT INTO feedItems VALUES(10,'urn:uuid:feed-item-one','2026-01-05 01:02:03',NULL),
                (11,'https://example.invalid/path?token=secret-guid-token',NULL,'2026-01-06T04:05:06Z'),
                (12,'entry-no-confirmed-subscription',123,NULL),
                (8,'deleted-entry',NULL,NULL),(999,'missing-entry',NULL,NULL);")?;
        drop(conn);
        let source_hash=hash(&db)?;
        let target=tempfile::tempdir()?;
        let mut lib=Library::open(target.path())?;
        let report=import_zotero(&mut lib,source.path())?;
        assert_eq!(report.imported_units,3);
        assert_eq!(report.unsupported_records,8);
        assert!(report.diagnostics.iter().any(|d|d.contains("3 eligible") && d.contains("2 cannot") && d.contains("1 potential-secret GUID")));
        assert!(report.diagnostics.iter().any(|d|d.contains("3 subscription endpoints") && d.contains("1 raw errors") && d.contains("1 unsafe names")));
        let org=lib.organization_snapshot()?;
        assert!(org.saved_searches.is_empty());
        assert_eq!(org.source_feed_subscription_receipts.len(),3);
        let first=org.source_feed_subscription_receipts.iter().find(|r|r.source_library_id==10).unwrap();
        assert_eq!(first.fields.name,FeedArchiveCell::Text("Science daily".into()));
        assert_eq!(first.fields.cleanup_read_after,FeedArchiveCell::Integer(7));
        assert_eq!(first.fields.last_update,FeedArchiveCell::Text("2026-01-02 03:04:05".into()));
        assert!(first.fields.endpoint_present_but_withheld && first.fields.last_check_error_present_but_withheld);
        let second=org.source_feed_subscription_receipts.iter().find(|r|r.source_library_id==20).unwrap();
        assert_eq!(second.fields.name,FeedArchiveCell::WithheldPotentialSecret);
        let bad_markers=["secret-feed-pass","secret-feed-token","secret-error-token","secret-name-token","secret-path-token","secret-empty-token","secret-guid-token"];
        let org_bytes=serde_json::to_string(&org)?;
        assert!(bad_markers.iter().all(|secret|!org_bytes.contains(secret)));
        let one=lib.search("Feed paper one")?[0].id.clone();
        let two=lib.search("Feed paper two")?[0].id.clone();
        let three=lib.search("Feed paper three")?[0].id.clone();
        let receipt=|library:&Library,id:&str|->Result<Value>{
            let m=library.load(id)?;
            let raw:Value=serde_json::from_str(&m.metadata.extra["zotero_metadata"])?;
            let entries=raw["source_feed_entry_receipts_v1"].as_array().unwrap();
            assert_eq!(entries.len(),1);
            Ok(entries[0].clone())
        };
        let a=receipt(&lib,&one)?;
        let b=receipt(&lib,&two)?;
        let c=receipt(&lib,&three)?;
        assert_eq!(a["source_item_key"],"FEED0001");
        assert_eq!(a["source_library_id"],10);
        assert_eq!(a["source_namespace"],first.source_namespace);
        assert_eq!(a["source_subscription_library_confirmed"],true);
        assert_eq!(a["guid"]["value"],"urn:uuid:feed-item-one");
        assert_eq!(a["read_time"]["value"],"2026-01-05 01:02:03");
        assert_eq!(a["translated_time"]["type"],"null");
        assert_eq!(b["guid"]["type"],"withheld_potential_secret");
        assert_eq!(b["translated_time"]["value"],"2026-01-06T04:05:06Z");
        assert_eq!(c["source_subscription_library_confirmed"],false);
        assert_eq!(c["read_time"]["value"],123);
        assert!(bad_markers.iter().all(|secret|!b.to_string().contains(secret)));
        let m=lib.load(&one)?;
        assert_eq!(m.metadata.url.as_deref(),Some("https://example.org/public-paper"));
        assert_eq!(m.metadata.doi.as_deref(),Some("10.1000/feed-public"));
        let rev=lib.organization()?.revision;
        let retry=import_zotero(&mut lib,source.path())?;
        assert_eq!(retry.skipped_units,3);
        assert_eq!(lib.organization()?.revision,rev);
        let export=tempfile::tempdir()?;
        let archive=export.path().join("entry.lit");
        lib.export_lit(&two,&archive)?;
        let unit_restore=tempfile::tempdir()?;
        let mut independent=Library::open(unit_restore.path())?;
        assert_eq!(independent.import_lit(&archive)?,two);
        independent.rebuild_index()?;
        independent.verify_index()?;
        independent.verify_unit(&two)?;
        assert_eq!(receipt(&independent,&two)?,b);
        assert_eq!(independent.search("Feed paper two")?[0].id,two);
        assert!(independent.organization_snapshot()?.source_feed_subscription_receipts.is_empty());
        let control=export.path().join("organization.control");
        lib.export_organization_control(&org,None,None,&control)?;
        let org_restore=tempfile::tempdir()?;
        let mut recovered=Library::open(org_restore.path())?;
        recovered.restore_organization_control(&control)?;
        assert_eq!(recovered.organization_snapshot()?,org);
        assert!(recovered.list()?.is_empty());
        let prev=recovered.organization()?.revision;
        recovered.restore_organization_revision(prev,0)?;
        assert_eq!(recovered.organization_snapshot()?,org);
        let mut forged=org.clone();
        forged.source_feed_subscription_receipts[0].fields.name=FeedArchiveCell::Text("https://secret.invalid/path".into());
        assert!(canonical_organization_snapshot(&forged).is_err());
        let mut left=litshop_core::OrganizationSnapshot::default();
        left.source_feed_subscription_receipts.push(first.clone());
        let mut right=litshop_core::OrganizationSnapshot::default();
        right.source_feed_subscription_receipts.extend(org.source_feed_subscription_receipts.iter().filter(|r|r.source_library_id!=10).cloned());
        let union=litshop_core::preview_organization_merge(None,&left,&right)?;
        assert_eq!(union.candidate.as_ref(),Some(&org));
        let backup=export.path().join("backup");
        lib.export_library_snapshot(&backup)?;
        let restore=export.path().join("restored");
        Library::restore_snapshot_new(&backup,&restore)?;
        let restored=Library::open(&restore)?;
        assert_eq!(restored.organization_snapshot()?,org);
        assert_eq!(receipt(&restored,&one)?,a);
        restored.verify_index()?;
        assert_eq!(hash(&db)?,source_hash);
        Ok(())
    }

    #[test]
    fn saved_search_receipts_recover_without_units_and_never_execute() -> Result<()> {
        let source=tempfile::tempdir()?;
        let db=source.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        fixture(&conn)?;
        conn.execute_batch("DELETE FROM items; DELETE FROM collections; DELETE FROM deletedItems;
            CREATE TABLE savedSearches(savedSearchID INTEGER PRIMARY KEY,savedSearchName TEXT,clientDateModified TEXT,libraryID INTEGER,key TEXT,version INTEGER,synced INTEGER);
            INSERT INTO savedSearches VALUES(1,'Read later','2026-01-02',1,'SEARCH01',7,1),(2,'Read later','2026-01-03',2,'SEARCH01',8,0);
            CREATE TABLE savedSearchConditions(savedSearchID INTEGER,searchConditionID INTEGER,condition TEXT,operator TEXT,value TEXT,required INTEGER);
            INSERT INTO savedSearchConditions VALUES(1,3,'tag','isNot','read',1),(1,1,'joinMode','any',NULL,0),(1,2,'savedSearch','is','OTHER001',0),(2,1,'fulltextContent','doesNotContain','原文',1),(999,1,'tag','is','unbound',0);
            CREATE TABLE deletedSearches(savedSearchID INTEGER PRIMARY KEY,dateDeleted TEXT);
            INSERT INTO deletedSearches VALUES(2,'2026-02-03');")?;
        drop(conn);
        let source_hash=hash(&db)?;
        let target=tempfile::tempdir()?;
        let mut lib=Library::open(target.path())?;
        let default=lib.organization_snapshot()?;
        let old_bytes=serde_json::to_string(&default)?;
        assert_eq!(old_bytes, r#"{"format_version":1,"collections":[],"saved_searches":[]}"#);
        let report=import_zotero(&mut lib,source.path())?;
        assert_eq!(report.imported_units,0);
        assert_eq!(report.unsupported_records,3);
        assert!(lib.list()?.is_empty());
        let snapshot=lib.organization_snapshot()?;
        assert!(snapshot.saved_searches.is_empty());
        assert_eq!(snapshot.source_saved_search_receipts.len(),2);
        let first=snapshot.source_saved_search_receipts.iter().find(|r|r.source_library_id==1).unwrap();
        assert_eq!(first.evidence["conditions"][0]["condition"]["value"],"joinMode");
        assert_eq!(first.evidence["conditions"][0]["value"]["type"],"null");
        assert_eq!(first.evidence["conditions"][1]["value"]["value"],"OTHER001");
        assert_eq!(first.evidence["conditions"][2]["required"]["value"],1);
        let deleted=snapshot.source_saved_search_receipts.iter().find(|r|r.source_library_id==2).unwrap();
        assert_eq!(deleted.evidence["deletion"]["dateDeleted"]["value"],"2026-02-03");
        assert!(lib.run_saved_search(&first.sha256).is_err());
        // Two independently verified archives must never lose either receipt
        // or turn either inert query into an executable definition.
        let mut local=default.clone();
        local.source_saved_search_receipts.push(first.clone());
        let mut remote=default.clone();
        remote.source_saved_search_receipts.push(deleted.clone());
        let merged=litshop_core::preview_organization_merge(None,&local,&remote)?;
        assert!(merged.conflicts.is_empty());
        assert_eq!(merged.candidate.as_ref(),Some(&snapshot));
        let mut forged=local.clone();
        forged.source_saved_search_receipts[0].evidence["conditions"]=json!([]);
        assert!(canonical_organization_snapshot(&forged).is_err());

        let revision=lib.organization()?.revision;
        import_zotero(&mut lib,source.path())?;
        assert_eq!(lib.organization()?.revision,revision,"unchanged retry must not append duplicate receipts");
        assert!(lib.apply_organization_snapshot(&snapshot,&default).is_err(),"receipt deletion must fail");
        let export=tempfile::tempdir()?;
        let path=export.path().join("organization.control");
        lib.export_organization_control(&snapshot,None,None,&path)?;
        let independent=tempfile::tempdir()?;
        let mut restored=Library::open(independent.path())?;
        restored.restore_organization_control(&path)?;
        restored.rebuild_index()?;
        restored.verify_index()?;
        assert!(restored.list()?.is_empty());
        assert_eq!(restored.organization_snapshot()?,snapshot);
        let rev=restored.organization()?.revision;
        restored.restore_organization_revision(rev,0)?;
        assert_eq!(restored.organization_snapshot()?.source_saved_search_receipts,snapshot.source_saved_search_receipts);
        drop(restored);
        assert_eq!(Library::open(independent.path())?.organization_snapshot()?,snapshot);
        // The existing full backup path carries organization history as well.
        let backup=export.path().join("backup");
        lib.export_library_snapshot(&backup)?;
        let backup_restored=export.path().join("backup-restored");
        let report=Library::restore_snapshot_new(&backup,&backup_restored)?;
        assert!(report.organization_restored);
        let restored=Library::open(&backup_restored)?;
        assert_eq!(restored.organization_snapshot()?,snapshot);
        assert!(restored.list()?.is_empty());
        restored.verify_index()?;

        assert_eq!(hash(&db)?,source_hash);
        Ok(())
    }

    #[test]
    fn legacy_annotation_rows_survive_independent_unit_export_and_rebuild() -> Result<()> {
        let source=tempfile::tempdir()?;
        let db=rich_progress_source(source.path())?;
        let conn=Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE annotations(annotationID INTEGER,itemID INTEGER,parent TEXT,text TEXT,x REAL,extra BLOB);
            INSERT INTO annotations VALUES(11,5,'/html/body/p[1]','旧批注',1.125,X'00ff');
            INSERT INTO annotations VALUES(12,6,'missing','missing attachment',NULL,NULL);
            INSERT INTO annotations VALUES(13,8,'deleted','unbound deleted item',NULL,NULL);
            CREATE TABLE highlights(highlightID INTEGER,itemID INTEGER,startParent TEXT,startTextNode INTEGER,startOffset INTEGER,endParent TEXT,endOffset INTEGER);
            INSERT INTO highlights VALUES(21,5,'p',3,4,'span',8);
            INSERT INTO highlights VALUES(22,1,'unbound root',0,0,'unbound root',1);")?;
        drop(conn);
        let before=hash(&db)?;
        let original=source.path().join("storage/HTML0001/page.html");
        let original_hash=hash(&original)?;
        let target=tempfile::tempdir()?;
        let mut library=Library::open(target.path())?;
        let report=import_zotero(&mut library,source.path())?;
        assert_eq!(report.unsupported_records,5);
        assert!(report.diagnostics.iter().any(|d|d.contains("3 eligible") && d.contains("2 cannot")));
        let id=library.search("Study A")?.into_iter().next().unwrap().id;
        let manifest=library.load(&id)?;
        let raw:Value=serde_json::from_str(&manifest.metadata.extra["zotero_metadata"])?;
        let rows=raw["legacy_annotation_records_v1"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        let html=rows.iter().filter(|r|r["source_attachment_key"]=="HTML0001").collect::<Vec<_>>();
        assert_eq!(html.len(),2);
        assert!(html.iter().all(|r|r["native_attachment_id"].is_string() && r["geometry_status"]=="unsupported_legacy_anchor"));
        let row=html.iter().find(|r|r["source_table"]=="annotations").unwrap();
        assert!(row["cells"].as_array().unwrap().iter().any(|c| c["column"]=="text" && c["cell"]==json!({"type":"text","value":"旧批注"})));
        assert!(row["cells"].as_array().unwrap().iter().any(|c| c["column"]=="x" && c["cell"]==json!({"type":"real","bits":"3ff2000000000000"})));
        assert!(row["cells"].as_array().unwrap().iter().any(|c| c["column"]=="extra" && c["cell"]==json!({"type":"blob","encoding":"hex","value":"00ff"})));
        assert!(rows.iter().any(|r|r["source_attachment_key"]=="MISSING1" && r["native_attachment_id"].is_null()));
        assert_eq!(manifest.annotations.len(),1,"legacy geometry was not invented");
        let archive=target.path().join("study.lit");
        library.export_lit(&id,&archive)?;
        let independent=tempfile::tempdir()?;
        let mut recovered=Library::open(independent.path())?;
        assert_eq!(recovered.import_lit(&archive)?,id);
        recovered.rebuild_index()?;
        recovered.verify_index()?;
        recovered.verify_unit(&id)?;
        assert_eq!(recovered.search("Study A")?[0].id,id);
        assert_eq!(recovered.load(&id)?.metadata.extra["zotero_metadata"],manifest.metadata.extra["zotero_metadata"]);
        assert_eq!(hash(&db)?,before);
        assert_eq!(hash(&original)?,original_hash);
        Ok(())
    }
    #[test]
    fn progress_cancellation_keeps_committed_units_and_retry_is_idempotent() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = src.path().join("zotero.sqlite");
        let conn = Connection::open(&db)?;
        fixture(&conn)?;
        // Two metadata-only independent units; no PDF/OCR dependency.
        conn.execute_batch("DELETE FROM itemAttachments; DELETE FROM itemAnnotations; DELETE FROM itemNotes; DELETE FROM itemRelations; DELETE FROM items WHERE itemID<>1 AND itemID<>7; UPDATE items SET itemTypeID=1 WHERE itemID=7;")?;
        drop(conn);
        let before = hash(&db)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let mut phases = vec![];
        let cancelled =
            import_zotero_with_progress(&mut lib, src.path(), &ImportOptions::default(), |phase| {
                let cancel = matches!(phase, ImportProgress::Units { done: 1, .. });
                phases.push(phase);
                if cancel {
                    bail!("owned cancellation");
                }
                Ok(())
            });
        assert!(cancelled.is_err());
        assert_eq!(lib.list()?.len(), 1);
        assert_eq!(phases.first(), Some(&ImportProgress::Snapshot));
        let mut retry_phases = vec![];
        let report = import_zotero_with_progress(
            &mut lib,
            src.path(),
            &ImportOptions::default(),
            |phase| {
                retry_phases.push(phase);
                Ok(())
            },
        )?;
        assert_eq!(report.imported_units, 1);
        assert_eq!(report.skipped_units, 1);
        assert_eq!(lib.list()?.len(), 2);
        assert!(matches!(
            retry_phases.last(),
            Some(ImportProgress::Finished {
                imported: 1,
                skipped: 1,
                ..
            })
        ));
        assert_eq!(hash(&db)?, before);
        Ok(())
    }
    fn rich_progress_source(dir: &Path) -> Result<PathBuf> {
        let db = dir.join("zotero.sqlite");
        let conn = Connection::open(&db)?;
        fixture(&conn)?;
        // Real rich group: two verified copies, missing managed file, link-only
        // record and a denied linked absolute path. No external file accessed.
        conn.execute_batch("INSERT INTO items VALUES(9,1,2,'LINK0001','2024','2025'),(10,1,2,'DENIED01','2024','2025'); INSERT INTO itemAttachments VALUES(9,1,NULL,'text/html',3),(10,1,'/private/unapproved/secret.pdf','application/pdf',2);")?;
        drop(conn);
        let pdf = dir.join("storage/PDF00001/source.pdf");
        fs::create_dir_all(pdf.parent().unwrap())?;
        fs::write(&pdf, b"%PDF-1.7\nsample")?;
        let html = dir.join("storage/HTML0001/page.html");
        fs::create_dir_all(html.parent().unwrap().join("resources"))?;
        fs::write(&html, b"<link rel=stylesheet href=resources/site.css>")?;
        fs::write(html.parent().unwrap().join("resources/site.css"), b"body{}")?;
        Ok(db)
    }
    // A committed Zotero group and its attachment survive an unavailable HTML
    // text projection. Retry reads the identity receipt rather than cloning it.
    fn verify_deferred_html_import(bytes: &[u8]) -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let original = src.path().join("storage/HTML0001/page.html");
        fs::write(&original, bytes)?;
        let original_digest = hash(&original)?;
        let original_db = hash(&db)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let mut last = None;
        let report = import_zotero_with_progress(&mut lib, &db, &ImportOptions::default(), |event| {
            last = Some(event);
            Ok(())
        })?;
        assert_eq!((report.imported_units, report.skipped_units), (2, 0));
        assert_eq!(report.index_warnings.len(), 1);
        assert!(matches!(last, Some(ImportProgress::Finished { imported: 2, index_warning_count: 1, .. })));
        let warning = &report.index_warnings[0];
        let unit = lib.load(&warning.unit_id)?;
        let attachment = unit.attachments.iter().find(|a| a.id == warning.attachment_id).unwrap();
        let stored = lib.unit_path(&unit.id)?.join(&attachment.relative_path);
        assert_eq!(attachment.sha256, original_digest);
        assert_eq!(hash(&stored)?, original_digest);
        assert!(lib.source_coverage(&unit.id)?.iter().any(|s| s.attachment_id == attachment.id && s.verified_source
            && s.state != litshop_core::SourceCoverageState::Complete));
        assert!(!lib.index_status()?.source_coverage_complete);
        assert_eq!(lib.last_index_refresh().reindexed, 0, "must not force a second full extraction");
        lib.verify_index()?;
        lib.verify_unit(&unit.id)?;
        let ids = lib.list_unit_ids()?;
        drop(lib);
        let mut lib = Library::open(dst.path())?;
        let retry = import_zotero(&mut lib, &db)?;
        assert_eq!((retry.imported_units, retry.skipped_units), (0, 2));
        assert_eq!(lib.list_unit_ids()?, ids);
        assert_eq!(lib.load(&unit.id)?.revision, unit.revision);
        assert_eq!(retry.index_warnings, report.index_warnings);
        assert_eq!(hash(&stored)?, original_digest);
        assert_eq!(hash(&original)?, original_digest);
        assert_eq!(hash(&db)?, original_db);
        Ok(())
    }

    #[test]
    fn unsupported_html_import_finishes_with_verified_index_warning() -> Result<()> {
        verify_deferred_html_import(b"<p>\xff</p>")
    }

    #[test]
    fn large_snapshot_import_preserves_units_on_index_warning() -> Result<()> {
        // Exceeds the original 16 MiB markup limit; invalid encoding at the
        // start keeps this an unsupported fixture even on a larger parser.
        let mut html = vec![b' '; 16 * 1024 * 1024 + 1];
        html[0] = 0xff;
        verify_deferred_html_import(&html)
    }

    #[test]
    fn large_valid_snapshot_import_indexes_tail_and_retry_preserves_original() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let original = src.path().join("storage/HTML0001/page.html");
        let mut bytes = b"<html><body><p>initiallargecontent</p><img src=\"data:image/png;base64,".to_vec();
        bytes.extend(std::iter::repeat_n(b'A', 17 * 1024 * 1024));
        bytes.extend_from_slice(b"\" alt=\"original image\"><p>tailmarkerlargehtml</p></body></html>");
        fs::write(&original, &bytes)?;
        let digest = hash(&original)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let report = import_zotero(&mut lib, &db)?;
        assert_eq!((report.imported_units, report.skipped_units), (2,0));
        assert!(report.index_warnings.is_empty(), "{:?}",report.index_warnings);
        let hits = lib.search_advanced(&litshop_core::SearchQuery {
            text: "tailmarkerlargehtml".into(), kinds: vec![litshop_core::SearchKind::HtmlSection], ..Default::default()
        })?;
        assert_eq!(hits.len(),1);
        let id = lib.search("Study A")?[0].id.clone();
        let unit = lib.load(&id)?;
        let attachment = unit.attachments.iter().find(|a| a.file_name.ends_with(".html")).unwrap();
        let stored = lib.unit_path(&id)?.join(&attachment.relative_path);
        assert_eq!(hash(&stored)?, digest);
        let ids = lib.list_unit_ids()?;
        drop(lib);
        let mut lib = Library::open(dst.path())?;
        let retry = import_zotero(&mut lib, &db)?;
        assert_eq!((retry.imported_units,retry.skipped_units),(0,2));
        assert!(retry.index_warnings.is_empty());
        assert_eq!(lib.list_unit_ids()?,ids);
        assert_eq!(lib.load(&id)?.revision,unit.revision);
        assert_eq!(hash(&stored)?,digest);
        assert_eq!(hash(&original)?,digest);
        Ok(())
    }

    #[test]
    fn import_never_relabels_authority_corruption_as_derived_warning() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let report = import_zotero(&mut lib, &db)?;
        assert!(report.index_warnings.is_empty());
        let id = lib.search("Study A")?[0].id.clone();
        let unit = lib.load(&id)?;
        let attachment = unit.attachments.iter().find(|a| a.file_name.ends_with(".html")).unwrap();
        let stored = lib.unit_path(&id)?.join(&attachment.relative_path);
        // Deliberate corruption only inside an ephemeral destination test library.
        fs::write(stored, b"corrupt original")?;
        assert!(lib.refresh_projection(true)?.warnings.len() > 0);
        assert!(finish_import_index(&mut lib).is_err());
        assert!(lib.verify_unit(&id).is_err());
        Ok(())
    }

    #[test]
    fn detailed_progress_reports_real_verified_staging_and_durable_counts() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let original = hash(&db)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let mut events = Vec::new();
        let result = import_zotero_with_progress(
            &mut lib,
            src.path(),
            &ImportOptions::default(),
            |event| {
                events.push(event);
                Ok(())
            },
        )?;
        assert_eq!(result.imported_units, 2);
        assert_eq!(result.attachments, 2);
        assert_eq!(result.notes, 2);
        assert_eq!(result.annotations, 1);
        assert!(matches!(events.first(), Some(ImportProgress::Snapshot)));
        assert!(matches!(
            events.get(1),
            Some(ImportProgress::Grouped { total: 2 })
        ));
        let boundaries = events
            .iter()
            .filter_map(|p| match p {
                ImportProgress::Units { done, total } => Some((*done, *total)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(boundaries, [(0, 2), (1, 2), (2, 2)]);
        assert!(
            matches!(events.iter().find(|e|matches!(e,ImportProgress::UnitStarted{key,..} if key=="ARTICLE1")),Some(ImportProgress::UnitStarted{title,..}) if title=="Study A")
        );
        let mut observed = BTreeMap::new();
        for (index, event) in events.iter().enumerate() {
            if let ImportProgress::AttachmentFinished { key, status, name } = event {
                assert!(events[..index]
                    .iter()
                    .any(|e| matches!(e,ImportProgress::AttachmentStarted{key:k,..} if k==key)));
                if key == "PDF00001" {
                    assert_eq!(name.as_deref(), Some("source.pdf"));
                }
                if key == "DENIED01" {
                    assert!(name.is_none());
                }
                assert!(observed.insert(key.clone(), *status).is_none());
            }
        }
        assert_eq!(
            observed.get("PDF00001"),
            Some(&AttachmentProgressStatus::Verified)
        );
        assert_eq!(
            observed.get("HTML0001"),
            Some(&AttachmentProgressStatus::Verified)
        );
        assert_eq!(
            observed.get("MISSING1"),
            Some(&AttachmentProgressStatus::Unresolved)
        );
        assert_eq!(
            observed.get("LINK0001"),
            Some(&AttachmentProgressStatus::LinkOnly)
        );
        assert_eq!(
            observed.get("DENIED01"),
            Some(&AttachmentProgressStatus::Unresolved)
        );
        assert_eq!(observed.len(), 5);
        let end=events.iter().position(|e|matches!(e,ImportProgress::UnitFinished{key,status:UnitProgressStatus::Imported,attachments:2,notes:1,annotations:1,..} if key=="ARTICLE1")).unwrap();
        assert!(events[..end].iter().any(
            |e| matches!(e,ImportProgress::NoteFinished{key,structured:true} if key=="NOTE0001")
        ));
        assert!(events[..end].iter().any(|e|matches!(e,ImportProgress::AnnotationFinished{key,status:AnnotationProgressStatus::UnresolvedGeometry} if key=="ANN00001")));
        assert!(events
            .iter()
            .any(|e| matches!(e, ImportProgress::RelationsFinished { .. })));
        assert!(matches!(
            events.last(),
            Some(ImportProgress::Finished {
                imported: 2,
                skipped: 0,
                attachments: 2,
                notes: 2,
                annotations: 1,
                skipped_deleted: 1,
                ..
            })
        ));
        assert!(!format!("{events:?}").contains("/private/unapproved"));
        assert_eq!(hash(&db)?, original);
        assert_eq!(lib.list()?.len(), 2);
        let mut retry = Vec::new();
        let report = import_zotero_with_progress(
            &mut lib,
            src.path(),
            &ImportOptions::default(),
            |event| {
                retry.push(event);
                Ok(())
            },
        )?;
        assert_eq!(report.imported_units, 0);
        assert_eq!(report.skipped_units, 2);
        assert!(retry.iter().all(|e| !matches!(
            e,
            ImportProgress::AttachmentStarted { .. }
                | ImportProgress::AttachmentFinished { .. }
                | ImportProgress::UnitFinished {
                    status: UnitProgressStatus::Imported,
                    ..
                }
        )));
        assert_eq!(
            retry
                .iter()
                .filter(|e| matches!(
                    e,
                    ImportProgress::UnitFinished {
                        status: UnitProgressStatus::AlreadyImported,
                        ..
                    }
                ))
                .count(),
            2
        );
        Ok(())
    }
    #[test]
    fn detail_cancellation_discards_unpublished_staging_and_retry_no_duplicates() -> Result<()> {
        let src = tempfile::tempdir()?;
        rich_progress_source(src.path())?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let mut events = Vec::new();
        let result =
            import_zotero_with_progress(&mut lib, src.path(), &ImportOptions::default(), |event| {
                let cancel =
                    matches!(&event,ImportProgress::AttachmentStarted{key,..} if key=="HTML0001");
                events.push(event);
                if cancel {
                    bail!("cancel before another copy");
                }
                Ok(())
            });
        assert!(result.is_err());
        assert!(lib.list()?.is_empty());
        assert!(events.iter().any(|e|matches!(e,ImportProgress::AttachmentFinished{key,status:AttachmentProgressStatus::Verified,..} if key=="PDF00001")));
        assert!(!events.iter().any(|e| matches!(
            e,
            ImportProgress::UnitFinished { .. } | ImportProgress::Finished { .. }
        )));
        let report = import_zotero_with_progress(
            &mut lib,
            src.path(),
            &ImportOptions::default(),
            |event| {
                // A completion notification cannot retroactively fail a committed
                // unit, or report cancellation after the index is already rebuilt.
                if matches!(
                    event,
                    ImportProgress::UnitFinished { .. } | ImportProgress::Finished { .. }
                ) {
                    bail!("late observer cancellation");
                }
                Ok(())
            },
        )?;
        assert_eq!(report.imported_units, 2);
        assert_eq!(lib.list()?.len(), 2);
        assert_eq!(import_zotero(&mut lib, src.path())?.skipped_units, 2);
        Ok(())
    }
    #[test]
    fn parallel_ordered_commit_duplicate_scope_and_cancel_cleanup() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let conn = Connection::open(&db)?;
        // A malformed same-library duplicate must not race another unit. The
        // same source key in another source library is independent evidence.
        conn.execute_batch(
            "INSERT INTO items VALUES
                (11,1,1,'ARTICLE1','2024','2025'),
                (12,2,1,'ARTICLE1','2024','2025'),
                (13,1,1,'EXTRA001','2024','2025');",
        )?;
        drop(conn);
        let original_db = hash(&db)?;
        let original_pdf = hash(&src.path().join("storage/PDF00001/source.pdf"))?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let owner = std::thread::current().id();
        let mut finished = Vec::new();
        let mut boundaries = Vec::new();
        let cancelled = import_zotero_with_workers(
            &mut lib, src.path(), &ImportOptions::default(),
            |event| {
                assert_eq!(std::thread::current().id(), owner);
                match event {
                    ImportProgress::UnitFinished { key, status, .. } => finished.push((key, status)),
                    ImportProgress::Units { done, total } => {
                        boundaries.push((done, total));
                        if done == 1 {
                            bail!("owner cancellation before subsequent publication");
                        }
                    }
                    _ => {}
                }
                Ok(())
            },
            4,
        );
        assert!(cancelled.is_err());
        assert_eq!(boundaries, [(0, 5), (1, 5)]);
        assert_eq!(finished, [("ARTICLE1".into(), UnitProgressStatus::Imported)]);
        assert_eq!(lib.list()?.len(), 1);
        assert!(fs::read_dir(dst.path().join("staging"))?.next().is_none());
        let first = lib.list()?[0].id.clone();
        lib.verify_unit(&first)?;
        drop(lib);
        let mut lib = Library::open(dst.path())?;
        let mut finished = Vec::new();
        let report = import_zotero_with_workers(
            &mut lib, src.path(), &ImportOptions::default(),
            |event| {
                assert_eq!(std::thread::current().id(), owner);
                if let ImportProgress::UnitFinished { key, status, .. } = event {
                    finished.push((key, status));
                }
                Ok(())
            },
            4,
        )?;
        assert_eq!(report.imported_units, 3);
        assert_eq!(report.skipped_units, 2);
        assert_eq!(finished, [
            ("ARTICLE1".into(), UnitProgressStatus::AlreadyImported),
            ("STANDAL1".into(), UnitProgressStatus::Imported),
            ("ARTICLE1".into(), UnitProgressStatus::AlreadyImported),
            ("ARTICLE1".into(), UnitProgressStatus::Imported),
            ("EXTRA001".into(), UnitProgressStatus::Imported),
        ]);
        assert_eq!(lib.list()?.len(), 4);
        for item in lib.list()? {
            lib.verify_unit(&item.id)?;
        }
        assert_eq!(lib.load(&first)?.attachments[0].sha256, original_pdf);
        assert_eq!(hash(&db)?, original_db);
        assert_eq!(hash(&src.path().join("storage/PDF00001/source.pdf"))?, original_pdf);
        assert!(fs::read_dir(dst.path().join("staging"))?.next().is_none());
        assert_eq!(import_zotero(&mut lib, src.path())?.skipped_units, 5);
        Ok(())
    }

    #[test]
    fn independent_cancellation_checkpoint_disposes_stages_and_retains_source() -> Result<()> {
        use std::sync::atomic::{AtomicBool,Ordering};
        let source=tempfile::tempdir()?;
        let db=rich_progress_source(source.path())?;
        let before=hash(&db)?;
        let target=tempfile::tempdir()?;
        let mut lib=Library::open(target.path())?;
        let cancelled=AtomicBool::new(false);
        let mut seen=false;
        let result=import_zotero_with_progress_and_cancel(
            &mut lib,source.path(),&ImportOptions::default(),|event|{
                if matches!(event,ImportProgress::AttachmentStarted{..}){
                    seen=true;
                    cancelled.store(true,Ordering::Release);
                }
                // Return success: only the independent owner checkpoint is
                // responsible for interrupting in-progress conversion.
                Ok(())
            },||{
                anyhow::ensure!(!cancelled.load(Ordering::Acquire),"independent cancellation");
                Ok(())
            }
        );
        assert!(seen);
        assert!(format!("{:#}",result.unwrap_err()).contains("independent cancellation"));
        assert!(lib.list()?.is_empty());
        assert!(fs::read_dir(lib.root().join("staging"))?.next().is_none());
        assert_eq!(hash(&db)?,before);
        let report=import_zotero(&mut lib,source.path())?;
        assert_eq!(report.imported_units,2);
        assert_eq!(report.attachments,2);
        assert_eq!(hash(&db)?,before);
        Ok(())
    }

    #[test]
    fn final_incremental_index_keeps_exact_search_equivalent_to_authoritative_rebuild() -> Result<()> {
        let source=tempfile::tempdir()?;
        rich_progress_source(source.path())?;
        let target=tempfile::tempdir()?;
        let mut lib=Library::open(target.path())?;
        let report=import_zotero(&mut lib,source.path())?;
        assert_eq!(report.imported_units,2);
        let refresh=lib.last_index_refresh();
        assert_eq!(refresh.scanned,2);
        assert_eq!(refresh.reused,2,"all fully projected units should be reused");
        assert_eq!(refresh.reindexed,0);
        lib.verify_index()?;
        let query_results=|library:&Library|->Result<Vec<Vec<String>>>{
            ["Study A","standalone","research","note","comment","link"].iter().map(|query|{
                Ok(library.search(query)?.into_iter().map(|row|row.id).collect())
            }).collect()
        };
        let before=query_results(&lib)?;
        assert!(!before.iter().flatten().collect::<Vec<_>>().is_empty());
        lib.rebuild_index()?;
        lib.verify_index()?;
        assert_eq!(query_results(&lib)?,before);
        for row in lib.list()? {lib.verify_unit(&row.id)?;}
        Ok(())
    }

    #[test]
    fn parallel_worker_failure_never_publishes_later_ready_unit() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let pdf = src.path().join("storage/PDF00001/source.pdf");
        let bytes = fs::read(&pdf)?;
        let original_db = hash(&db)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let mut failed_boundary_seen = false;
        let result = import_zotero_with_workers(
            &mut lib, src.path(), &ImportOptions::default(),
            |event| {
                if matches!(&event, ImportProgress::AttachmentStarted { key, .. } if key == "PDF00001") {
                    // The worker has resolved the file but must wait for this
                    // callback BEFORE hashing/opening it. Simulate the owner
                    // deleting the source concurrently; no later ready unit
                    // may be published over the failed first ordinal.
                    fs::remove_file(&pdf)?;
                    failed_boundary_seen = true;
                }
                Ok(())
            },
            4,
        );
        assert!(failed_boundary_seen);
        assert!(result.is_err());
        assert!(lib.list()?.is_empty());
        assert!(fs::read_dir(dst.path().join("staging"))?.next().is_none());
        fs::write(&pdf, &bytes)?;
        let report = import_zotero_with_workers(
            &mut lib, src.path(), &ImportOptions::default(), |_| Ok(()), 4,
        )?;
        assert_eq!(report.imported_units, 2);
        assert_eq!(report.attachments, 2);
        assert_eq!(hash(&db)?, original_db);
        assert_eq!(fs::read(&pdf)?, bytes);
        for item in lib.list()? {
            lib.verify_unit(&item.id)?;
        }
        Ok(())
    }

    #[test]
    fn parallel_worker_panic_stops_coordinator_and_discards_private_stages() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = rich_progress_source(src.path())?;
        let original_db = hash(&db)?;
        let dst = tempfile::tempdir()?;
        let mut lib = Library::open(dst.path())?;
        let result = import_zotero_with_workers_impl(
            &mut lib, src.path(), &ImportOptions::default(), |_| Ok(()), 4,
            &|| Ok(()), Some("ARTICLE1"),
        );
        let error = result.expect_err("injected worker panic must fail import");
        assert!(format!("{error:#}").contains("conversion worker panicked"));
        assert!(lib.list()?.is_empty());
        assert!(fs::read_dir(dst.path().join("staging"))?.next().is_none());
        let report = import_zotero_with_workers(
            &mut lib, src.path(), &ImportOptions::default(), |_| Ok(()), 4,
        )?;
        assert_eq!(report.imported_units, 2);
        assert_eq!(hash(&db)?, original_db);
        for item in lib.list()? {
            lib.verify_unit(&item.id)?;
        }
        Ok(())
    }

    #[test]
    fn progress_labels_are_utf8_bounded_without_paths_or_multiline_controls() {
        let event = ImportProgress::UnitStarted {
            key: "/sensitive/path".into(),
            title: "文献\u{202E}\n标题".repeat(1000),
        }
        .bounded_for_display();
        let ImportProgress::UnitStarted { key, title } = event else {
            panic!("wrong event")
        };
        assert_eq!(key, "[invalid key]");
        assert!(title.len() <= 256);
        assert!(title.ends_with('…'));
        assert!(!title.contains('\u{202e}') && !title.contains('\n'));
        for text in [
            "C:\\Users\\private\\paper.pdf",
            "file:///home/private/paper.pdf",
            "Title /home/private/paper.pdf",
        ] {
            assert_eq!(progress_title(text), "[title omitted]");
        }
    }
    #[test]
    fn live_import_projection_failure_retry_and_unresolved_receipt_pause()->Result<()> {
        let src=tempfile::tempdir()?;
        let db=src.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE items(itemID INTEGER PRIMARY KEY,libraryID INTEGER,itemTypeID INTEGER,key TEXT,dateAdded TEXT,dateModified TEXT);
          CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT); INSERT INTO itemTypes VALUES(1,'journalArticle');
          CREATE TABLE itemData(itemID INTEGER,fieldID INTEGER,valueID INTEGER);
          CREATE TABLE itemDataValues(valueID INTEGER PRIMARY KEY,value TEXT);
          CREATE TABLE fields(fieldID INTEGER,fieldName TEXT); INSERT INTO fields VALUES(1,'title');")?;
        for i in 1..=6i64{
            conn.execute("INSERT INTO items VALUES(?1,1,1,?2,'2024','2025')",rusqlite::params![i,format!("KEY{i:05}")])?;
            conn.execute("INSERT INTO itemDataValues VALUES(?1,?2)",rusqlite::params![i,format!("Live retry item {i}")])?;
            conn.execute("INSERT INTO itemData VALUES(?1,1,?1)",[i])?;
        }
        drop(conn);
        let original=hash(&db)?;
        for fault in ["sql","receipt"]{
            let dest=tempfile::tempdir()?;
            let mut lib=Library::open(dest.path())?;
            let root=lib.root().to_owned();
            if fault=="sql"{
                // This trigger fires inside the real single-unit projection
                // transaction AFTER the metadata-only authority's durable
                // canonical rename, not at a pre-publication checkpoint.
                Connection::open(root.join("library.sqlite"))?.execute_batch(
                    "CREATE TRIGGER forced_import_projection_error BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT,'injected projection failure'); END;")?;
                let failed=import_zotero(&mut lib,src.path());
                assert!(failed.is_err());
                assert!(format!("{:#}",failed.unwrap_err()).contains("injected projection failure"));
                assert_eq!(fs::read_dir(root.join("units"))?.count(),1);
                let first=fs::read_dir(root.join("units"))?.next().context("missing durable unit after projection failure")??;
                let id=first.file_name().into_string().map_err(|_|anyhow!("invalid fixture ID"))?;
                lib.verify_unit(&id)?;
                assert!(lib.list()?.is_empty(),"projection must not have committed");
                assert!(!lib.index_status()?.complete);
                Connection::open(root.join("library.sqlite"))?.execute_batch("DROP TRIGGER forced_import_projection_error;")?;
                // Retry on the SAME still-open writer. The independently
                // valid authority must be recovered before source dedup.
                let retry=import_zotero(&mut lib,src.path())?;
                assert_eq!(retry.skipped_units,1);
                assert_eq!(retry.imported_units,5);
                assert_eq!(lib.list()?.len(),6);
                assert_eq!(lib.load(&id)?.title,"Live retry item 1");
                assert_eq!(fs::read_dir(root.join("units"))?.count(),6);
                for entry in lib.list()?{lib.verify_unit(&entry.id)?;}
                lib.verify_index()?;
                assert!(lib.index_status()?.complete);
            }else{
                // A synthetic malformed pending local receipt for a real
                // durable unit must prevent a duplicate-producing retry.
                // It must not prevent unrelated ordinary library creation.
                let mut first=None;
                let failed=import_zotero_with_workers(&mut lib,src.path(),&ImportOptions::default(),|event|{
                    if matches!(event,ImportProgress::Units{done:1,..}){
                        let entry=fs::read_dir(root.join("units"))?.next().context("missing durable unit")??;
                        let id=entry.file_name().into_string().map_err(|_|anyhow!("invalid fixture ID"))?;
                        let record_dir=root.join("recovery/import-verification").join(&id);
                        fs::create_dir_all(&record_dir)?;
                        fs::write(record_dir.join("pending.json"),b"{ malformed synthetic receipt")?;
                        first=Some(id);
                        return Err(anyhow!("owner canceled at first verified unit"));
                    }
                    Ok(())
                },4);
                assert!(failed.is_err());
                let id=first.context("first durable authority not reached")?;
                assert_eq!(fs::read_dir(root.join("units"))?.count(),1);
                let record=root.join("recovery/import-verification").join(&id).join("pending.json");
                let retry=import_zotero(&mut lib,src.path());
                assert!(retry.is_err());
                assert!(format!("{:#}",retry.unwrap_err()).contains("Zotero import paused"));
                assert_eq!(fs::read_dir(root.join("units"))?.count(),1);
                assert!(root.join("units").join(&id).exists());
                assert_eq!(fs::read(&record)?,b"{ malformed synthetic receipt");
                let healthy=lib.create("Other owner work")?;
                lib.verify_unit(&healthy)?;
                assert_eq!(fs::read_dir(root.join("units"))?.count(),2);
                assert_eq!(fs::read(&record)?,b"{ malformed synthetic receipt");
            }
            assert_eq!(hash(&db)?,original);
        }
        Ok(())
    }

    #[test]
    fn native_and_legacy_citation_keys_preserve_all_source_claims_without_invention() -> Result<()> {
        let src=tempfile::tempdir()?;
        let db=src.path().join("zotero.sqlite");
        let conn=Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE items(itemID INTEGER PRIMARY KEY,libraryID INTEGER,itemTypeID INTEGER,key TEXT,dateAdded TEXT,dateModified TEXT);
          CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT); INSERT INTO itemTypes VALUES(1,'journalArticle');
          CREATE TABLE itemData(itemID INTEGER,fieldID INTEGER,valueID INTEGER);
          CREATE TABLE itemDataValues(valueID INTEGER PRIMARY KEY,value);
          CREATE TABLE fields(fieldID INTEGER,fieldName TEXT);
          INSERT INTO fields VALUES(1,'title'),(2,'citationKey'),(3,'extra'),(4,'citationKey'),(5,'citation_key_validation'),(6,'source_citation_keys_v1');")?;
        let cases=[
            ("native","Native2024:paper",None,None),
            ("matching","Match2024",Some("Citation Key: Match2024\r\nCitationKey: Match2024 "),None),
            ("native-extra-conflict","Native2025",Some("Citation Key: Old2025"),Some("conflicting source keys retained")),
            ("duplicate-native","First2024",None,Some("conflicting source keys retained")),
            ("duplicate-extra","",Some("Citation Key: First2024\nCitationKey: Second2024"),Some("conflicting source keys retained")),
            ("invalid-native","bad key",None,Some("invalid source key retained")),
            ("empty-native","",Some("Citation Key: ExactLegacy2024"),None),
            ("raw-text","",None,Some("invalid source key retained")),
            ("typed-blob","",None,Some("invalid source key retained")),
            ("cross-unit-collision","Native2024:paper",None,None),
            ("sql-null","",None,Some("invalid source key retained")),
            ("dangling-value","",None,Some("invalid source key retained")),
        ];
        for (i,(title,native,legacy,_)) in cases.iter().enumerate(){
            let id=i as i64+1;
            conn.execute("INSERT INTO items VALUES(?1,1,1,?2,'2024','2025')",rusqlite::params![id,format!("KEY{id:05}")])?;
            let base=id*100;
            for (off,field,value) in [(1,1,*title),(2,2,*native)]{
                conn.execute("INSERT INTO itemDataValues VALUES(?1,?2)",rusqlite::params![base+off,value])?;
                conn.execute("INSERT INTO itemData VALUES(?1,?2,?3)",rusqlite::params![id,field,base+off])?;
            }
            if let Some(legacy)=legacy{
                conn.execute("INSERT INTO itemDataValues VALUES(?1,?2)",rusqlite::params![base+3,legacy])?;
                conn.execute("INSERT INTO itemData VALUES(?1,3,?2)",rusqlite::params![id,base+3])?;
            }
        }
        // Two rows with the same native field name must not disappear in Map.
        conn.execute_batch("INSERT INTO itemDataValues VALUES(404,'SecondNative2024'),(804,CAST(X'FFFE' AS TEXT)),(904,X'00ff'),(105,'fake invalid marker'),(106,'forged raw evidence');
          INSERT INTO itemData VALUES(4,4,404),(8,4,804),(9,4,904),(1,5,105),(1,6,106);
          INSERT INTO itemDataValues VALUES(1104,NULL);
          INSERT INTO itemData VALUES(11,4,1104),(12,4,1204);")?;
        drop(conn);
        let before=hash(&db)?;
        let dest=tempfile::tempdir()?;
        let mut lib=Library::open(dest.path())?;
        let report=import_zotero(&mut lib,src.path())?;
        assert_eq!(report.imported_units,cases.len());
        assert_eq!(report.diagnostics.iter().filter(|s|s.contains("review citation key")).count(),8);
        assert!(!report.diagnostics.iter().any(|s|s.contains("First2024")||s.contains("Old2025")||s.contains("bad key")));
        let rows=lib.list()?;
        assert_eq!(rows.len(),cases.len());
        let lookup=|title:&str|rows.iter().find(|u|u.title==title).unwrap().id.clone();
        for (title,native,_,reason) in cases{
            let id=lookup(title);
            let manifest=lib.load(&id)?;
            let extra=&manifest.metadata.extra;
            assert_eq!(extra.get("citation_key_validation").map(String::as_str),reason);
            let expected=if reason.is_some(){None}else if title=="empty-native"{Some("ExactLegacy2024")}else{Some(native)};
            assert_eq!(extra.get("citationKey").map(String::as_str),expected);
            let claims:Value=serde_json::from_str(&extra["source_citation_keys_v1"])?;
            assert!(claims.is_array()&&!claims.as_array().unwrap().is_empty());
            match title{
                "native"=>{
                    assert_eq!(claims[0]["raw"],"Native2024:paper");
                    let original:Value=serde_json::from_str(&extra["zotero_metadata"])?;
                    assert_eq!(original["reserved_source_fields"]["citation_key_validation"],"fake invalid marker");
                    assert_eq!(original["reserved_source_fields"]["source_citation_keys_v1"],"forged raw evidence");
                },
                "matching"=>assert!(claims.as_array().unwrap().iter().any(|c|c["raw"]=="Citation Key: Match2024\r\n")),
                "duplicate-native"=>{
                    assert!(claims.as_array().unwrap().iter().any(|c|c["raw"]=="First2024"));
                    assert!(claims.as_array().unwrap().iter().any(|c|c["raw"]=="SecondNative2024"));
                },
                "duplicate-extra"=>assert_eq!(claims.as_array().unwrap().iter().filter(|c|c["source"]=="extra").count(),2),
                "raw-text"=>assert!(claims.as_array().unwrap().iter().any(|c|c["raw"]==json!({"type":"text","encoding":"hex","value":"fffe"}))),
                "typed-blob"=>assert!(claims.as_array().unwrap().iter().any(|c|c["raw"]==json!({"type":"blob","encoding":"hex","value":"00ff"}))),
                "sql-null"|"dangling-value"=>assert!(claims.as_array().unwrap().iter().any(|c|c["raw"].is_null()&&c["invalid"]==true)),
                _=>{}
            }
            lib.verify_unit(&id)?;
        }
        let conflict=lookup("native-extra-conflict");
        let file=dest.path().join("conflict.lit");
        lib.export_lit(&conflict,&file)?;
        let restored=tempfile::tempdir()?;
        let mut restored=Library::open(restored.path())?;
        assert_eq!(restored.import_lit(&file)?,conflict);
        assert_eq!(restored.load(&conflict)?.metadata.extra,lib.load(&conflict)?.metadata.extra);
        assert_eq!(hash(&db)?,before);
        Ok(())
    }

    #[test]
    fn read_only_wal_migration_self_contained_and_idempotent() -> Result<()> {
        let src = tempfile::tempdir()?;
        let db = src.path().join("zotero.sqlite");
        let conn = Connection::open(&db)?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        conn.execute_batch("PRAGMA wal_autocheckpoint=0")?;
        fixture(&conn)?;
        // A crafted unknown source field name is inert migration evidence,
        // not an instruction to manage/clear native citation fields.
        conn.execute_batch("INSERT INTO fields VALUES(101,'lit_citation_field_overrides_v1'),(102,'lit_citation_field_source_before_edit_v1'); INSERT INTO itemDataValues VALUES(101,'[\"volume\"]'),(102,'{}'); INSERT INTO itemData VALUES(1,101,101),(1,102,102);")?;
        let pdf = src.path().join("storage/PDF00001/source.pdf");
        fs::create_dir_all(pdf.parent().unwrap())?;
        fs::write(&pdf, b"%PDF-1.7\nsample")?;
        let html = src.path().join("storage/HTML0001/page.html");
        fs::create_dir_all(html.parent().unwrap().join("resources"))?;
        fs::write(&html, b"<link rel=stylesheet href=resources/site.css>")?;
        fs::write(html.parent().unwrap().join("resources/site.css"), b"body{}")?;
        fs::write(html.parent().unwrap().join(".zotero-ft-cache"), b"cache")?;
        let db_hash = hash(&db)?;
        let wal = sidecar(&db, "-wal");
        let wal_hash = hash(&wal)?;
        let pdf_hash = hash(&pdf)?;
        let dest = tempfile::tempdir()?;
        let mut library = Library::open(dest.path())?;
        let report = import_zotero(&mut library, src.path())?;
        assert_eq!(report.imported_units, 2);
        assert_eq!(report.attachments, 2);
        assert_eq!(report.notes, 2);
        assert_eq!(report.annotations, 1);
        assert_eq!(report.diagnostics.len(), 2);
        assert_eq!(report.unresolved_annotation_geometry, 1);
        assert_eq!(report.skipped_deleted, 1);
        assert_eq!(report.resolved_relations, 2);
        assert_eq!(report.unresolved_relations, 1);
        let article = library
            .list()?
            .into_iter()
            .find(|i| i.title == "Study A")
            .unwrap();
        let m = library.load(&article.id)?;
        assert_eq!(m.metadata.doi.as_deref(), Some("10.1000/example"));
        assert_eq!(
            m.metadata.extra["source_doi"],
            "https://doi.org/10.1000/EXAMPLE"
        );
        assert_eq!(m.metadata.extra["ISBN"], "9780306406157");
        assert_eq!(m.metadata.extra["PMID"], "123");
        assert_eq!(m.metadata.extra["arXiv"], "2401.01234v2");
        assert_eq!(m.metadata.extra["citationKey"], "Doe2024");
        assert_eq!(m.metadata.extra["unknown-field-999"], "Opaque schema field");
        assert!(!m
            .metadata
            .extra
            .contains_key("lit_citation_field_overrides_v1"));
        assert!(!m
            .metadata
            .extra
            .contains_key("lit_citation_field_source_before_edit_v1"));
        let original: Value = serde_json::from_str(&m.metadata.extra["zotero_metadata"])?;
        assert_eq!(
            original["reserved_source_fields"]["lit_citation_field_overrides_v1"],
            "[\"volume\"]"
        );
        assert_eq!(m.metadata.creators, ["Alice Example"]);
        assert_eq!(report.imported_collections, 2);
        let native_id =
            litshop_core::collection_id_from_membership(&m.metadata.collections[0]).unwrap();
        assert_eq!(library.collection_path(native_id)?, "Parent/Child");
        assert_eq!(
            litshop_core::collection_path_hint(&m.metadata, native_id),
            Some("Parent/Child")
        );
        let org_before = library.organization_snapshot()?;
        assert_eq!(m.metadata.tags, ["research"]);
        assert_eq!(m.annotations[0].page, Some(0));
        assert_eq!(m.attachments[0].sha256, pdf_hash);
        assert!(m.attachments[1]
            .resources
            .iter()
            .any(|r| r.relative_path.ends_with("site.css")));
        assert!(!m.attachments[1]
            .resources
            .iter()
            .any(|r| r.relative_path.contains(".zotero")));
        assert!(!m.metadata.extra["zotero_metadata"].contains("users/999"));
        assert_eq!(hash(&db)?, db_hash);
        assert_eq!(hash(&wal)?, wal_hash);
        assert_eq!(hash(&pdf)?, pdf_hash);
        let again = import_zotero(&mut library, src.path())?;
        assert_eq!(again.imported_units, 0);
        assert_eq!(again.skipped_units, 2);
        assert_eq!(again.imported_collections, 0);
        assert_eq!(library.organization_snapshot()?, org_before);
        assert_eq!(library.list()?.len(), 2);
        library.verify_unit(&article.id)?;
        let archive = dest.path().join("study.lit");
        library.export_lit(&article.id, &archive)?;
        let other = tempfile::tempdir()?;
        let mut recovered = Library::open(other.path())?;
        let copied = recovered.import_lit(&archive)?;
        assert_eq!(recovered.load(&copied)?.attachments.len(), 2);
        Ok(())
    }
    #[test]
    fn explicit_linked_base_import_preserves_source_and_denies_unapproved_files() -> Result<()> {
        let src = tempfile::tempdir()?;
        let external = tempfile::tempdir()?;
        let pdf = external.path().join("paper.pdf");
        std::fs::write(&pdf, b"%PDF-1.7 linked fixture")?;
        let pdf_hash = hash(&pdf)?;
        let db = src.path().join("zotero.sqlite");
        let conn = Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE items(itemID INTEGER PRIMARY KEY,libraryID INTEGER,itemTypeID INTEGER,key TEXT);CREATE TABLE itemTypes(itemTypeID INTEGER,typeName TEXT);INSERT INTO itemTypes VALUES(1,'attachment');INSERT INTO items VALUES(1,1,1,'LINKED01');CREATE TABLE itemAttachments(itemID INTEGER,parentItemID INTEGER,path TEXT,contentType TEXT,linkMode INTEGER);INSERT INTO itemAttachments VALUES(1,NULL,'attachments:paper.pdf','application/pdf',2)")?;
        drop(conn);
        let db_hash = hash(&db)?;
        let denied = tempfile::tempdir()?;
        let mut denied = Library::open(denied.path())?;
        let report = import_zotero(&mut denied, src.path())?;
        assert_eq!(report.attachments, 0);
        assert_eq!(report.diagnostics.len(), 1);
        let approved = tempfile::tempdir()?;
        let mut approved = Library::open(approved.path())?;
        let report = import_zotero_with_options(
            &mut approved,
            src.path(),
            &ImportOptions {
                linked_base: Some(external.path().to_owned()),
                approved_linked_roots: vec![],
            },
        )?;
        assert_eq!(report.attachments, 1);
        let item = approved.load(&approved.list()?[0].id)?;
        assert_eq!(item.attachments[0].sha256, pdf_hash);
        assert_eq!(hash(&db)?, db_hash);
        assert_eq!(hash(&pdf)?, pdf_hash);
        assert!(!item.metadata.extra["zotero_metadata"]
            .contains(&external.path().to_string_lossy().to_string()));
        approved.verify_unit(&item.id)?;
        Ok(())
    }
    #[test]
    fn invalid_relative_path_rejected() {
        assert!(safe_relative("../private").is_err());
        assert!(safe_relative("C:\\private").is_err());
        assert!(safe_relative("/private").is_err());
    }
}
