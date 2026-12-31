//! Wire syntax only. A valid name is not a registered or authorized tool.
use anyhow::{ensure, Result};
use serde_json::Value;

pub fn identifier(s: &str) -> bool {
    (1..=44).contains(&s.len()) && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
pub fn is_name(name: &str) -> bool {
    name.strip_prefix("ptc_").is_some_and(identifier)
}
pub fn validate_args(v: &Value) -> Result<()> {
    let args = v.as_object().ok_or_else(|| anyhow::anyhow!("expected PTC argument object"))?;
    ensure!(args.len() <= 12 && args.iter().all(|(k,v)| identifier(k) && v.as_str().is_some_and(|s| s.len() <= 4096)) && serde_json::to_vec(v)?.len() <= 8192, "invalid PTC arguments");
    Ok(())
}
pub fn decode_manifest(bytes: &[u8]) -> Result<Value> {
    ensure!(bytes.len() <= 32768, "PTC manifest too large");
    Ok(crate::strict_json::decode(bytes, crate::strict_json::JsonPolicy::Xml)?)
}
