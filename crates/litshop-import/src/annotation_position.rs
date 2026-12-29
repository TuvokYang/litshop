//! Modern Zotero annotation position is a JSON string in SQLite. Keep its
//! exact typed source cell; rendering is a separate, duplicate-safe projection.
use anyhow::{bail, ensure, Context, Result};
use rusqlite::types::ValueRef;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{json, Map, Number, Value};
use std::fmt;

const MAX_RAW_ROW: usize = 4 * 1024 * 1024;
const MAX_RECEIPT_ROW: usize = 8 * 1024 * 1024;
const MAX_RENDER_JSON: usize = 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_MEMBERS: usize = 100_000;
pub(super) const MAX_SOURCE_RECEIPTS: usize = 256 * 1024 * 1024;
pub(super) const MAX_UNIT_RECEIPTS: usize = 16 * 1024 * 1024;

pub(super) struct PositionEvidence {
    pub source: Value,
    pub projection: Value,
    pub status: &'static str,
    pub receipt_bytes: usize,
}

pub(super) fn capture(cell: ValueRef<'_>, present: bool) -> Result<PositionEvidence> {
    let raw_bytes = match cell {
        ValueRef::Text(b) | ValueRef::Blob(b) => b.len(),
        _ => 8,
    };
    ensure!(
        raw_bytes <= MAX_RAW_ROW,
        "Zotero annotation position exceeds exact source row preservation limit; source unchanged"
    );
    let source = if present {
        super::legacy_annotation_records::cell(cell)
    } else {
        json!({"type":"missing"})
    };
    let receipt_bytes = serde_json::to_vec(&source)?.len();
    ensure!(
        receipt_bytes <= MAX_RECEIPT_ROW,
        "Zotero annotation position receipt exceeds row preservation limit; source unchanged"
    );
    let (projection, status) = if !present {
        (Value::Null, "missing_column")
    } else {
        match cell {
            ValueRef::Text(bytes) if bytes.len() > MAX_RENDER_JSON => {
                (Value::Null, "too_large_for_geometry")
            }
            ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
                Err(_) => (Value::Null, "invalid_utf8"),
                Ok(text) => match parse(text) {
                    Ok(v) if v.is_object() => (v, "parsed"),
                    Ok(_) => (Value::Null, "non_object_json"),
                    Err(e) if e.to_string().contains("duplicate annotation position key") => {
                        (Value::Null, "ambiguous_duplicate_key")
                    }
                    Err(_) => (Value::Null, "invalid_json"),
                },
            },
            ValueRef::Null => (Value::Null, "null_position"),
            _ => (Value::Null, "non_text_position"),
        }
    };
    Ok(PositionEvidence {
        source,
        projection,
        status,
        receipt_bytes,
    })
}
pub(super) fn checked_total(total: usize, bytes: usize, maximum: usize) -> Result<usize> {
    let sum = total
        .checked_add(bytes)
        .context("annotation position receipt size overflow")?;
    if sum > maximum {
        bail!("Zotero annotation position receipts exceed preservation budget; source unchanged")
    }
    Ok(sum)
}

// The normal serde_json::Value map decoder silently replaces duplicate keys.
// Decode into a fresh map while checking decoded-key identity at every depth.
struct PositionVisitor(usize);
impl<'de> DeserializeSeed<'de> for PositionVisitor {
    type Value = Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        if self.0 > MAX_DEPTH {
            return Err(de::Error::custom("annotation position depth limit"));
        }
        d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for PositionVisitor {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unambiguous bounded annotation JSON")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("nonfinite annotation JSON number"))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut result = Vec::new();
        while let Some(value) = seq.next_element_seed(PositionVisitor(self.0 + 1))? {
            if result.len() >= MAX_MEMBERS {
                return Err(de::Error::custom("annotation position array budget"));
            }
            result.push(value);
        }
        Ok(Value::Array(result))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut result = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if result.contains_key(&key) {
                return Err(de::Error::custom("duplicate annotation position key"));
            }
            if result.len() >= MAX_MEMBERS {
                return Err(de::Error::custom("annotation position object budget"));
            }
            result.insert(key, map.next_value_seed(PositionVisitor(self.0 + 1))?);
        }
        Ok(Value::Object(result))
    }
}
fn parse(input: &str) -> serde_json::Result<Value> {
    let mut de = serde_json::Deserializer::from_str(input);
    let value = PositionVisitor(0).deserialize(&mut de)?;
    de.end()?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_position_parser_retains_raw_and_rejects_every_ambiguity() -> Result<()> {
        let good =
            r#"{ "pageIndex" : 0, "rects":[[20.00,55,70,73]],"extra":{"n":[true,null,-1.25]} }"#;
        let capture_good = capture(ValueRef::Text(good.as_bytes()), true)?;
        assert_eq!(capture_good.source["value"], good);
        assert_eq!(capture_good.status, "parsed");
        assert_eq!(
            capture_good.projection,
            serde_json::from_str::<Value>(good)?
        );
        for (raw, status) in [
            (
                r#"{"pageIndex":0,"pageIndex":1,"rects":[[20,55,70,73]]}"#,
                "ambiguous_duplicate_key",
            ),
            (
                r#"{"pageIndex":0,"rects":[[20,55,70,73]],"nested":{"x":1,"\u0078":2}}"#,
                "ambiguous_duplicate_key",
            ),
            (r#"{"pageIndex":0} {}"#, "invalid_json"),
            ("[0,1]", "non_object_json"),
        ] {
            let captured = capture(ValueRef::Text(raw.as_bytes()), true)?;
            assert_eq!(captured.status, status);
            assert!(captured.projection.is_null());
            assert_eq!(captured.source["value"], raw);
        }
        let invalid = capture(ValueRef::Text(b"\xff\x00"), true)?;
        assert_eq!(
            invalid.source,
            json!({"type":"text","encoding":"hex","value":"ff00"})
        );
        assert_eq!(invalid.status, "invalid_utf8");
        assert!(invalid.projection.is_null());
        let blob = capture(ValueRef::Blob(br#"{"pageIndex":0}"#), true)?;
        assert_eq!(blob.status, "non_text_position");
        assert_eq!(blob.source["type"], "blob");
        let missing = capture(ValueRef::Null, false)?;
        assert_eq!(missing.source, json!({"type":"missing"}));
        let oversized = " ".repeat(MAX_RENDER_JSON + 1);
        let retained = capture(ValueRef::Text(oversized.as_bytes()), true)?;
        assert_eq!(retained.status, "too_large_for_geometry");
        assert_eq!(
            retained.source["value"].as_str().unwrap().len(),
            oversized.len()
        );
        assert!(capture(ValueRef::Text(&vec![b'x'; MAX_RAW_ROW + 1]), true).is_err());
        assert!(checked_total(MAX_UNIT_RECEIPTS, 1, MAX_UNIT_RECEIPTS).is_err());
        Ok(())
    }
}
