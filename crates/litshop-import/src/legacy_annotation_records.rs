//! Preserve pre-PDF-reader Zotero annotation/highlight rows as inert evidence.
//! DOM text-node offsets and historical coordinates are not PDF anchors.
use super::*;
use rusqlite::types::ValueRef;

// The outer manifest already has a 64 MiB bound. Keep this legacy projection
// smaller, and fail explicitly before publication instead of truncating evidence.
const MAX_RAW_ROW_BYTES: usize = 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SOURCE_RECEIPT_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(super) struct LegacyAnnotationRecords {
    by_attachment: BTreeMap<i64, Vec<Value>>,
    pub(super) total: usize,
    pub(super) unbound: usize,
}

pub(super) fn cell(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => json!({"type":"null"}),
        ValueRef::Integer(n) => json!({"type":"integer","value":n}),
        // Preserve exact IEEE-754 bits, including values JSON cannot represent.
        ValueRef::Real(n) => json!({"type":"real","bits":format!("{:016x}",n.to_bits())}),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(s) => json!({"type":"text","value":s}),
            Err(_) => json!({"type":"text","encoding":"hex","value":hex::encode(bytes)}),
        },
        ValueRef::Blob(bytes) => json!({"type":"blob","encoding":"hex","value":hex::encode(bytes)}),
    }
}

impl LegacyAnnotationRecords {
    pub(super) fn read(
        conn: &Connection,
        items: &[LegacyItem],
        attachments: &HashMap<i64, Attachment>,
    ) -> Result<Self> {
        let mut result = Self::default();
        let mut source_bytes = 0usize;
        let known: BTreeMap<_, _> = items.iter().map(|i| (i.id, i)).collect();
        for name in ["annotations", "highlights"] {
            if !table(conn, name)? {
                continue;
            }
            // Table names are internal constants. Source-controlled column names
            // are only JSON evidence, never interpolated into SQL.
            let mut stmt = conn.prepare(&format!("SELECT * FROM {name}"))?;
            let columns = stmt
                .column_names()
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>();
            let source_index = columns
                .iter()
                .position(|n| n.eq_ignore_ascii_case("itemID"));
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                result.total += 1;
                // A row can only bind to an existing, nondeleted attachment
                // item. Never reinterpret annotation IDs, strings or root keys
                // as attachment IDs.
                let source = match source_index.map(|i| row.get_ref(i)).transpose()? {
                    Some(ValueRef::Integer(id)) => known
                        .get(&id)
                        .copied()
                        .filter(|i| i.kind == "attachment" && attachments.contains_key(&id)),
                    _ => None,
                };
                let Some(source) = source else {
                    result.unbound += 1;
                    continue;
                };
                let mut values = Vec::with_capacity(columns.len());
                let mut raw_bytes = 0usize;
                for (i, column) in columns.iter().enumerate() {
                    let value = row.get_ref(i)?;
                    let len = match value {
                        ValueRef::Text(v) | ValueRef::Blob(v) => v.len(),
                        _ => 8,
                    };
                    raw_bytes = raw_bytes
                        .checked_add(column.len().saturating_add(len))
                        .ok_or_else(|| anyhow!("legacy annotation row size overflow"))?;
                    if raw_bytes > MAX_RAW_ROW_BYTES {
                        bail!("Legacy Zotero annotation row exceeds the 1 MiB preservation limit; source is unchanged")
                    }
                    values.push(json!({"column":column,"cell":cell(value)}));
                }
                let record = json!({
                    "source_table":name,
                    "source_attachment_item_id":source.id,
                    "source_attachment_library_id":source.library,
                    "source_attachment_key":source.key,
                    "geometry_status":"unsupported_legacy_anchor",
                    "cells":values,
                });
                let size = serde_json::to_vec(&record)?.len();
                source_bytes = source_bytes
                    .checked_add(size)
                    .ok_or_else(|| anyhow!("legacy annotation receipt size overflow"))?;
                if size > MAX_RECEIPT_BYTES || source_bytes > MAX_SOURCE_RECEIPT_BYTES {
                    bail!("Legacy Zotero annotation receipts exceed preservation limit; source is unchanged")
                }
                result
                    .by_attachment
                    .entry(source.id)
                    .or_default()
                    .push(record);
            }
        }
        // Stable migration bytes independent of SQLite row enumeration order.
        for rows in result.by_attachment.values_mut() {
            rows.sort_by_cached_key(Value::to_string);
        }
        Ok(result)
    }

    pub(super) fn check_unit_receipt(records: &[Value]) -> Result<()> {
        if serde_json::to_vec(records)?.len() > MAX_RECEIPT_BYTES {
            bail!("Legacy Zotero annotation receipts exceed 8 MiB per unit; source is unchanged")
        }
        Ok(())
    }

    pub(super) fn for_attachment(&self, id: i64) -> &[Value] {
        self.by_attachment
            .get(&id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
