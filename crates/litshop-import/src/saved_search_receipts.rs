//! Preserve Zotero saved-query evidence without pretending native query semantics.
//! Source schema reference: Zotero resource/schema/userdata.sql (savedSearches,
//! savedSearchConditions, deletedSearches). Only explicitly known columns read.
use super::*;
use litshop_core::SourceSavedSearchReceipt;
use rusqlite::types::ValueRef;

const MAX_RECORDS: usize = 4096;
const MAX_CONDITIONS: usize = 65_536;
const MAX_ROW_BYTES: usize = 64 * 1024;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;

fn existing_columns(
    conn: &Connection,
    table_name: &str,
    candidates: &[&str],
) -> Result<Vec<String>> {
    candidates
        .iter()
        .filter_map(|name| match column(conn, table_name, name) {
            Ok(true) => Some(Ok((*name).to_owned())),
            Ok(false) => None,
            Err(e) => Some(Err(e)),
        })
        .collect()
}

fn cells(row: &rusqlite::Row<'_>, names: &[String], total: &mut usize) -> Result<Value> {
    let mut result = Map::new();
    let mut n = 0usize;
    for (i, name) in names.iter().enumerate() {
        let v = row.get_ref(i)?;
        n = n
            .checked_add(name.len().saturating_add(match v {
                ValueRef::Text(b) | ValueRef::Blob(b) => b.len(),
                _ => 8,
            }))
            .context("saved-search row overflow")?;
        if n > MAX_ROW_BYTES {
            bail!("Zotero saved-search row exceeds raw preservation limit; source unchanged")
        }
        result.insert(name.clone(), legacy_annotation_records::cell(v));
    }
    let result = Value::Object(result);
    *total = total
        .checked_add(serde_json::to_vec(&result)?.len())
        .context("saved-search receipt overflow")?;
    if *total > MAX_TOTAL_BYTES {
        bail!("Zotero saved-search receipts exceed source preservation limit; source unchanged")
    }
    Ok(result)
}

struct Record {
    library: i64,
    key: String,
    header: Value,
    conditions: Vec<Value>,
    deletion: Option<Value>,
}

