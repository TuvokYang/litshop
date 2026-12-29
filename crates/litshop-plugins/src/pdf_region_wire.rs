//! Canonical admission for exact PDF region selection, independent of grant.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const TOOL: &str = "read_pdf_region";
pub const KEYS: &[&str] = &[
    "id",
    "expected_revision",
    "attachment_id",
    "version",
    "sha256",
    "page",
    "rect_ppm",
];
pub const PPM: u32 = 1_000_000;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PdfRegionArgs {
    pub id: String,
    pub expected_revision: u64,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
    pub page: u32,
    /// Normalized visible page, top-left origin. Exact fixed-point integers.
    pub rect_ppm: [u32; 4],
}
fn id(v: &Value) -> Result<String> {
    let s = v.as_str().context("canonical UUID required")?;
    ensure!(
        uuid::Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s),
        "invalid canonical PDF identity"
    );
    Ok(s.into())
}
fn positive(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n > 0)
        .context("positive exact integer required")
}
pub fn rectangle(v: &Value) -> Result<[u32; 4]> {
    let a = v
        .as_array()
        .filter(|a| a.len() == 4)
        .context("exact four rectangle coordinates required")?;
    let mut rect = [0; 4];
    for (i, value) in a.iter().enumerate() {
        rect[i] = u32::try_from(value.as_u64().context("normalized PPM integer required")?)?;
        ensure!(rect[i] <= PPM, "PDF normalized coordinate outside bounds");
    }
    ensure!(
        rect[0] < rect[2] && rect[1] < rect[3],
        "PDF rectangle must be increasing"
    );
    Ok(rect)
}
pub fn parse(v: &Value) -> Result<PdfRegionArgs> {
    let map = v.as_object().context("exact PDF region object required")?;
    ensure!(
        map.len() == KEYS.len()
            && map.keys().all(|k| KEYS.contains(&k.as_str()))
            && serde_json::to_vec(v)?.len() <= 1024,
        "unknown, missing or excessive PDF selection argument"
    );
    let sha = v["sha256"].as_str().context("original SHA-256 required")?;
    ensure!(
        sha.len() == 64
            && sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid original SHA-256"
    );
    Ok(PdfRegionArgs {
        id: id(&v["id"])?,
        expected_revision: positive(&v["expected_revision"])?,
        attachment_id: id(&v["attachment_id"])?,
        version: positive(&v["version"])?,
        sha256: sha.into(),
        page: u32::try_from(positive(&v["page"])?)?,
        rect_ppm: rectangle(&v["rect_ppm"])?,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_input_rectangle_and_identity_boundaries() {
        let args = json!({"id":uuid::Uuid::new_v4().to_string(),"expected_revision":1,"attachment_id":uuid::Uuid::new_v4().to_string(),"version":1,"sha256":"a".repeat(64),"page":1,"rect_ppm":[0,0,1_000_000,1_000_000]});
        assert!(parse(&args).is_ok());
        for rect in [
            json!([0, 0, 0, 1]),
            json!([0, 1, 1, 0]),
            json!([0, 0, 1_000_001, 1]),
            json!([0, 0, 0.5, 1]),
            json!([-1, 0, 1, 1]),
            json!([0, 0, 1, 1, 1]),
            json!([0, 0, 1]),
        ] {
            let mut a = args.clone();
            a["rect_ppm"] = rect;
            assert!(parse(&a).is_err());
        }
        for (k, v) in [
            ("page", json!(0)),
            ("page", json!(u64::MAX)),
            ("expected_revision", json!(0)),
            ("id", json!(uuid::Uuid::nil().to_string())),
            ("path", json!("/tmp/private.pdf")),
            ("sha256", json!("A".repeat(64))),
        ] {
            let mut a = args.clone();
            a[k] = v;
            assert!(parse(&a).is_err(), "{k}");
        }
    }
}
