//! Zotero feed subscription/entry provenance, never an active feed downloader.
//! Official schema: resource/schema/userdata.sql, feeds and feedItems tables.
//! Endpoint and error text are not selected from SQLite at all.
use super::*;
use litshop_core::{FeedArchiveCell, SourceFeedSubscriptionFields, SourceFeedSubscriptionReceipt};
use rusqlite::types::ValueRef;

const MAX_SUBSCRIPTIONS: usize = 4096;
const MAX_ENTRIES: usize = 100_000;
const MAX_ENTRY_RECEIPT_BYTES: usize = 64 * 1024 * 1024;
const MAX_UNIT_RECEIPT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct FeedData {
    subscriptions: BTreeMap<i64, SourceFeedSubscriptionFields>,
    entries: BTreeMap<i64, Value>,
    subscription_count: usize,
    entry_count: usize,
    withheld_guid: usize,
    withheld_state: usize,
    unconfirmed_library: usize,
    diagnostics: Vec<String>,
}

// Queries only internal schema column names. Absent legacy columns get a
// distinct missing state, not synthetic NULL or zero.
fn optional_column(conn: &Connection, table_name: &str, name: &str) -> Result<Option<String>> {
    Ok(column(conn, table_name, name)?.then(|| quote_column(name)))
}
fn quote_column(name: &str) -> String {
    format!("\"{name}\"")
}
fn expr(column: &Option<String>) -> &str {
    column.as_deref().unwrap_or("NULL")
}
fn count(conn: &Connection, name: &str) -> Result<usize> {
    Ok(conn
        .query_row(&format!("SELECT count(*) FROM {name}"), [], |r| {
            r.get::<_, i64>(0)
        })?
        .try_into()?)
}
fn cell(
    row: &rusqlite::Row<'_>,
    idx: usize,
    present: bool,
    text_safe: fn(&str) -> bool,
    sensitive: bool,
) -> Result<FeedArchiveCell> {
    if !present {
        return Ok(FeedArchiveCell::Missing);
    }
    Ok(match row.get_ref(idx)? {
        ValueRef::Null => FeedArchiveCell::Null,
        ValueRef::Integer(n) => FeedArchiveCell::Integer(n),
        ValueRef::Real(n) => FeedArchiveCell::RealBits(format!("{:016x}", n.to_bits())),
        ValueRef::Text(b) if b.len() > 2048 && sensitive => {
            FeedArchiveCell::WithheldPotentialSecret
        }
        ValueRef::Text(b) if b.len() > 2048 => FeedArchiveCell::WithheldUnsupported,
        ValueRef::Text(b) => match std::str::from_utf8(b) {
            Ok(s) if text_safe(s) => FeedArchiveCell::Text(s.to_owned()),
            _ if sensitive => FeedArchiveCell::WithheldPotentialSecret,
            _ => FeedArchiveCell::WithheldUnsupported,
        },
        ValueRef::Blob(_) if sensitive => FeedArchiveCell::WithheldPotentialSecret,
        ValueRef::Blob(_) => FeedArchiveCell::WithheldUnsupported,
    })
}
fn exists_expr(col: &Option<String>) -> String {
    col.as_ref()
        .map(|c| format!("CASE WHEN {c} IS NOT NULL AND length({c})>0 THEN 1 ELSE 0 END"))
        .unwrap_or("0".into())
}
impl FeedData {
    pub(super) fn read(
        conn: &Connection,
        items: &[LegacyItem],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Self> {
        let mut data = Self::default();
        if table(conn, "feeds")? {
            data.subscription_count = count(conn, "feeds")?;
            if data.subscription_count > MAX_SUBSCRIPTIONS {
                data.diagnostics.push("Zotero feed subscriptions exceed the archival limit; existing item import unchanged, manual subscription migration required".into());
            } else if let Some(id) = optional_column(conn, "feeds", "libraryID")? {
                let columns = [
                    "name",
                    "lastUpdate",
                    "lastCheck",
                    "cleanupReadAfter",
                    "cleanupUnreadAfter",
                    "refreshInterval",
                ]
                .iter()
                .map(|n| optional_column(conn, "feeds", n))
                .collect::<Result<Vec<_>>>()?;
                let url = optional_column(conn, "feeds", "url")?;
                let error = optional_column(conn, "feeds", "lastCheckError")?;
                let sql = format!(
                    "SELECT {id},{},{},{} FROM feeds ORDER BY {id}",
                    columns.iter().map(expr).collect::<Vec<_>>().join(","),
                    exists_expr(&url),
                    exists_expr(&error)
                );
                let mut stmt = conn.prepare(&sql)?;
                let mut rows = stmt.query([])?;
                let mut duplicate = BTreeSet::new();
                while let Some(row) = rows.next()? {
                    check()?;
                    let ValueRef::Integer(id) = row.get_ref(0)? else {
                        continue;
                    };
                    if duplicate.contains(&id) {
                        continue;
                    }
                    let source = SourceFeedSubscriptionFields {
                        name: cell(
                            row,
                            1,
                            columns[0].is_some(),
                            FeedArchiveCell::safe_identifier_text,
                            true,
                        )?,
                        last_update: cell(
                            row,
                            2,
                            columns[1].is_some(),
                            FeedArchiveCell::safe_timestamp_text,
                            false,
                        )?,
                        last_check: cell(
                            row,
                            3,
                            columns[2].is_some(),
                            FeedArchiveCell::safe_timestamp_text,
                            false,
                        )?,
                        cleanup_read_after: cell(
                            row,
                            4,
                            columns[3].is_some(),
                            FeedArchiveCell::safe_interval_text,
                            false,
                        )?,
                        cleanup_unread_after: cell(
                            row,
                            5,
                            columns[4].is_some(),
                            FeedArchiveCell::safe_interval_text,
                            false,
                        )?,
                        refresh_interval: cell(
                            row,
                            6,
                            columns[5].is_some(),
                            FeedArchiveCell::safe_interval_text,
                            false,
                        )?,
                        endpoint_present_but_withheld: row.get::<_, i64>(7)? != 0,
                        last_check_error_present_but_withheld: row.get::<_, i64>(8)? != 0,
                    };
                    if data.subscriptions.insert(id, source).is_some() {
                        data.subscriptions.remove(&id);
                        duplicate.insert(id);
                    }
                }
            } else {
                data.diagnostics.push("Zotero feeds table lacks library identity; no subscription association inferred".into());
            }
        }
        if !table(conn, "feedItems")? {
            return Ok(data);
        }
        data.entry_count = count(conn, "feedItems")?;
        if data.entry_count > MAX_ENTRIES {
            data.diagnostics.push("Zotero feed entry state exceeds archival limit; existing item import unchanged, manual entry-state migration required".into());
            return Ok(data);
        }
        let Some(id) = optional_column(conn, "feedItems", "itemID")? else {
            data.diagnostics
                .push("Zotero feedItems table lacks itemID; no entry association inferred".into());
            return Ok(data);
        };
        let columns = ["guid", "readTime", "translatedTime"]
            .iter()
            .map(|n| optional_column(conn, "feedItems", n))
            .collect::<Result<Vec<_>>>()?;
        let sql = format!(
            "SELECT {id},{} FROM feedItems ORDER BY {id}",
            columns.iter().map(expr).collect::<Vec<_>>().join(",")
        );
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let known = items
            .iter()
            .map(|item| (item.id, item))
            .collect::<BTreeMap<_, _>>();
        let mut duplicates = BTreeSet::new();
        let mut receipt_bytes = 0usize;
        while let Some(row) = rows.next()? {
            check()?;
            let ValueRef::Integer(id) = row.get_ref(0)? else {
                continue;
            };
            let Some(item) = known.get(&id) else { continue };
            if duplicates.contains(&id) {
                continue;
            }
            let guid = cell(
                row,
                1,
                columns[0].is_some(),
                FeedArchiveCell::safe_identifier_text,
                true,
            )?;
            let read_time = cell(
                row,
                2,
                columns[1].is_some(),
                FeedArchiveCell::safe_timestamp_text,
                false,
            )?;
            let translated_time = cell(
                row,
                3,
                columns[2].is_some(),
                FeedArchiveCell::safe_timestamp_text,
                false,
            )?;
            let receipt = json!({
                "status":"inert_zotero_feed_entry_state",
                "source_item_id":item.id,
                "source_item_key":item.key,
                "source_library_id":item.library,
                "source_subscription_library_confirmed":data.subscriptions.contains_key(&item.library),
                "guid":guid,"read_time":read_time,"translated_time":translated_time,
            });
            receipt_bytes = receipt_bytes
                .checked_add(serde_json::to_vec(&receipt)?.len())
                .context("feed entry receipt size overflow")?;
            if receipt_bytes > MAX_ENTRY_RECEIPT_BYTES {
                data.entries.clear();
                data.diagnostics.push("Zotero feed entry receipts exceed archival byte limit; existing item import unchanged, no partial state receipts published".into());
                return Ok(data);
            }
            if data.entries.insert(id, receipt).is_some() {
                data.entries.remove(&id);
                duplicates.insert(id);
            }
        }
        data.withheld_guid = data
            .entries
            .values()
            .filter(|r| r["guid"]["type"] == "withheld_potential_secret")
            .count();
        data.withheld_state = data
            .entries
            .values()
            .map(|entry| {
                ["read_time", "translated_time"]
                    .iter()
                    .filter(|field| {
                        entry[**field]["type"] == "withheld_unsupported"
                            || entry[**field]["type"] == "withheld_potential_secret"
                    })
                    .count()
            })
            .sum();
        data.unconfirmed_library = data
            .entries
            .values()
            .filter(|r| r["source_subscription_library_confirmed"] == false)
            .count();
        Ok(data)
    }
    pub(super) fn for_item(&self, id: i64) -> Option<&Value> {
        self.entries.get(&id)
    }

    pub(super) fn unit_receipts(
        &self,
        members: &[&LegacyItem],
        source_namespace: &str,
    ) -> Result<Vec<Value>> {
        let mut result = Vec::new();
        let mut bytes = 2usize;
        for item in members {
            if let Some(receipt) = self.for_item(item.id) {
                let mut receipt = receipt.clone();
                receipt["source_namespace"] = json!(source_namespace);
                bytes = bytes
                    .checked_add(serde_json::to_vec(&receipt)?.len() + 1)
                    .context("feed unit receipt size overflow")?;
                if bytes > MAX_UNIT_RECEIPT_BYTES {
                    bail!("Zotero feed entry evidence exceeds per-unit preservation limit; source unchanged")
                }
                result.push(receipt);
            }
        }
        Ok(result)
    }

    pub(super) fn report_and_migrate(
        &self,
        source: &Source,
        library: &mut Library,
        report: &mut ImportReport,
        groups: &BTreeMap<i64, Vec<&LegacyItem>>,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        report.diagnostics.extend(self.diagnostics.iter().cloned());
        report.unsupported_records += self.entry_count + self.subscription_count;
        if self.entry_count > 0 {
            let eligible = groups
                .values()
                .flat_map(|members| members.iter())
                .filter(|m| self.for_item(m.id).is_some())
                .count();
            report.diagnostics.push(format!("{} Zotero feed entry state records: {eligible} eligible for inert .lit receipts; {} cannot be associated with imported units; {} potential-secret GUID values and {} unsupported state values withheld, {} entries lack confirmed subscription identity. Existing item import behavior unchanged; older completed imports are not rewritten.",self.entry_count,self.entry_count-eligible,self.withheld_guid,self.withheld_state,self.unconfirmed_library));
        }
        if self.subscription_count > 0 {
            let before = library.organization_snapshot()?;
            let mut next = before.clone();
            let mut existing = next
                .source_feed_subscription_receipts
                .iter()
                .map(|r| r.sha256.clone())
                .collect::<BTreeSet<_>>();
            let mut omitted_names = 0usize;
            let mut endpoints = 0usize;
            let mut errors = 0usize;
            let mut omitted_states = 0usize;
            for (id, fields) in &self.subscriptions {
                check()?;
                omitted_names += usize::from(fields.name.withheld());
                endpoints += usize::from(fields.endpoint_present_but_withheld);
                errors += usize::from(fields.last_check_error_present_but_withheld);
                omitted_states += [
                    &fields.last_update,
                    &fields.last_check,
                    &fields.cleanup_read_after,
                    &fields.cleanup_unread_after,
                    &fields.refresh_interval,
                ]
                .iter()
                .filter(|c| c.withheld())
                .count();
                let receipt = SourceFeedSubscriptionReceipt::new(
                    source.namespace.clone(),
                    *id,
                    fields.clone(),
                )?;
                if existing.insert(receipt.sha256.clone()) {
                    next.source_feed_subscription_receipts.push(receipt);
                }
            }
            let added = next.source_feed_subscription_receipts.len()
                - before.source_feed_subscription_receipts.len();
            check()?;
            library.apply_organization_snapshot(&before, &next)?;
            report.diagnostics.push(format!("{} Zotero subscriptions: {} inert organization receipts ({added} new), {} unresolved identities. {endpoints} subscription endpoints, {errors} raw errors, {omitted_names} unsafe names and {omitted_states} unsupported state values withheld for privacy or invalid encoding; no active feed subscription or complete endpoint restoration. Original source remains available for reviewed manual reconnection.",self.subscription_count,self.subscriptions.len(),self.subscription_count-self.subscriptions.len()));
        }
        Ok(())
    }
}