pub(super) fn migrate(
    conn: &Connection,
    source: &Source,
    library: &mut Library,
    report: &mut ImportReport,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    if !table(conn, "savedSearches")? {
        return Ok(());
    }
    let count: i64 = conn.query_row("SELECT count(*) FROM savedSearches", [], |r| r.get(0))?;
    if count == 0 {
        return Ok(());
    }
    if count < 0 || count as usize > MAX_RECORDS {
        bail!("Too many Zotero saved searches to preserve safely; source unchanged")
    }
    report.unsupported_records += count as usize;
    let names = existing_columns(
        conn,
        "savedSearches",
        &[
            "savedSearchID",
            "savedSearchName",
            "libraryID",
            "key",
            "clientDateModified",
            "version",
            "clientVersion",
            "synced",
            "dateAdded",
            "dateModified",
        ],
    )?;
    let required = ["savedSearchID", "savedSearchName", "libraryID", "key"];
    if !required.iter().all(|name| names.iter().any(|n| n == name)) {
        report.diagnostics.push(format!("{count} Zotero saved searches lack required identity columns; no query invented; manual migration required"));
        return Ok(());
    }
    let index = |n: &str| names.iter().position(|x| x == n).unwrap();
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM savedSearches ORDER BY savedSearchID",
        names.join(",")
    ))?;
    let mut rows = stmt.query([])?;
    let mut records = BTreeMap::<i64, Record>::new();
    let mut total = 0usize;
    while let Some(row) = rows.next()? {
        check()?;
        let id = row.get::<_, i64>(index("savedSearchID"))?;
        let library = row.get::<_, i64>(index("libraryID"))?;
        let key = row.get::<_, String>(index("key"))?;
        let header = cells(row, &names, &mut total)?;
        if records
            .insert(
                id,
                Record {
                    library,
                    key,
                    header,
                    conditions: vec![],
                    deletion: None,
                },
            )
            .is_some()
        {
            bail!("Duplicate Zotero saved-search identity; source unchanged")
        }
    }
    let mut unbound = 0usize;
    let conditions_present = table(conn, "savedSearchConditions")?;
    if conditions_present {
        let cols = existing_columns(
            conn,
            "savedSearchConditions",
            &[
                "savedSearchID",
                "searchConditionID",
                "condition",
                "operator",
                "value",
                "required",
            ],
        )?;
        if !["savedSearchID", "searchConditionID", "condition"]
            .iter()
            .all(|n| cols.iter().any(|c| c == n))
        {
            report.diagnostics.push("Zotero saved-search condition schema unsupported; no incomplete query receipt published".into());
            return Ok(());
        }
        let parent = cols.iter().position(|n| n == "savedSearchID").unwrap();
        let sequence = cols.iter().position(|n| n == "searchConditionID").unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM savedSearchConditions ORDER BY savedSearchID, searchConditionID",
            cols.join(",")
        ))?;
        let mut rows = stmt.query([])?;
        let mut seen = BTreeSet::new();
        while let Some(row) = rows.next()? {
            check()?;
            if seen.len() >= MAX_CONDITIONS {
                bail!("Too many Zotero saved-search conditions; source unchanged")
            }
            let id = row.get::<_, i64>(parent)?;
            let order = row.get::<_, i64>(sequence)?;
            if !seen.insert((id, order)) {
                bail!("Duplicate Zotero saved-search condition identity; source unchanged")
            }
            if let Some(record) = records.get_mut(&id) {
                record.conditions.push(cells(row, &cols, &mut total)?);
            } else {
                unbound += 1;
            }
        }
    }
    let deletion_present = table(conn, "deletedSearches")?;
    if deletion_present {
        let cols = existing_columns(conn, "deletedSearches", &["savedSearchID", "dateDeleted"])?;
        let Some(parent) = cols.iter().position(|n| n == "savedSearchID") else {
            report.diagnostics.push("Zotero deleted-search identity schema unsupported; no incomplete search receipt published".into());
            return Ok(());
        };
        let mut stmt = conn.prepare(&format!(
            "SELECT {} FROM deletedSearches ORDER BY savedSearchID",
            cols.join(",")
        ))?;
        let mut rows = stmt.query([])?;
        let mut seen = BTreeSet::new();
        while let Some(row) = rows.next()? {
            check()?;
            if seen.len() >= MAX_RECORDS {
                bail!("Too many Zotero deleted-search entries; source unchanged")
            }
            let id = row.get::<_, i64>(parent)?;
            if !seen.insert(id) {
                bail!("Duplicate Zotero deleted-search identity; source unchanged")
            }
            if let Some(record) = records.get_mut(&id) {
                record.deletion = Some(cells(row, &cols, &mut total)?);
            } else {
                unbound += 1;
            }
        }
    }
    let before = library.organization_snapshot()?;
    let mut next = before.clone();
    let mut existing: BTreeSet<_> = next
        .source_saved_search_receipts
        .iter()
        .map(|r| r.sha256.clone())
        .collect();
    for (id, record) in records {
        check()?;
        let receipt = SourceSavedSearchReceipt::new(
            source.namespace.clone(),
            record.library,
            record.key,
            id,
            json!({
                "status":"inert_unsupported_query_semantics",
                "header":record.header,
                "conditions_table_present":conditions_present,
                "conditions":record.conditions,
                "deleted_searches_table_present":deletion_present,
                "deletion":record.deletion,
            }),
        )?;
        if existing.insert(receipt.sha256.clone()) {
            next.source_saved_search_receipts.push(receipt);
        }
    }
    let new = next.source_saved_search_receipts.len() - before.source_saved_search_receipts.len();
    check()?;
    library.apply_organization_snapshot(&before, &next)?;
    report.unsupported_records += unbound;
    report.diagnostics.push(format!("{count} Zotero saved searches retained as inert organization evidence ({new} new); query execution unsupported. {unbound} conditions/deletion rows lack a matching search identity and require manual migration."));
    Ok(())
}
