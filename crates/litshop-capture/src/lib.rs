//! Independent capture/import connector. Browser content is supplied by the
//! user's explicit extension action; the native connector never fetches
//! arbitrary URLs or interprets HTML/script. Files stay in the unit directory.
pub mod literature_search;
pub mod browser_session;
pub mod extension_bundle;
pub mod browser_navigation;
mod owner_connector;
pub mod provider_handoff;
pub mod acquisition;
pub use owner_connector::{OwnerCapture, OwnerConnector, capture_scope_for_root};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::Engine;
use litshop_core::{
    identifier::{normalize_arxiv, normalize_doi, normalize_isbn, normalize_pmid},
    Library, Metadata,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use url::Url;

pub const API_VERSION: u32 = 1;
const MAX_REQUEST: u64 = 96 * 1024 * 1024;
const MAX_HTML: usize = 16 * 1024 * 1024;
const MAX_RESOURCE: usize = 16 * 1024 * 1024;
const MAX_TOTAL: usize = 64 * 1024 * 1024;
const MAX_PDF: usize = 48 * 1024 * 1024;
const MAX_RESOURCES: usize = 2048;
const MAX_BIB: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CaptureRequest {
    pub api_version: u32,
    /// Random canonical v4 UUID assigned before the first submission.
    /// Its matching new native identity makes an exact replay idempotent.
    pub operation_id: Option<String>,
    /// Opaque connector scope from authenticated /v1/status, when using
    /// browser HTTP. Prevents replay into a newly selected local library.
    pub expected_capture_scope: Option<String>,
    pub title: String,
    pub url: Option<String>,
    pub html: Option<String>,
    pub selection: Option<String>,
    /// CSL JSON metadata, such as DOI/author/issued. Unknown fields survive.
    pub metadata: Value,
    pub resources: Vec<CapturedResource>,
    /// Additive field; omitting None preserves the pre-PDF canonical request
    /// SHA and exact idempotent replay of already committed old captures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf: Option<CapturedPdf>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedPdf {
    pub mime: String,
    pub sha256: String,
    pub data_base64: String,
}
fn decode_captured_pdf(pdf: &CapturedPdf) -> Result<Vec<u8>> {
    ensure!(pdf.mime == "application/pdf", "captured full text must be application/pdf");
    ensure!(pdf.sha256.len() == 64 && pdf.sha256.bytes().all(|b| b.is_ascii_digit() || matches!(b,b'a'..=b'f')), "invalid captured PDF SHA-256");
    ensure!(pdf.data_base64.len() <= 4 * (MAX_PDF / 3 + 1), "encoded PDF exceeds limit");
    let bytes=base64::engine::general_purpose::STANDARD.decode(&pdf.data_base64).context("PDF base64")?;
    ensure!(bytes.len() <= MAX_PDF, "PDF exceeds 48 MiB");
    ensure!(bytes.len() >= 14 && (&bytes[..7] == b"%PDF-1." && matches!(bytes[7], b'0'..=b'7') || &bytes[..8] == b"%PDF-2.0") && matches!(bytes[8], b'\r' | b'\n'), "invalid PDF header");
    let end=bytes.iter().rposition(|b| !matches!(*b, b' ' | b'\t' | b'\r' | b'\n' | 0)).map(|i| i+1).unwrap_or(0);
    ensure!(end >= 5 && &bytes[end-5..end] == b"%%EOF", "missing PDF terminal marker");
    ensure!(hex::encode(Sha256::digest(&bytes)) == pdf.sha256, "captured PDF SHA-256 mismatch");
    Ok(bytes)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedResource {
    pub path: String,
    pub mime: String,
    pub data_base64: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub title: String,
    pub metadata: Metadata,
    /// User-selected bibliography note text, retained as inert native notes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedEntry {
    pub id: String,
    pub title: String,
    pub url: Option<String>,
    pub published: Option<String>,
    pub summary: Option<String>,
    pub authors: Vec<String>,
}

fn safe_path(s: &str) -> Result<PathBuf> {
    ensure!(
        !s.is_empty()
            && !s.starts_with('/')
            && s.len() <= 1024
            && !s.contains('\\')
            && !s.contains(':')
            && !s.contains('%')
            && !s.contains('#')
            && !s.contains('\0'),
        "invalid resource path"
    );
    let mut out = PathBuf::new();
    for part in s.split('/') {
        ensure!(
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.len() <= 240
                && !part.ends_with('.')
                && !part.ends_with(' ')
                && !part
                    .chars()
                    .any(|c| c.is_control() || "<>\"|?*".contains(c)),
            "unsafe resource path"
        );
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        ensure!(
            !matches!(
                stem.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            ),
            "reserved resource path"
        );
        out.push(part);
    }
    Ok(out)
}
fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    fs::create_dir_all(
        path.parent()
            .ok_or_else(|| anyhow!("resource missing parent"))?,
    )?;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}
fn strfield(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|s| !s.trim().is_empty())
}
fn strvalue(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn date_from_csl(v: &Value) -> Option<String> {
    let issued = v.get("issued")?;
    if issued.is_null() {
        return None;
    }
    if let Some(s) = issued.as_str() {
        return Some(if s.len() <= 4096 {
            s.to_owned()
        } else {
            "Invalid source date".into()
        });
    }
    let number = |p: &Value| {
        p.as_i64()
            .or_else(|| p.as_str().and_then(|s| s.parse::<i64>().ok()))
    };
    let format_endpoint = |p: &Value| -> Option<String> {
        let p = p.as_array()?;
        if !(1..=3).contains(&p.len()) {
            return None;
        }
        let values = p.iter().map(number).collect::<Option<Vec<_>>>()?;
        if values.iter().skip(1).any(|n| *n < 0) {
            return None;
        }
        Some(match values.as_slice() {
            [y] => format!("{y:04}"),
            [y, m] => format!("{y:04}-{m:02}"),
            [y, m, d] => format!("{y:04}-{m:02}-{d:02}"),
            _ => return None,
        })
    };
    if let Some(parts) = issued.get("date-parts").and_then(Value::as_array) {
        if (1..=2).contains(&parts.len()) {
            if let Some(endpoints) = parts
                .iter()
                .map(format_endpoint)
                .collect::<Option<Vec<_>>>()
            {
                let circa = issued
                    .get("circa")
                    .is_some_and(|v| v == true || v == 1 || v == "true");
                if circa {
                    return Some(if endpoints.len() == 1 {
                        format!("{}~", endpoints[0])
                    } else {
                        format!("circa {}", endpoints.join("/"))
                    });
                }
                return Some(endpoints.join("/"));
            }
        }
    }
    // Malformed structured date data remains visibly malformed source
    // evidence, never an apparently exact year inferred from a partial array.
    strfield(issued, "literal")
        .filter(|s| s.len() <= 4096)
        .or_else(|| strfield(issued, "raw").filter(|s| s.len() <= 4096))
        .or_else(|| {
            // Unknown or nested source objects are retained in raw csl_json,
            // never surfaced as an apparently bibliographic date string.
            let mut known = serde_json::Map::new();
            for (key, value) in issued.as_object().into_iter().flatten() {
                let safe = match key.as_str() {
                    "date-parts" => value
                        .as_array()
                        .filter(|a| a.len() <= 16)
                        .and_then(|a| {
                            a.iter()
                                .map(|p| {
                                    p.as_array().filter(|a| a.len() <= 16).map(|a| {
                                        Value::Array(
                                            a.iter()
                                                .map(|v| {
                                                    if v.is_null()
                                                        || v.is_boolean()
                                                        || v.is_number()
                                                        || v.as_str().is_some_and(|s| {
                                                            !s.is_empty()
                                                                && s.len() <= 16
                                                                && s.bytes().all(|b| {
                                                                    b.is_ascii_digit() || b == b'-'
                                                                })
                                                        })
                                                    {
                                                        v.clone()
                                                    } else {
                                                        Value::Null
                                                    }
                                                })
                                                .collect(),
                                        )
                                    })
                                })
                                .collect::<Option<Vec<_>>>()
                        })
                        .map(Value::Array)
                        .unwrap_or_else(|| json!([])),
                    "raw" | "literal" => {
                        if value.as_str().is_some_and(|s| s.len() <= 4096) {
                            value.clone()
                        } else {
                            Value::Null
                        }
                    }
                    "season" | "circa" => {
                        if value.is_null()
                            || value.is_number()
                            || value.is_boolean()
                            || value.as_str().is_some_and(|s| s.len() <= 32)
                        {
                            value.clone()
                        } else {
                            Value::Null
                        }
                    }
                    _ => continue,
                };
                known.insert(key.clone(), safe);
            }
            Some(if known.is_empty() {
                "Invalid source date".into()
            } else {
                Value::Object(known).to_string()
            })
        })
}
fn csl_record(v: &Value) -> Result<Record> {
    ensure!(v.is_object(), "bibliographic record must be an object");
    let title = strfield(v, "title").ok_or_else(|| anyhow!("bibliographic record has no title"))?;
    let creators = v
        .get("author")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    if let Some(s) = x.as_str() {
                        return Some(s.to_owned());
                    }
                    strfield(x, "literal").or_else(|| {
                        let mut name = [
                            "given",
                            "dropping-particle",
                            "non-dropping-particle",
                            "family",
                        ]
                        .iter()
                        .filter_map(|key| strfield(x, key))
                        .collect::<Vec<_>>()
                        .join(" ");
                        if let Some(suffix) = strfield(x, "suffix") {
                            if !name.is_empty() {
                                name.push_str(", ");
                            }
                            name.push_str(&suffix);
                        }
                        (!name.is_empty()).then_some(name)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let mut extra = BTreeMap::new();
    for (k, x) in v.as_object().unwrap() {
        // Native edit authority is never imported from a raw CSL field.
        // The original source object remains preserved in csl_json below.
        if matches!(
            k.as_str(),
            "lit_citation_field_overrides_v1"
                | "lit_citation_field_source_before_edit_v1"
                | "lit_source_date_display_v1"
        ) {
            continue;
        }
        if let Some(s) = strvalue(x) {
            extra.insert(k.clone(), s);
        }
    }
    // Normalize identifiers at the import boundary. Retain original source
    // values and diagnostics, never mistake invalid identifiers for verified ones.
    let raw_doi = strfield(v, "DOI").or_else(|| strfield(v, "doi"));
    let doi = raw_doi.as_deref().and_then(normalize_doi);
    if let Some(raw) = raw_doi.as_ref() {
        extra.insert("source_doi".into(), raw.clone());
        if let Some(valid) = &doi {
            extra.insert("DOI".into(), valid.clone());
        } else {
            extra.remove("DOI");
            extra.remove("doi");
            extra.insert(
                "doi_validation".into(),
                "invalid source identifier retained".into(),
            );
        }
    }
    let raw_isbn = v.get("ISBN").or_else(|| v.get("isbn"));
    if let Some(raw) = raw_isbn {
        extra.insert("source_isbn".into(), raw.to_string());
        let candidates: Vec<String> = match raw {
            Value::String(s) => s.split([';', ',', '\n']).map(str::to_owned).collect(),
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => vec![],
        };
        let mut seen = BTreeSet::new();
        let valid = candidates
            .iter()
            .filter_map(|s| normalize_isbn(s))
            .filter(|s| seen.insert(s.clone()))
            .collect::<Vec<_>>();
        if let Some(first) = valid.first() {
            extra.insert("ISBN".into(), first.clone());
            extra.insert("isbn_variants".into(), serde_json::to_string(&valid)?);
        } else {
            extra.remove("ISBN");
            extra.remove("isbn");
            extra.insert(
                "isbn_validation".into(),
                "invalid source identifier retained".into(),
            );
        }
    }
    if let Some(raw) = strfield(v, "PMID") {
        extra.insert("source_pmid".into(), raw.clone());
        if let Some(p) = normalize_pmid(&raw) {
            extra.insert("PMID".into(), p);
        } else {
            extra.remove("PMID");
            extra.insert(
                "pmid_validation".into(),
                "invalid source identifier retained".into(),
            );
        }
    }
    if let Some(raw) = strfield(v, "arXiv")
        .or_else(|| strfield(v, "arxiv"))
        .or_else(|| {
            strfield(v, "archive")
                .filter(|s| s.eq_ignore_ascii_case("arxiv"))
                .and_then(|_| {
                    strfield(v, "archive_location").or_else(|| strfield(v, "archiveLocation"))
                })
        })
    {
        extra.insert("source_arxiv".into(), raw.clone());
        if let Some(id) = normalize_arxiv(&raw) {
            extra.insert("arXiv".into(), id);
        } else {
            extra.remove("arXiv");
            extra.remove("arxiv");
            extra.insert(
                "arxiv_validation".into(),
                "invalid source arXiv ID retained".into(),
            );
        }
    }
    if let Some(raw) = strfield(v, "citation-key") {
        if !raw.is_empty()
            && raw.len() <= 128
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
        {
            extra.insert("citationKey".into(), raw);
        }
    }
    // Preserve complete original record including unknown keys and literal/structured names.
    extra.insert("csl_json".into(), serde_json::to_string(v)?);
    let tags = v
        .get("keyword")
        .and_then(Value::as_str)
        .map(|x| {
            x.split([',', ';'])
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    // CSL JSON has one standard note field. The optional Lit extension keeps
    // independent notes distinct for round trips, without interpreting markup.
    let notes = if let Some(a) = v.get("lit-notes").and_then(Value::as_array) {
        a.iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("invalid bibliography note"))
            })
            .collect::<Result<Vec<_>>>()?
    } else {
        strfield(v, "note").into_iter().collect()
    };
    validate_notes(&notes)?;
    let source_date = date_from_csl(v);
    if let Some(date) = &source_date {
        extra.insert("lit_source_date_display_v1".into(), date.clone());
    }
    Ok(Record {
        title,
        notes,
        metadata: Metadata {
            creators,
            tags,
            collections: vec![],
            doi,
            date: source_date.or_else(|| {
                strfield(v, "date").map(|raw| {
                    // Tagged/BibTeX records may carry a literal date string. The
                    // same strict scholarly parser normalizes only whole valid
                    // dates; original raw string remains retained in csl_json.
                    let issued = scholarly_date::scholarly_date(&raw);
                    date_from_csl(&json!({"issued":issued})).unwrap_or(raw)
                })
            }),
            publication: strfield(v, "container-title").or_else(|| strfield(v, "publisher")),
            item_type: strfield(v, "type"),
            url: strfield(v, "URL").or_else(|| strfield(v, "url")),
            abstract_text: strfield(v, "abstract"),
            extra,
        },
    })
}
/// Explicitly remove common credential-bearing URL parameters before saving
/// browser bibliographic URLs or clickable snapshot links. This does not claim
/// the captured article text itself is a secret-free document.
fn credential_name(raw: &str) -> bool {
    let key = raw.to_ascii_lowercase();
    let key = key.strip_prefix("data-").unwrap_or(&key);
    matches!(
        key,
        "access_token"
            | "refresh_token"
            | "id_token"
            | "token"
            | "sessionid"
            | "session_id"
            | "session"
            | "sid"
            | "auth"
            | "authorization"
            | "password"
            | "secret"
            | "api_key"
            | "api-key"
            | "apikey"
            | "signature"
            | "sig"
            | "oauth_verifier"
            | "oauth_token"
            | "csrf-token"
            | "csrf_token"
            | "xsrf-token"
            | "xsrf_token"
            | "auth-token"
    ) || key.starts_with("x-amz-")
        || key.starts_with("x-goog-")
}
fn manual_provider_host(url: &Url)->bool {
    let host=url.host_str().unwrap_or("").trim_end_matches('.');
    host=="cnki.net"||host.ends_with(".cnki.net")||host=="ieee.org"||host.ends_with(".ieee.org")
}
/// Only stable, typed publisher coordinates count as an exact identity.
fn provider_identity(raw: &str) -> Option<String> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some()
        || url.port().is_some() || !manual_provider_host(&url) { return None; }
    let host = url.host_str()?.trim_end_matches('.');
    let path = url.path().trim_end_matches('/');
    if host == "ieeexplore.ieee.org" {
        let id = path.strip_prefix("/document/")?;
        if id.len() <= 20 && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
            return Some(format!("ieee:{id}"));
        }
        return None;
    }
    if !(host == "cnki.net" || host.ends_with(".cnki.net")) { return None; }
    let lower = path.to_ascii_lowercase();
    if !matches!(lower.as_str(), "/detail/detail.aspx"|"/kcms/detail/detail.aspx"|"/article/abstract"|"/kcms2/article/abstract") { return None; }
    let sanitized = Url::parse(&public_capture_url(raw)?).ok()?;
    let fields = sanitized.query_pairs().collect::<BTreeMap<_,_>>();
    let file = fields.get("filename")?;
    let db = fields.get("dbcode").or_else(||fields.get("dbname"))?;
    Some(format!("cnki:{}:{}", db.to_ascii_uppercase(), file.to_ascii_uppercase()))
}
fn reviewed_provider_url(raw: &str) -> Option<String> {
    let mut url = Url::parse(&public_capture_url(raw)?).ok()?;
    if url.scheme() != "https" || !manual_provider_host(&url) || url.port().is_some() { return None; }
    let host = url.host_str()?.trim_end_matches('.');
    let path = url.path().trim_end_matches('/');
    let stable_ieee = host == "ieeexplore.ieee.org" && path.strip_prefix("/document/")
        .is_some_and(|id| !id.is_empty() && id.len() <= 20 && id.bytes().all(|b|b.is_ascii_digit()));
    let stable_cnki = (host=="cnki.net" || host.ends_with(".cnki.net")) && {
        let lower=path.to_ascii_lowercase();
        matches!(lower.as_str(), "/detail/detail.aspx"|"/kcms/detail/detail.aspx"|"/article/abstract"|"/kcms2/article/abstract")
    };
    if stable_ieee {
        let path=path.to_owned();
        url.set_path(&path);url.set_query(None);
    } else if !stable_cnki || provider_identity(raw).is_none() {
        url.set_path("/");url.set_query(None);
    }
    Some(url.into())
}
fn provider_capture_duplicate_check(library: &Library, record: &Metadata) -> Result<()> {
    let doi = record.doi.as_deref().and_then(normalize_doi);
    let publisher = record.url.as_deref().and_then(provider_identity);
    if doi.is_none() && publisher.is_none() { return Ok(()); }
    // Authority, not a derived SQLite lookup. No metadata about the existing
    // item is disclosed. Exact operation replay returns earlier, idempotently.
    let ids = library.list_authoritative_unit_ids_for_recovery().map_err(|_|anyhow!("provider duplicate verification unavailable; no new unit created"))?;
    ensure!(ids.len() <= 200_000, "provider duplicate check exceeds library scan limit");
    for id in ids {
        let current = library.load(&id).map_err(|_|anyhow!("provider duplicate verification unavailable; no new unit created"))?;
        let same_doi = doi.as_ref().is_some_and(|value|
            current.metadata.doi.as_deref().and_then(normalize_doi).as_ref() == Some(value));
        let same_provider = publisher.as_ref().is_some_and(|value|
            current.metadata.url.as_deref().and_then(provider_identity).as_ref() == Some(value));
        ensure!(!same_doi && !same_provider, "matching literature identity already exists; no new unit created");
    }
    Ok(())
}
fn public_capture_url(raw: &str) -> Option<String> {
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    // Provider delivery/auth URLs can contain undocumented query keys.
    // Preserve only well-formed CNKI bibliographic coordinates; never
    // preserve signed PDF paths or fragments. For generic web capture the
    // existing known-credential redaction remains unchanged.
    if manual_provider_host(&url) {
        let host=url.host_str().unwrap_or("").trim_end_matches('.');
        let cnki=host=="cnki.net"||host.ends_with(".cnki.net");
        let direct_pdf=url.path().to_ascii_lowercase().ends_with(".pdf");
        let mut kept=BTreeMap::<String,String>::new();
        let mut ambiguous=false;
        if cnki&&!direct_pdf {
            for (key,value) in url.query_pairs(){
                let key=key.to_ascii_lowercase();
                if matches!(key.as_str(),"dbcode"|"dbname"|"filename"){
                    let valid=!value.is_empty()&&value.len()<=128&&value.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-');
                    if !valid || kept.insert(key,value.into_owned()).is_some(){ambiguous=true;}
                }
            }
        }
        url.set_query(None);url.set_fragment(None);
        if direct_pdf {url.set_path("/");}
        if !ambiguous&&kept.contains_key("filename")&&(kept.contains_key("dbcode")||kept.contains_key("dbname")){
            url.query_pairs_mut().extend_pairs(kept);
        }
        return Some(url.into());
    }
    let pairs = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<Vec<_>>();
    if pairs.iter().any(|(k, _)| credential_name(k)) {
        let kept = pairs
            .into_iter()
            .filter(|(k, _)| !credential_name(k))
            .collect::<Vec<_>>();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    if url.fragment().is_some_and(|f| {
        f.to_ascii_lowercase()
            .split('&')
            .any(|p| p.split_once('=').is_some_and(|(k, _)| credential_name(k)))
    }) {
        url.set_fragment(None);
    }
    Some(url.into())
}

/// Strip active content in the native boundary too. The browser extension is
/// not the security boundary: a malicious page or local authenticated client
/// can still send arbitrary markup. HTML is parsed as inert data, and the
/// result retains only relative snapshot resources plus ordinary HTTP links.
fn sanitized_html(html: &str) -> Result<Vec<u8>> {
    use html5ever::{parse_document, serialize, tendril::TendrilSink};
    use markup5ever_rcdom::{Handle, NodeData, RcDom, SerializableHandle};
    fn resource(s: &str) -> bool {
        s.starts_with("resources/") && safe_path(s).is_ok()
    }
    fn prune(node: &Handle) {
        node.children.borrow_mut().retain(|child| {
            let NodeData::Element { name, attrs, .. } = &child.data else {
                return true;
            };
            let tag = name.local.as_ref();
            if matches!(
                tag,
                "script"
                    | "iframe"
                    | "frame"
                    | "frameset"
                    | "object"
                    | "embed"
                    | "form"
                    | "input"
                    | "textarea"
                    | "button"
                    | "select"
                    | "base"
                    | "svg"
                    | "meta"
                    | "template"
                    | "portal"
                    | "applet"
                    | "noscript"
                    | "video"
                    | "audio"
                    | "source"
                    | "track"
                    | "style"
            ) {
                return false;
            }
            if tag == "meta"
                && attrs.borrow().iter().any(|a| {
                    matches!(a.name.local.as_ref(), "name" | "property")
                        && credential_name(a.value.as_ref())
                })
            {
                return false;
            }
            if tag == "link" {
                let a = attrs.borrow();
                if !a.iter().any(|a| {
                    a.name.local.as_ref() == "rel"
                        && a.value.as_ref().eq_ignore_ascii_case("stylesheet")
                }) || !a
                    .iter()
                    .any(|a| a.name.local.as_ref() == "href" && resource(a.value.as_ref()))
                {
                    return false;
                }
            }
            attrs.borrow_mut().retain_mut(|a| {
                let name = a.name.local.as_ref();
                let value = a.value.as_ref();
                if credential_name(name)
                    || name.starts_with("on")
                    || matches!(
                        name,
                        "srcdoc"
                            | "srcset"
                            | "sizes"
                            | "action"
                            | "formaction"
                            | "ping"
                            | "style"
                            | "autofocus"
                            | "download"
                            | "target"
                            | "integrity"
                            | "crossorigin"
                            | "http-equiv"
                    )
                {
                    return false;
                }
                if matches!(name, "src" | "poster" | "background") {
                    return resource(value);
                }
                if name == "href" {
                    if resource(value) {
                        return true;
                    }
                    if tag != "a" {
                        return false;
                    }
                    if value.starts_with('#') {
                        return !value
                            .trim_start_matches('#')
                            .split('&')
                            .any(|p| p.split_once('=').is_some_and(|(k, _)| credential_name(k)));
                    }
                    if let Some(public) = public_capture_url(value) {
                        a.value = public.into();
                        return true;
                    }
                    return false;
                }
                true
            });
            true
        });
    }
    let dom = parse_document(RcDom::default(), Default::default()).one(html);
    let mut pending = vec![(dom.document.clone(), 0usize)];
    let mut count = 0usize;
    while let Some((node, depth)) = pending.pop() {
        count += 1;
        if depth > 512 || count > 250_000 {
            // Release deep trees iteratively, avoiding recursive destruction of
            // hostile malformed markup when rejecting it.
            let mut drain = vec![dom.document.clone()];
            pending.clear();
            while let Some(n) = drain.pop() {
                drain.extend(n.children.borrow_mut().drain(..));
            }
            bail!("HTML snapshot exceeds structural size/depth limit");
        }
        prune(&node);
        pending.extend(
            node.children
                .borrow()
                .iter()
                .cloned()
                .map(|c| (c, depth + 1)),
        );
    }
    let mut bytes = Vec::new();
    serialize(
        &mut bytes,
        &SerializableHandle::from(dom.document),
        Default::default(),
    )
    .map_err(|e| anyhow!("snapshot HTML serialization: {e}"))?;
    Ok(bytes)
}

const CAPTURE_OPERATION_KEY: &str = "lit.capture.operation_id";
const CAPTURE_REQUEST_KEY: &str = "lit.capture.request_sha256";

fn valid_capture_operation(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 36
        && b[14] == b'4'
        && matches!(b[19], b'8' | b'9' | b'a' | b'b')
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_digit() || matches!(*c, b'a'..=b'f')
            }
        })
}
fn capture_digest(request: &CaptureRequest) -> Result<String> {
    struct DigestWriter(Sha256);
    impl std::io::Write for DigestWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut digest = DigestWriter(Sha256::new());
    serde_json::to_writer(&mut digest, request)?;
    Ok(hex::encode(digest.0.finalize()))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureOperationStatus {
    Unknown,
    Committed,
    Deleted,
    Conflict,
}
fn operation_path_exists(root: &Path, id: &str) -> Result<bool> {
    ensure!(
        valid_capture_operation(id),
        "invalid capture operation UUID"
    );
    match fs::symlink_metadata(root.join("units").join(id)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn capture_manifest_status(m: &litshop_core::UnitManifest, id: &str) -> CaptureOperationStatus {
    if m.metadata
        .extra
        .get(CAPTURE_OPERATION_KEY)
        .map(String::as_str)
        != Some(id)
        || !m
            .metadata
            .extra
            .get(CAPTURE_REQUEST_KEY)
            .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        CaptureOperationStatus::Conflict
    } else if m.deleted {
        CaptureOperationStatus::Deleted
    } else {
        CaptureOperationStatus::Committed
    }
}
/// Inspect finalized capture authority only. An existing damaged or unreadable
/// unit returns an error, never an unknown result that would authorize replay.
pub fn capture_operation_status(root: &Path, id: &str) -> Result<CaptureOperationStatus> {
    if !operation_path_exists(root, id)? {
        return Ok(CaptureOperationStatus::Unknown);
    }
    let reader = litshop_core::LibraryReader::open(root)?;
    let manifest = reader.load(id)?;
    Ok(capture_manifest_status(&manifest, id))
}
fn new_capture_unit(
    library: &mut Library,
    title: &str,
    metadata: Metadata,
    operation_id: Option<&str>,
) -> Result<String> {
    match operation_id {
        Some(id) => library.create_with_metadata_and_id(title, metadata, id),
        None => library.create_with_metadata(title, metadata),
    }
}

/// Complete native unit staging: no partially imported HTML snapshot or title
/// is committed when a resource fails validation or copying.
pub fn capture(library: &mut Library, request: CaptureRequest) -> Result<String> {
    capture_with_collection(library, request, None)
}

fn capture_with_collection(library: &mut Library, request: CaptureRequest, collection: Option<&provider_handoff::CaptureCollectionTarget>) -> Result<String> {
    ensure!(
        request.api_version == API_VERSION,
        "unsupported connector API version"
    );
    if let Some(target)=collection { target.verify_expected_article(&request)?; }
    ensure!(
        request.title.len() <= 16384,
        "capture title missing or oversized"
    );
    let mut manual_provider=false;
    if let Some(url) = &request.url {
        let u = Url::parse(url)?;
        manual_provider=manual_provider_host(&u);
        ensure!(!manual_provider || (u.scheme()=="https" && u.port().is_none()),
            "provider capture requires ordinary HTTPS article URL");
        ensure!(
            matches!(u.scheme(), "http" | "https")
                && u.username().is_empty()
                && u.password().is_none(),
            "capture URL scheme or credentials denied"
        );
    }
    ensure!(
        request.resources.len() <= MAX_RESOURCES,
        "too many captured resources"
    );
    ensure!(
        request.html.as_ref().map_or(0, String::len) <= MAX_HTML,
        "captured HTML exceeds 16 MiB limit"
    );
    ensure!(
        request.selection.as_ref().map_or(0, String::len) <= 1024 * 1024,
        "selected text too large"
    );
    ensure!(
        request.html.is_some() || request.resources.is_empty(),
        "resources require HTML snapshot"
    );
    let operation_id = request.operation_id.clone();
    let request_sha = operation_id
        .as_deref()
        .map(|id| -> Result<String> {
            ensure!(
                valid_capture_operation(id),
                "invalid capture operation UUID"
            );
            capture_digest(&request)
        })
        .transpose()?;
    if let (Some(id), Some(digest)) = (operation_id.as_deref(), request_sha.as_deref()) {
        if operation_path_exists(library.root(), id)? {
            let manifest = library.load(id)?;
            ensure!(capture_manifest_status(&manifest,id)==CaptureOperationStatus::Committed,
                "capture operation identity is deleted, conflicting or unavailable; existing unit preserved");
            ensure!(
                manifest
                    .metadata
                    .extra
                    .get(CAPTURE_REQUEST_KEY)
                    .map(String::as_str)
                    == Some(digest),
                "capture operation payload differs from committed request; existing unit preserved"
            );
            library.verify_unit(id)?;
            return Ok(id.to_owned());
        }
    }
    // Provider capture never accepts authenticated page
    // markup in older clients. Fail rather than partially admitting a
    // request with account/challenge UI or private form state.
    if manual_provider{
        ensure!(request.html.is_none()&&request.selection.is_none()&&request.resources.is_empty(),
            "update the browser connector; provider capture accepts bibliographic metadata and owner-selected PDF only");
        ensure!(request.pdf.is_none() || request.metadata.get("provider_pdf_source").and_then(Value::as_str)==Some("owner_selected_file"),
            "provider PDF must be explicitly selected from an ordinary downloaded file; update connector");
    }
    // This is an owner-selection assertion from the reviewed connector UI,
    // not evidence that native code fetched or authenticated a publisher.
    let owner_local_pdf = request.metadata.get("pdf_capture_source").is_some();
    if owner_local_pdf {
        ensure!(!manual_provider
            && request.metadata.get("pdf_capture_source").and_then(Value::as_str)==Some("owner_selected_file")
            && !request.title.trim().is_empty()
            && request.metadata.get("title").and_then(Value::as_str)==Some(request.title.as_str())
            && request.url.as_deref().is_some_and(|url| Url::parse(url).is_ok_and(|u|matches!(u.scheme(),"http"|"https") && !u.path().to_ascii_lowercase().ends_with(".pdf")))
            && request.pdf.is_some() && request.html.is_none() && request.selection.is_none() && request.resources.is_empty(),
            "owner-selected PDF requires an ordinary article metadata-only capture and exact PDF bytes");
        let reviewed=request.url.as_deref().and_then(public_capture_url).context("owner-selected PDF requires reviewed article URL")?;
        for field in ["URL","url"] {
            if let Some(value)=request.metadata.get(field) {
                ensure!(value.as_str().and_then(public_capture_url).as_deref()==Some(reviewed.as_str()),
                    "owner-selected PDF article URL differs from reviewed bibliographic URL");
            }
        }
    }
    let pdf_bytes=request.pdf.as_ref().map(decode_captured_pdf).transpose()?;
    let pdf_size=pdf_bytes.as_ref().map_or(0,Vec::len);
    ensure!(pdf_size + request.html.as_ref().map_or(0,String::len) <= MAX_TOTAL, "capture input exceeds 64 MiB");
    let mut metadata = if let Some(html) = request.html.as_deref() {
        html::extract_html_metadata(html, request.url.as_deref())?.metadata
    } else {
        json!({})
    };
    // Explicitly supplied nonempty capture fields override inferred fields.
    // The source bibliographic metadata remains retained for diagnostic review.
    if let Some(explicit) = request.metadata.as_object() {
        for (k, v) in explicit {
            // These access locators belong only to the browser fetch; even a
            // direct authenticated capture request must not persist them as CSL.
            if matches!(k.to_ascii_lowercase().as_str(), "citation_pdf_url" | "citation_fulltext_pdf_url" | "pdf_capture_source" | "lit_pdf_capture_source_v1") {continue;}
            if (manual_provider||owner_local_pdf)&&!matches!(k.as_str(),
                "title"|"URL"|"type"|"author"|"DOI"|"ISBN"|"ISSN"|"PMID"|"arXiv"|"volume"|"issue"|"container-title"|"publisher"|"abstract"|"keyword"|"language"|"page"|"date"|"issued"){continue;}
            if !v.is_null()
                && v.as_str().is_none_or(|s| !s.trim().is_empty())
                && v.as_array().is_none_or(|a| !a.is_empty())
            {
                metadata[k] = v.clone();
            }
        }
        // A browser supplies the complete raw bibliographic date, not a
        // guessed numeric prefix. The same native parser handles captures
        // with and without an offline snapshot. Explicit structured CSL
        // issued values supplied by a caller remain authoritative.
        if explicit.get("issued").is_none_or(Value::is_null) {
            if let Some(date) = explicit
                .get("date")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                metadata["issued"] = scholarly_date::scholarly_date(date);
            }
        }
    }
    if !request.title.trim().is_empty() {
        metadata["title"] = json!(request.title);
    }
    if metadata.get("type").is_none() {
        metadata["type"] = json!("webpage");
    }
    let raw_url = if manual_provider||owner_local_pdf{request.url.as_deref()}else{
        metadata.get("URL").and_then(Value::as_str).or(request.url.as_deref())
    };
    let public = if manual_provider {
        raw_url.and_then(reviewed_provider_url)
    } else {
        raw_url.and_then(public_capture_url).or_else(|| request.url.as_deref().and_then(public_capture_url))
    };
    if let Some(obj) = metadata.as_object_mut() {
        if let Some(raw)=obj.get_mut("source-bibliographic-meta").and_then(Value::as_object_mut) {
            raw.retain(|k,_| !matches!(k.to_ascii_lowercase().as_str(), "citation_pdf_url" | "citation_fulltext_pdf_url"));
        }
        obj.remove("URL");
        obj.remove("url");
        if let Some(url) = public {
            obj.insert("URL".into(), json!(url));
        }
    }
    let mut record = csl_record(&metadata)?;
    if owner_local_pdf {
        record.metadata.extra.insert("lit_pdf_capture_source_v1".into(),"owner_selected_file_assertion".into());
    }
    if manual_provider {
        // Provider name and source identity derive from the sanitized URL,
        // not arbitrary metadata supplied by the requesting page.
        let source = Url::parse(request.url.as_deref().context("provider source required")?)?;
        let host = source.host_str().unwrap_or("").trim_end_matches('.');
        let provider = if host == "cnki.net" || host.ends_with(".cnki.net") { "CNKI" } else { "IEEE" };
        record.metadata.extra.insert("lit_provider_source".into(), provider.into());
        if let Some(identity) = record.metadata.url.as_deref().and_then(provider_identity) {
            record.metadata.extra.insert("lit_provider_identity".into(), identity);
        }
        if let Some(evidence) = request.metadata.get("provider_evidence").and_then(Value::as_str)
            .filter(|v| matches!(*v, "citation"|"dublin-core"|"json-ld"|"citation+json-ld"|"dublin-core+json-ld")) {
            record.metadata.extra.insert("lit_provider_metadata_evidence".into(), evidence.into());
        }
        if pdf_bytes.is_some() && request.metadata.get("provider_pdf_source").and_then(Value::as_str)==Some("owner_selected_file") {
            // User assertion: no claim that native code verified the original
            // publisher download; exact PDF bytes/hash are verified above.
            record.metadata.extra.insert("lit_provider_pdf_source".into(), "owner_selected_file".into());
        }
        provider_capture_duplicate_check(library, &record.metadata)?;
    }
    if let Some(collection)=collection {
        collection.assign_initial_metadata(library,&mut record.metadata)?;
    }
    if let (Some(id), Some(digest)) = (operation_id.as_ref(), request_sha.as_ref()) {
        record
            .metadata
            .extra
            .insert(CAPTURE_OPERATION_KEY.into(), id.clone());
        record
            .metadata
            .extra
            .insert(CAPTURE_REQUEST_KEY.into(), digest.clone());
    }
    if request.html.is_none() && pdf_bytes.is_none()
        && request
            .selection
            .as_ref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return new_capture_unit(
            library,
            &record.title,
            record.metadata,
            operation_id.as_deref(),
        );
    }
    let stage = tempfile::tempdir()?;
    let mut work = Library::open(stage.path().join("work"))?;
    let id = new_capture_unit(
        &mut work,
        &record.title,
        record.metadata,
        operation_id.as_deref(),
    )?;
    if let Some(html) = request.html {
        let dir = stage.path().join("snapshot");
        fs::create_dir(&dir)?;
        // Original snapshot data is inert; the viewer must sandbox/untrust HTML. A
        // restrictive CSP also prevents network or script when opened externally.
        let prefix="<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'none'; object-src 'none'; connect-src 'none'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; media-src 'self' data:; form-action 'none'; base-uri 'none'; frame-ancestors 'none'\">\n";
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.extend_from_slice(&sanitized_html(&html)?);
        write_new(&dir.join("index.html"), &bytes)?;
        let mut seen = BTreeSet::from(["index.html".to_string()]);
        let mut total = pdf_size + bytes.len();
        let mut received_total = pdf_size + html.len().max(bytes.len());
        ensure!(total <= MAX_TOTAL && received_total <= MAX_TOTAL, "capture exceeds 64 MiB");
        let declared: snapshot_css::Resources = request
            .resources
            .iter()
            .map(|r| {
                (
                    r.path.clone(),
                    r.mime
                        .split(';')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .eq_ignore_ascii_case("text/css"),
                )
            })
            .collect();
        let mut css_omissions = 0usize;
        for r in request.resources {
            let rel = safe_path(&r.path)?;
            ensure!(
                r.path.starts_with("resources/"),
                "resource outside snapshot resource directory"
            );
            ensure!(
                seen.insert(r.path.to_ascii_lowercase()),
                "duplicate resource path"
            );
            // Active HTML, JavaScript, SVG and executable resources are not accepted.
            let mime = r.mime.to_ascii_lowercase();
            let mime = mime.split(';').next().unwrap_or("").trim();
            let ext = rel
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let compatible = match mime {
                "image/png" => ext == "png",
                "image/jpeg" => matches!(ext.as_str(), "jpg" | "jpeg"),
                "image/webp" => ext == "webp",
                "image/gif" => ext == "gif",
                "image/avif" => ext == "avif",
                "image/x-icon" | "image/vnd.microsoft.icon" => ext == "ico",
                "font/woff" => ext == "woff",
                "font/woff2" => ext == "woff2",
                "font/ttf" => ext == "ttf",
                "text/css" => ext == "css",
                "audio/mpeg" => ext == "mp3",
                "audio/wav" | "audio/x-wav" => ext == "wav",
                "audio/ogg" => matches!(ext.as_str(), "ogg" | "oga"),
                "video/mp4" => ext == "mp4",
                "video/webm" => ext == "webm",
                _ => false,
            };
            ensure!(
                compatible,
                "unsupported or mismatched resource MIME/extension {mime}/{ext}"
            );
            ensure!(
                r.data_base64.len() <= 4 * (MAX_RESOURCE / 3 + 1),
                "encoded resource too large"
            );
            let mut decoded = base64::engine::general_purpose::STANDARD
                .decode(r.data_base64)
                .context("resource base64")?;
            ensure!(decoded.len() <= MAX_RESOURCE, "resource exceeds 16 MiB");
            received_total = received_total
                .checked_add(decoded.len())
                .ok_or_else(|| anyhow!("capture input size overflow"))?;
            ensure!(received_total <= MAX_TOTAL, "capture input exceeds 64 MiB");
            if mime == "text/css" {
                let (sanitized, omitted) = snapshot_css::sanitize(&decoded, &r.path, &declared);
                decoded = sanitized;
                css_omissions = css_omissions.saturating_add(omitted);
            }
            total = total
                .checked_add(decoded.len())
                .ok_or_else(|| anyhow!("capture size overflow"))?;
            ensure!(total <= MAX_TOTAL, "capture exceeds 64 MiB");
            write_new(&dir.join(rel), &decoded)?;
        }
        work.add_snapshot(&id, &dir)?;
        if css_omissions > 0 {
            let mut md = work.load(&id)?.metadata;
            md.extra
                .insert("snapshot_css_omissions".into(), css_omissions.to_string());
            work.set_metadata(&id, md)?;
        }
    }
    if let Some(pdf) = pdf_bytes {
        // A fixed safe filename cannot be influenced by HTTP headers or URL.
        // Preserve exact original bytes as a separate native attachment, not
        // an HTML resource, no PDF rewriting or annotation embedding.
        let path=stage.path().join("fulltext.pdf");
        write_new(&path,&pdf)?;
        work.add_attachment(&id,&path)?;
    }
    if let Some(selection) = request.selection.filter(|s| !s.trim().is_empty()) {
        work.add_note(&id, &selection)?;
    }
    library.recover_unit(&work.unit_path(&id)?)
}
fn validate_notes(notes: &[String]) -> Result<()> {
    ensure!(
        notes.len() <= 1000 && notes.iter().all(|s| s.len() <= 1024 * 1024),
        "bibliography notes exceed per-record limit"
    );
    ensure!(
        notes.iter().map(String::len).sum::<usize>() <= 16 * 1024 * 1024,
        "bibliography note bytes exceed record limit"
    );
    Ok(())
}
fn flush_metadata_records(
    library: &mut Library,
    pending: &mut Vec<litshop_core::MetadataBatchRecord>,
    start: usize,
    source_sha: Option<&str>,
    result: &mut Vec<String>,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let op = litshop_core::new_metadata_batch_operation_id();
    let count = pending.len();
    let r = if let Some(source_sha) = source_sha {
        library.ingest_metadata_batch_with_origin(
            &op,
            pending,
            &litshop_core::MetadataBatchOrigin {
                source_sha256: source_sha.into(),
                start_ordinal: start,
            },
        )
    } else {
        library.ingest_metadata_batch(&op, pending)
    };
    let r=r.with_context(||format!("metadata batch operation {op}, start {start}, count {count}; inspect and retry only exact original input"))?;
    result.extend(r.entries.into_iter().map(|e| e.unit_id));
    pending.clear();
    Ok(())
}
fn apply_records(library: &mut Library, records: Vec<Record>) -> Result<Vec<String>> {
    apply_records_with_origin(library, records, None)
}
fn apply_records_with_origin(
    library: &mut Library,
    records: Vec<Record>,
    source_sha: Option<&str>,
) -> Result<Vec<String>> {
    // Parse/validate every record before touching the target; metadata-only
    // imports retain the single-commit fast path. Stage any rich record before
    // publication so child notes are not silently lost on partial commits.
    for record in &records {
        validate_notes(&record.notes)?;
    }
    let has_rdf = records
        .iter()
        .any(|r| r.metadata.extra.contains_key("rdf_source_key"));
    let mut result = Vec::with_capacity(records.len());
    let mut pending = Vec::new();
    let mut pending_bytes = 0usize;
    let mut start = 0usize;
    for (ordinal, record) in records.into_iter().enumerate() {
        // RDF includes a second reviewed relationship-resolution pass.
        // Keep its old per-record path; no claim of partial idempotent
        // replay of rich or cross-record link migration.
        if record.notes.is_empty() && !has_rdf {
            let rec = litshop_core::MetadataBatchRecord {
                title: record.title,
                metadata: record.metadata,
            };
            let bytes = rec.encoded_len()?;
            if pending.len() >= litshop_core::METADATA_BATCH_MAX_ITEMS
                || pending_bytes.saturating_add(bytes) > litshop_core::METADATA_BATCH_MAX_BYTES
            {
                flush_metadata_records(library, &mut pending, start, source_sha, &mut result)?;
                pending_bytes = 0;
            }
            if bytes > litshop_core::METADATA_BATCH_MAX_BYTES {
                result.push(library.create_with_metadata(&rec.title, rec.metadata)?);
            } else {
                if pending.is_empty() {
                    start = ordinal;
                }
                pending_bytes += bytes;
                pending.push(rec);
            }
            continue;
        }
        flush_metadata_records(library, &mut pending, start, source_sha, &mut result)?;
        pending_bytes = 0;
        if record.notes.is_empty() {
            result.push(library.create_with_metadata(&record.title, record.metadata)?);
        } else {
            let temp = tempfile::tempdir()?;
            let mut staging = Library::open(temp.path())?;
            let id = staging.create_with_metadata(&record.title, record.metadata)?;
            for note in record.notes {
                if !note.trim().is_empty() {
                    staging.add_note(&id, &note)?;
                }
            }
            // Keep imported knowledge-note source keys mapped to the actual
            // native note IDs, while annotation-only items remain diagnostics.
            let mut manifest = staging.load(&id)?;
            if let Some(raw) = manifest.metadata.extra.get("citavi_knowledge_items") {
                if let Ok(mut rows) = serde_json::from_str::<Vec<Value>>(raw) {
                    for row in &mut rows {
                        if let Some(note) = row["note_index"]
                            .as_u64()
                            .and_then(|i| manifest.notes.get(i as usize))
                        {
                            row["native_note_id"] = json!(note.id);
                        }
                    }
                    manifest.metadata.extra.insert(
                        "citavi_knowledge_items".into(),
                        serde_json::to_string(&rows)?,
                    );
                    staging.set_metadata(&id, manifest.metadata)?;
                }
            }
            staging.verify_unit(&id)?;
            library.recover_unit(&staging.unit_path(&id)?)?;
            result.push(id);
        }
    }
    flush_metadata_records(library, &mut pending, start, source_sha, &mut result)?;
    if has_rdf {
        resolve_rdf_links(library, &result)?;
    }
    Ok(result)
}

fn resolve_rdf_links(library: &mut Library, ids: &[String]) -> Result<()> {
    let mut targets = BTreeMap::<String, Vec<(String, Option<String>)>>::new();
    let mut manifests = Vec::new();
    for id in ids {
        let manifest = library.load(id)?;
        if let Some(key) = manifest.metadata.extra.get("rdf_source_key") {
            targets
                .entry(key.clone())
                .or_default()
                .push((id.clone(), None));
            if let Some(raw) = manifest.metadata.extra.get("rdf_note_keys") {
                if let Ok(keys) = serde_json::from_str::<Vec<String>>(raw) {
                    for (key, note) in keys.into_iter().zip(&manifest.notes) {
                        targets
                            .entry(key)
                            .or_default()
                            .push((id.clone(), Some(note.id.clone())));
                    }
                }
            }
            manifests.push(manifest);
        }
    }
    for mut m in manifests {
        let Some(raw) = m.metadata.extra.get("rdf_relations") else {
            continue;
        };
        let mut links = serde_json::from_str::<Vec<Value>>(raw)?;
        for link in &mut links {
            if let Some(matches) = link["target"].as_str().and_then(|s| targets.get(s)) {
                if matches.len() == 1 {
                    link["native_unit_id"] = json!(matches[0].0);
                    if let Some(note) = &matches[0].1 {
                        link["native_note_id"] = json!(note);
                    }
                    link["unresolved"] = json!(false);
                } else {
                    link["unresolved"] = json!(true);
                }
            } else {
                link["unresolved"] = json!(true);
            }
            if let Some(matches) = link["from_note"].as_str().and_then(|s| targets.get(s)) {
                if matches.len() == 1 {
                    if let Some(note) = &matches[0].1 {
                        link["native_from_note_id"] = json!(note);
                    }
                }
            }
        }
        m.metadata
            .extra
            .insert("rdf_relations".into(), serde_json::to_string(&links)?);
        library.set_metadata(&m.id, m.metadata)?;
    }
    Ok(())
}
pub fn import_records(library: &mut Library, records: Vec<Record>) -> Result<Vec<String>> {
    apply_records(library, records)
}
/// Import CSL JSON arrays/single objects, RIS, or BibTeX/BibLaTeX.
pub fn import_bibliography(library: &mut Library, path: &Path) -> Result<Vec<String>> {
    let (records, sha) = read_bibliography_records(path)?;
    apply_records_with_origin(library, records, Some(&sha))
}
fn read_bibliography_records(path: &Path) -> Result<(Vec<Record>, String)> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BIB + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BIB, "bibliography exceeds 64 MiB");
    let sha = hex::encode(Sha256::digest(&bytes));
    let text = String::from_utf8(bytes)?;
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    Ok((parse_bibliography(&text, &extension)?, sha))
}
/// Retry only a previously bound metadata-only bibliography slice. Starting
/// ordinal is zero-based in the original parsed record sequence.
pub fn retry_bibliography_metadata_batch(
    library: &mut Library,
    path: &Path,
    operation_id: &str,
    start: usize,
    count: usize,
) -> Result<Vec<String>> {
    ensure!(
        (1..=litshop_core::METADATA_BATCH_MAX_ITEMS).contains(&count),
        "invalid metadata retry count"
    );
    let (records, sha) = read_bibliography_records(path)?;
    let status = library.inspect_metadata_batch(operation_id)?;
    let origin = litshop_core::MetadataBatchOrigin {
        source_sha256: sha,
        start_ordinal: start,
    };
    ensure!(
        status.receipt.origin.as_ref() == Some(&origin) && status.receipt.entries.len() == count,
        "metadata retry original source or slice differs"
    );
    ensure!(
        !records
            .iter()
            .any(|r| r.metadata.extra.contains_key("rdf_source_key")),
        "RDF relationship import is not a metadata retry"
    );
    let end = start
        .checked_add(count)
        .context("metadata retry range overflow")?;
    ensure!(
        end <= records.len(),
        "metadata retry range outside original source"
    );
    let batch = records
        .into_iter()
        .skip(start)
        .take(count)
        .map(|r| {
            ensure!(
                r.notes.is_empty(),
                "rich bibliography cannot be metadata retry"
            );
            Ok(litshop_core::MetadataBatchRecord {
                title: r.title,
                metadata: r.metadata,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let receipt = library.ingest_metadata_batch_with_origin(operation_id, &batch, &origin)?;
    Ok(receipt.entries.into_iter().map(|e| e.unit_id).collect())
}

pub fn parse_bibliography(text: &str, format: &str) -> Result<Vec<Record>> {
    let records = match format.to_ascii_lowercase().as_str() {
        "json" | "csl" | "csl-json" => {
            let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            match v {
                Value::Array(items) => items.iter().map(csl_record).collect::<Result<Vec<_>>>()?,
                item => vec![csl_record(&item)?],
            }
        }
        "ris" => parse_ris(text)?,
        "bib" | "bibtex" | "biblatex" => parse_bibtex(text)?,
        "enw" | "endnote" | "refer" => endnote::parse_tagged(text)?,
        "mods" | "mods-xml" => mods::parse_xml(text)?,
        "rdf" => other_xml::parse_rdf(text)?,
        "ctv6" | "citavi" => other_xml::parse_citavi(text)?,
        "xml" => match mods::xml_root(text)?.as_str() {
            "mods" | "modsCollection" => mods::parse_xml(text)?,
            "RDF" => other_xml::parse_rdf(text)?,
            "CitaviExchangeData" => other_xml::parse_citavi(text)?,
            _ => endnote::parse_xml(text)?,
        },
        "endnote-xml" => endnote::parse_xml(text)?,
        _ => bail!(
            "unsupported bibliography extension; use .json, .ris, .bib, .enw, or EndNote/MODS .xml"
        ),
    };
    ensure!(!records.is_empty(), "no records found");
    ensure!(records.len() <= 100_000, "too many records");
    Ok(records)
}
mod endnote;
mod mods;
mod other_xml;
fn author_csl(s: &str) -> Value {
    if let Some((family, rest)) = s.split_once(',') {
        if let Some((suffix, given)) = rest.split_once(',') {
            // RIS/BibIX tagged names support a three-part family, suffix,
            // given spelling. Corporate names have explicit literal markers.
            json!({"family":family.trim(),"suffix":suffix.trim(),"given":given.trim()})
        } else {
            json!({"family":family.trim(),"given":rest.trim()})
        }
    } else {
        json!({"literal":s.trim()})
    }
}
fn ris_author_csl(s: &str) -> Value {
    let clean = s.trim();
    if let Some(name) = clean.strip_suffix(',') {
        json!({"literal":name.trim()})
    } else {
        author_csl(clean)
    }
}
fn csl_type_ris(s: &str) -> &str {
    match s {
        "JOUR" | "JFULL" => "article-journal",
        "BOOK" => "book",
        "CHAP" => "chapter",
        "THES" => "thesis",
        "CONF" | "CPAPER" => "paper-conference",
        "RPRT" => "report",
        "ELEC" | "WEB" => "webpage",
        "MGZN" => "article-magazine",
        "NEWS" => "article-newspaper",
        "VIDEO" | "ADVS" | "MPCT" => "motion_picture",
        "PAT" => "patent",
        "DATA" => "dataset",
        "COMP" => "software",
        "MAP" => "map",
        "SOUND" | "MUSIC" => "song",
        "MANSCPT" | "UNPB" => "manuscript",
        "DICT" => "entry-dictionary",
        "ENCYC" => "entry-encyclopedia",
        "CASE" => "legal_case",
        "STAT" | "BILL" => "legislation",
        "ICOMM" | "PCOMM" => "personal_communication",
        _ => "document",
    }
}
fn parse_ris(text: &str) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    let mut current = Vec::<(String, String)>::new();
    let mut active = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end_matches('\r');
        if line.len() >= 5
            && line.is_char_boundary(2)
            && line.is_char_boundary(5)
            && line.as_bytes()[2..5] == *b"  -"
        {
            let tag = &line[..2];
            let value = line[5..].trim().to_owned();
            if tag == "TY" {
                ensure!(!active, "RIS record missing ER tag");
                active = true;
                current.clear();
            }
            if tag == "ER" {
                ensure!(active, "RIS ER without TY");
                records.push(ris_record(&current)?);
                current.clear();
                active = false;
            } else {
                ensure!(active, "RIS field before TY");
                current.push((tag.to_owned(), value));
            }
        } else if line.trim().is_empty() {
            continue;
        } else if let Some((_, last)) = current.last_mut() {
            last.push('\n');
            last.push_str(line.trim());
        } else {
            bail!("invalid RIS line")
        }
    }
    // Many real exports use `ER  -` without trailing space.
    ensure!(!active, "RIS record not terminated by ER");
    Ok(records)
}
// Accept the historical trailing RIS calendar separators only when the
// remaining date forms a valid single calendar endpoint.
fn ris_calendar_spelling(s: &str) -> String {
    let raw = s.trim();
    let trimmed = raw.trim_end_matches('/');
    let standard_trailing = raw != trimmed
        && ((trimmed.contains('/') && scholarly_date::scholarly_date(trimmed)
            .get("date-parts").and_then(Value::as_array).is_some_and(|v| v.len() == 1))
            || (trimmed.len() == 4 && raw.len() >= 6 && trimmed.bytes().all(|b| b.is_ascii_digit())));
    if standard_trailing { trimmed.to_owned() } else { s.to_owned() }
}
fn ris_record(fields: &[(String, String)]) -> Result<Record> {
    let first = |keys: &[&str]| {
        keys.iter().find_map(|key| {
            fields
                .iter()
                .find(|(k, v)| k == key && !v.trim().is_empty())
                .map(|(_, v)| v.clone())
        })
    };
    let ty = first(&["TY"]).unwrap_or_default();
    let title = first(&["TI", "T1", "CT"]).ok_or_else(|| anyhow!("RIS record missing title"))?;
    let mut v = json!({"title":title,"type":csl_type_ris(&ty),"author":fields.iter().filter(|(k,_)|matches!(k.as_str(),"AU"|"A1")).map(|(_,v)|ris_author_csl(v)).collect::<Vec<_>>()});
    for (keys, to) in [
        (vec!["DO"], "DOI"),
        (vec!["UR"], "URL"),
        (vec!["JO", "JF", "T2"], "container-title"),
        (vec!["VL"], "volume"),
        (vec!["IS"], "issue"),
        (vec!["CY"], "publisher-place"),
        (vec!["LA"], "language"),
        (vec!["PB"], "publisher"),
        (vec!["AB", "N2"], "abstract"),
        (vec!["J2", "JA"], "container-title-short"),
        (vec!["ET"], "edition"),
        (vec!["T3"], "collection-title"),
        (vec!["M3"], "genre"),
    ] {
        if let Some(s) = first(&keys) {
            v[to] = json!(s);
        }
    }
    // DA is an ordinary RIS date field; use the full value for ranges,
    // qualifiers and literals rather than replacing every slash with '-'.
    // Historical PY/Y1 exact calendar dates may use a final separator.
    if let Some(s) = first(&["DA"]) {
        v["date"] = json!(s);
    } else if let Some(s) = first(&["PY", "Y1"]) {
        v["date"] = json!(ris_calendar_spelling(&s));
    }
    // RIS Y2 is the commonly used access/retrieval date. Do not confuse
    // it with publication date, even when publication date is missing.
    if let Some(s) = first(&["Y2"]) {
        v["accessed"] = scholarly_date::scholarly_date(&ris_calendar_spelling(&s));
    }
    for (_, sn) in fields.iter().filter(|(k, _)| k == "SN") {
        if let Some(isbn) = normalize_isbn(sn) {
            v["ISBN"] = json!(isbn);
        } else if sn.trim().len() == 9 && sn.as_bytes().get(4) == Some(&b'-') {
            v["ISSN"] = json!(sn);
        } else {
            v["ISBN"] = json!(sn);
        }
    }
    for (role, tags) in [("editor", ["ED", "A2"]), ("translator", ["A4", "A4"])] {
        let people = fields
            .iter()
            .filter(|(k, _)| tags.contains(&k.as_str()))
            .map(|(_, s)| ris_author_csl(s))
            .collect::<Vec<_>>();
        if !people.is_empty() {
            v[role] = json!(people);
        }
    }
    if let Some(sp) = first(&["SP"]) {
        v["page"] = json!(if let Some(ep) = first(&["EP"]) {
            format!("{sp}-{ep}")
        } else {
            sp
        });
    }
    v["keyword"] = json!(fields
        .iter()
        .filter(|(k, _)| k == "KW")
        .map(|(_, v)| v.as_str())
        .collect::<Vec<_>>()
        .join(";"));
    let mut r = csl_record(&v)?;
    r.notes = fields
        .iter()
        .filter(|(k, _)| k == "N1")
        .map(|(_, v)| v.clone())
        .filter(|v| !v.trim().is_empty())
        .collect();
    validate_notes(&r.notes)?;
    r.metadata
        .extra
        .insert("ris_fields".into(), serde_json::to_string(fields)?);
    Ok(r)
}
fn bib_literal_groups(entry: &biblatex::Entry, fields: &[&str]) -> BTreeSet<String> {
    fields
        .iter()
        .filter_map(|f| entry.fields.get(*f))
        .flatten()
        .filter_map(|chunk| match &chunk.v {
            biblatex::Chunk::Verbatim(s) => Some(s.trim().to_owned()),
            _ => None,
        })
        .collect()
}
fn bib_person_csl(p: biblatex::Person, literal: &BTreeSet<String>) -> Value {
    if p.given_name.is_empty()
        && p.prefix.is_empty()
        && p.suffix.is_empty()
        && literal.contains(&p.name)
    {
        return json!({"literal":p.name});
    }
    let mut value = json!({"family":p.name,"given":p.given_name});
    if !p.prefix.is_empty() {
        value["non-dropping-particle"] = json!(p.prefix);
    }
    if !p.suffix.is_empty() {
        value["suffix"] = json!(p.suffix);
    }
    value
}
fn parse_bibtex(text: &str) -> Result<Vec<Record>> {
    use biblatex::ChunksExt;
    let bibliography =
        biblatex::Bibliography::parse(text).map_err(|e| anyhow!("BibTeX parse: {e}"))?;
    let mut out = Vec::new();
    for entry in bibliography.iter() {
        let title = entry
            .title()
            .map_err(|_| anyhow!("BibTeX entry {} missing title", entry.key))?
            .format_verbatim();
        let typ = format!("{:?}", entry.entry_type).to_ascii_lowercase();
        let typ = match typ.as_str() {
            "article" => "article-journal",
            "book" | "mvbook" | "collection" => "book",
            "inbook" | "incollection" => "chapter",
            "inproceedings" => "paper-conference",
            "thesis" | "mastersthesis" | "phdthesis" => "thesis",
            "report" | "techreport" => "report",
            "online" | "electronic" => "webpage",
            "patent" => "patent",
            "dataset" => "dataset",
            "software" => "software",
            "unpublished" => "manuscript",
            "audio" | "music" => "song",
            "movie" | "video" => "motion_picture",
            "jurisdiction" => "legal_case",
            "legislation" => "legislation",
            _ => "document",
        };
        let literal_authors = bib_literal_groups(entry, &["author"]);
        let authors = entry
            .author()
            .unwrap_or_default()
            .into_iter()
            .map(|p| bib_person_csl(p, &literal_authors))
            .collect::<Vec<_>>();
        let mut v = json!({"title":title,"type":typ,"author":authors,"citation-key":entry.key});
        if let Ok(groups) = entry.editors() {
            let literal_editors =
                bib_literal_groups(entry, &["editor", "editora", "editorb", "editorc"]);
            let people = groups
                .into_iter()
                .flat_map(|(people, _)| people)
                .map(|p| bib_person_csl(p, &literal_editors))
                .collect::<Vec<_>>();
            if !people.is_empty() {
                v["editor"] = json!(people);
            }
        }
        if let Ok(people) = entry.translator() {
            if !people.is_empty() {
                let literal_translators = bib_literal_groups(entry, &["translator"]);
                v["translator"] = json!(people
                    .into_iter()
                    .map(|p| bib_person_csl(p, &literal_translators))
                    .collect::<Vec<_>>());
            }
        }
        for (keys, dest) in [
            (vec!["doi"], "DOI"),
            (vec!["url"], "URL"),
            (
                vec!["journaltitle", "journal", "booktitle"],
                "container-title",
            ),
            (vec!["date", "year"], "date"),
            (vec!["volume"], "volume"),
            (vec!["number"], "issue"),
            (vec!["pages"], "page"),
            (vec!["isbn"], "ISBN"),
            (vec!["issn"], "ISSN"),
            (vec!["location", "address"], "publisher-place"),
            (vec!["langid", "language"], "language"),
            (vec!["publisher", "institution", "school"], "publisher"),
            (vec!["shortjournal"], "container-title-short"),
            (vec!["shorttitle"], "title-short"),
            (vec!["series"], "collection-title"),
            (vec!["edition"], "edition"),
            (vec!["pagetotal"], "number-of-pages"),
            (vec!["version"], "version"),
            (vec!["type"], "genre"),
            (vec!["abstract"], "abstract"),
            (vec!["keywords"], "keyword"),
        ] {
            if let Some(s) = keys.iter().find_map(|k| entry.fields.get(*k)) {
                v[dest] = json!(s.format_verbatim());
            }
        }
        if let Some(s) = entry.fields.get("urldate") {
            v["accessed"] = scholarly_date::scholarly_date(&s.format_verbatim());
        }
        let mut record = csl_record(&v)?;
        if let Some(note) = entry.fields.get("note") {
            record.notes.push(note.format_verbatim());
        }
        if let Some(note) = entry.fields.get("annotation") {
            record.notes.push(note.format_verbatim());
        }
        validate_notes(&record.notes)?;
        record
            .metadata
            .extra
            .insert("bibtex_entry".into(), entry.to_biblatex_string());
        out.push(record);
    }
    Ok(out)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierKind {
    Doi,
    Isbn,
    Pmid,
    Arxiv,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Identifier {
    pub kind: IdentifierKind,
    pub value: String,
}
/// Metadata identifiers and feeds use the same device-local Literature
/// route as public search, not reqwest's implicit ambient proxy detection.
/// The route builder retains platform trust/hostname validation and explicit
/// module exclusions. Callers add their existing operation-specific redirect
/// and timeout constraints. System environment is read only if selected.
pub(crate) fn metadata_http_client_builder() -> Result<reqwest::blocking::ClientBuilder> {
    metadata_http_client_builder_for_manager(&litshop_network::ProxyManager::load_device()?)
}

fn metadata_http_client_builder_for_manager(
    manager: &litshop_network::ProxyManager,
) -> Result<reqwest::blocking::ClientBuilder> {
    manager
        .resolve(&litshop_network::ProxyTarget::Literature)?
        .blocking_client_builder()
}

fn client() -> Result<reqwest::blocking::Client> {
    Ok(metadata_http_client_builder()?
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::limited(4))
        .user_agent("litshop/0.2 reference lookup")
        .build()?)
}
fn fetch(url: Url) -> Result<Vec<u8>> {
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid fetch URL"
    );
    let response = client()?.get(url).send()?.error_for_status()?;
    ensure!(
        response.url().scheme() == "https" || response.url().scheme() == "http",
        "invalid redirect scheme"
    );
    let mut bytes = vec![];
    response
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "metadata response too large"
    );
    Ok(bytes)
}
mod identifier_lookup;
mod scholarly_date;
mod snapshot_css;
#[cfg(test)]
use identifier_lookup::{arxiv_matches, normalize_crossref, normalize_datacite};
pub use identifier_lookup::{
    parse_identifier_response, parse_identifier_text, resolve_identifier, IdentifierProvider,
    resolve_reviewed_doi_registry, ReviewedDoiRegistryReceipt,
};

pub fn parse_feed(bytes: &[u8]) -> Result<Vec<FeedEntry>> {
    ensure!(bytes.len() <= 16 * 1024 * 1024, "feed too large");
    let feed = feed_rs::parser::parse(bytes).map_err(|e| anyhow!("feed parse: {e}"))?;
    Ok(feed
        .entries
        .into_iter()
        .filter_map(|e| {
            Some(FeedEntry {
                id: e.id,
                title: e
                    .title?
                    .content
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                url: e
                    .links
                    .iter()
                    .find(|l| l.rel.as_deref() == Some("alternate") || l.rel.is_none())
                    .or_else(|| e.links.first())
                    .map(|l| l.href.clone()),
                published: e.published.or(e.updated).map(|x| x.to_rfc3339()),
                summary: e.summary.map(|s| s.content),
                authors: e.authors.into_iter().map(|a| a.name).collect(),
            })
        })
        .collect())
}
pub fn fetch_feed(url: &str) -> Result<Vec<FeedEntry>> {
    parse_feed(&fetch(Url::parse(url)?)?)
}
pub fn import_feed_entries(library: &mut Library, entries: &[FeedEntry]) -> Result<Vec<String>> {
    let existing: BTreeSet<String> = library
        .list()?
        .iter()
        .filter_map(|s| {
            library
                .load(&s.id)
                .ok()?
                .metadata
                .extra
                .get("feed_id")
                .cloned()
        })
        .collect();
    let records=entries.iter().filter(|e|!existing.contains(&e.id)).map(|e|{let mut r=csl_record(&json!({"title":e.title,"type":"webpage","date":e.published,"URL":e.url,"abstract":e.summary,"author":e.authors.iter().map(|a|json!({"literal":a})).collect::<Vec<_>>() }))?;r.metadata.extra.insert("feed_id".into(),e.id.clone());Ok(r)}).collect::<Result<Vec<_>>>()?;
    apply_records(library, records)
}
fn valid_token(token: &str) -> bool {
    token.len() >= 32
        && token.len() <= 256
        && token
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_'))
}
fn token_matches(expected: &str, present: &str) -> bool {
    let a = Sha256::digest(expected.as_bytes());
    let b = Sha256::digest(present.as_bytes());
    a.iter().zip(b.iter()).fold(0u8, |n, (x, y)| n | (x ^ y)) == 0
}
fn extension_origin(origin: &str) -> bool {
    Url::parse(origin).ok().is_some_and(|u| {
        matches!(u.scheme(), "chrome-extension" | "moz-extension")
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && (u.path().is_empty() || u.path() == "/")
            && u.query().is_none()
            && u.fragment().is_none()
    })
}
fn response(
    code: u16,
    body: Value,
    origin: Option<&str>,
) -> tiny_http::Response<std::io::Cursor<Vec<u8>>> {
    let mut r = tiny_http::Response::from_data(serde_json::to_vec(&body).unwrap_or_default())
        .with_status_code(code);
    for (k, v) in [
        ("Content-Type", "application/json"),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
    ] {
        r.add_header(tiny_http::Header::from_bytes(k, v).unwrap());
    }
    if let Some(origin) = origin {
        for (k, v) in [
            ("Access-Control-Allow-Origin", origin),
            ("Access-Control-Allow-Methods", "POST, GET, OPTIONS"),
            (
                "Access-Control-Allow-Headers",
                "Authorization, Content-Type",
            ),
            ("Access-Control-Allow-Private-Network", "true"),
            ("Vary", "Origin"),
        ] {
            if let Ok(h) = tiny_http::Header::from_bytes(k, v) {
                r.add_header(h)
            }
        }
    }
    r
}
fn serve_request(
    mut req: tiny_http::Request,
    token: &str,
    host: &str,
    handler: &mut impl FnMut(CaptureRequest) -> Result<String>,
    scope: Option<&str>,
    status_probe: &mut impl FnMut(&str) -> Result<CaptureOperationStatus>,
) -> Result<()> {
    use tiny_http::Method;
    let get = |k: &str| {
        req.headers()
            .iter()
            .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(k))
            .map(|h| h.value.as_str().to_owned())
    };
    let origin = get("Origin");
    let actual_host = get("Host");
    let cors = origin.as_deref().filter(|s| extension_origin(s));
    if origin.is_some() && cors.is_none() || actual_host.as_deref() != Some(host) {
        req.respond(response(
            403,
            json!({"error":"origin or host denied"}),
            None,
        ))?;
        return Ok(());
    }
    let path = req.url().to_owned();
    let status_id = path
        .strip_prefix("/v1/capture-status/")
        .filter(|id| valid_capture_operation(id));
    if path != "/v1/capture" && path != "/v1/status" && status_id.is_none() {
        req.respond(response(404, json!({"error":"not found"}), cors))?;
        return Ok(());
    }
    if req.method() == &Method::Options && cors.is_some() {
        req.respond(response(204, json!({}), cors))?;
        return Ok(());
    }
    let auth = get("Authorization").and_then(|s| s.strip_prefix("Bearer ").map(str::to_owned));
    if !auth.as_ref().is_some_and(|s| token_matches(token, s)) {
        req.respond(response(
            401,
            json!({"error":"authorization required"}),
            cors,
        ))?;
        return Ok(());
    }
    if path == "/v1/status" && req.method() == &Method::Get {
        req.respond(response(
            200,
            json!({"api_version":API_VERSION,"ready":true,
                "idempotent_capture":scope.is_some(),"capture_scope":scope,"pdf_capture":true,"max_pdf_bytes":MAX_PDF,
                "provider_capture_review":true,"owner_local_pdf_review":true,"capture_collection":null}),
            cors,
        ))?;
        return Ok(());
    }
    if let Some(id) = status_id {
        if req.method() != &Method::Get || scope.is_none() {
            req.respond(response(
                405,
                json!({"error":"capture status unavailable"}),
                cors,
            ))?;
            return Ok(());
        }
        match status_probe(id) {
            Ok(status) => req.respond(response(
                200,
                json!({"api_version":API_VERSION,"operation_id":id,
                "capture_scope":scope,"status":status}),
                cors,
            ))?,
            Err(_) => req.respond(response(
                503,
                json!({"error":"capture status cannot be determined safely"}),
                cors,
            ))?,
        }
        return Ok(());
    }
    if path != "/v1/capture" || req.method() != &Method::Post {
        req.respond(response(405, json!({"error":"method not allowed"}), cors))?;
        return Ok(());
    }
    if !get("Content-Type").is_some_and(|s| s.split(';').next() == Some("application/json")) {
        req.respond(response(415, json!({"error":"JSON required"}), cors))?;
        return Ok(());
    }
    if req.body_length().is_some_and(|n| n as u64 > MAX_REQUEST) {
        req.respond(response(
            413,
            json!({"error":"capture request too large"}),
            cors,
        ))?;
        return Ok(());
    }
    let mut bytes = Vec::new();
    req.as_reader()
        .take(MAX_REQUEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_REQUEST {
        req.respond(response(
            413,
            json!({"error":"capture request too large"}),
            cors,
        ))?;
        return Ok(());
    }
    let request = match serde_json::from_slice::<CaptureRequest>(&bytes) {
        Ok(r) => r,
        Err(_) => {
            req.respond(response(
                400,
                json!({"error":"invalid capture payload"}),
                cors,
            ))?;
            return Ok(());
        }
    };
    if request.api_version != API_VERSION {
        req.respond(response(
            409,
            json!({"error":"version mismatch","api_version":API_VERSION}),
            cors,
        ))?;
        return Ok(());
    }
    if request
        .expected_capture_scope
        .as_deref()
        .is_some_and(|expected| scope != Some(expected))
    {
        req.respond(response(
            409,
            json!({"error":"connector library changed; prior capture was not replayed"}),
            cors,
        ))?;
        return Ok(());
    }
    match handler(request) {
        Ok(id) => req.respond(response(
            201,
            json!({"api_version":API_VERSION,"unit_id":id,"capture_scope":scope}),
            cors,
        ))?,
        Err(e) => req.respond(response(
            422,
            json!({"error":format!("capture rejected: {e:#}")}),
            cors,
        ))?,
    };
    Ok(())
}
/// Serve loopback-only HTTP. The user controls a random 32+ character token;
/// browser origins are limited to installed extensions, with token mandatory.
/// The callback can route commands to the existing application owner (do not
/// open a second writer when the GUI owns a library).
pub fn serve_connector_with(
    port: u16,
    token: &str,
    handler: impl FnMut(CaptureRequest) -> Result<String>,
) -> Result<()> {
    serve_connector_inner(port, token, None, handler, |_| {
        bail!("capture recovery status not configured")
    })
}

/// Serve the same existing application owner callback plus a read-only
/// operation status probe. The caller supplies an opaque stable library scope,
/// not a path, credential, or account identifier.
pub fn serve_connector_with_recovery(
    port: u16,
    token: &str,
    scope: String,
    handler: impl FnMut(CaptureRequest) -> Result<String>,
    status_probe: impl FnMut(&str) -> Result<CaptureOperationStatus>,
) -> Result<()> {
    ensure!(
        scope.len() == 64 && scope.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid capture scope"
    );
    serve_connector_inner(port, token, Some(scope), handler, status_probe)
}
fn serve_connector_inner(
    port: u16,
    token: &str,
    scope: Option<String>,
    mut handler: impl FnMut(CaptureRequest) -> Result<String>,
    mut status_probe: impl FnMut(&str) -> Result<CaptureOperationStatus>,
) -> Result<()> {
    ensure!(
        valid_token(token),
        "connector token must contain 32–256 URL-safe characters"
    );
    ensure!(port != 0, "connector port must be nonzero");
    let host = format!("127.0.0.1:{port}");
    let server = tiny_http::Server::http(&host).map_err(|e| anyhow!("connector bind: {e}"))?;
    for req in server.incoming_requests() {
        if let Err(e) = serve_request(
            req,
            token,
            &host,
            &mut handler,
            scope.as_deref(),
            &mut status_probe,
        ) {
            eprintln!("connector request failed: {e}");
        }
    }
    Ok(())
}
pub fn serve_connector(library_root: &Path, bind_port: u16, token: &str) -> Result<()> {
    ensure!(
        valid_token(token),
        "connector token must contain 32–256 URL-safe characters"
    );
    ensure!(bind_port != 0, "connector port must be nonzero");
    // Establish the intended library before advertising its opaque scope.
    // Drop the normal writer lock immediately; each capture opens one owner.
    let owner = Library::open(library_root)?;
    let root = owner.root().canonicalize()?;
    drop(owner);
    let scope = capture_scope_for_root(&root)?;
    serve_connector_with_recovery(
        bind_port,
        token,
        scope,
        |r| {
            let mut library = Library::open(&root)?;
            capture(&mut library, r)
        },
        |id| capture_operation_status(&root, id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_http_builder_uses_only_the_selected_literature_route() -> Result<()> {
        use litshop_network::{ProxyManager, ProxyRoute, ProxyTarget};
        use std::net::TcpListener;

        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let server_addr = server.server_addr().to_ip().unwrap();
        let proxy = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let proxy_addr = proxy.server_addr().to_ip().unwrap();
        // Keep a decoy listening but never serve a request. A wrong module
        // route will time out; a direct fallback must not receive requests.
        let decoy = TcpListener::bind("127.0.0.1:0")?;
        decoy.set_nonblocking(true)?;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("network-routes.json");
        let explicit = |addr| ProxyRoute::Explicit {
            endpoint: format!("http://{addr}"),
            bypass: Vec::new(),
        };
        let mut manager = ProxyManager::load(&path)?;
        manager.set_route(ProxyTarget::Default, explicit(decoy.local_addr()?))?;
        manager.set_route(ProxyTarget::Registry, explicit(decoy.local_addr()?))?;
        manager.set_route(ProxyTarget::Download, explicit(decoy.local_addr()?))?;
        manager.set_route(ProxyTarget::Literature, explicit(proxy_addr))?;
        manager.save(&path)?;
        let manager = ProxyManager::load(&path)?;

        // Use a reserved synthetic hostname, pinned to our loopback server.
        // Neither external DNS nor the network outside the test is needed,
        // even if the implementation wrongly tries a direct connection.
        let endpoint = format!("http://metadata.invalid:{}/fixture", server_addr.port());
        let worker = std::thread::spawn(move || -> Result<String> {
            let request = proxy.recv_timeout(Duration::from_secs(5))?
                .context("reviewed Literature proxy did not receive request")?;
            let received = request.url().to_owned();
            request.respond(tiny_http::Response::from_string("literature"))?;
            Ok(received)
        });
        let client = metadata_http_client_builder_for_manager(&manager)?
            .resolve("metadata.invalid", server_addr)
            .timeout(Duration::from_secs(3))
            .build()?;
        let body = client.get(&endpoint).send()?.error_for_status()?.text()?;
        assert_eq!(body, "literature");
        assert_eq!(worker.join().unwrap()?, endpoint);
        assert_eq!(decoy.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(server.recv_timeout(Duration::from_millis(30))?.is_none());

        // Explicit Direct overrides the application's and other modules'
        // proxy assignments. Keep the same synthetic address mapping.
        let mut manager = manager;
        manager.set_route(ProxyTarget::Literature, ProxyRoute::Direct)?;
        manager.save(&path)?;
        let worker = std::thread::spawn(move || -> Result<String> {
            let request = server.recv_timeout(Duration::from_secs(5))?
                .context("explicit Direct literature route did not reach target")?;
            let received = request.url().to_owned();
            request.respond(tiny_http::Response::from_string("direct"))?;
            Ok(received)
        });
        let client = metadata_http_client_builder_for_manager(&ProxyManager::load(&path)?)?
            .resolve("metadata.invalid", server_addr)
            .timeout(Duration::from_secs(3))
            .build()?;
        assert_eq!(client.get(&endpoint).send()?.error_for_status()?.text()?, "direct");
        assert_eq!(worker.join().unwrap()?, "/fixture");
        assert_eq!(decoy.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(ProxyManager::default().resolve(&ProxyTarget::Literature)?,
            litshop_network::ResolvedRoute::direct());
        Ok(())
    }

    #[test]
    fn imported_raw_csl_cannot_inject_native_bibliographic_edit_authority() -> Result<()> {
        let raw = json!({"title":"External record", "volume":"7", "lit_citation_field_overrides_v1":"[\"volume\"]", "lit_citation_field_source_before_edit_v1":"{}"});
        let record = csl_record(&raw)?;
        assert_eq!(record.metadata.extra["volume"], "7");
        assert!(!record
            .metadata
            .extra
            .contains_key("lit_citation_field_overrides_v1"));
        assert!(!record
            .metadata
            .extra
            .contains_key("lit_citation_field_source_before_edit_v1"));
        assert_eq!(
            serde_json::from_str::<Value>(&record.metadata.extra["csl_json"])?,
            raw
        );
        Ok(())
    }
    #[test]
    fn imports_ris_csl_bibtex_and_atom() -> Result<()> {
        let ris =
            "TY  - JOUR\nTI  - Example\nAU  - Doe, Jane\nDO  - 10.1234/demo\nPY  - 2024\nER  -\n";
        let r = parse_bibliography(ris, "ris")?;
        assert_eq!(r[0].metadata.doi.as_deref(), Some("10.1234/demo"));
        assert_eq!(r[0].metadata.creators, ["Jane Doe"]);
        let c = parse_bibliography(
            r#"[{"id":"x","type":"book","title":"Example Book","author":[{"literal":"Author"}],"issued":{"date-parts":[[2022]]}}]"#,
            "json",
        )?;
        assert_eq!(c[0].metadata.date.as_deref(), Some("2022"));
        let b=parse_bibliography("@article{a, title={A Real Article}, author={Doe, Jane},year={2020},journal={A Journal},doi={10.1234/abc}}","bib")?;
        assert_eq!(b[0].title, "A Real Article");
        assert_eq!(b[0].metadata.extra["citationKey"], "a");
        assert_eq!(b[0].metadata.publication.as_deref(), Some("A Journal"));
        let atom=br#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Feed</title><id>urn:feed</id><updated>2024-01-01T00:00:00Z</updated><entry><title>Paper</title><id>urn:paper</id><updated>2024-01-01T00:00:00Z</updated><author><name>Alice</name></author><link href="https://example.org/article"/></entry></feed>"#;
        let f = parse_feed(atom)?;
        assert_eq!(f[0].title, "Paper");
        assert_eq!(f[0].authors, ["Alice"]);
        Ok(())
    }
    #[test]
    fn csl_range_and_literal_dates_keep_native_projection() -> Result<()> {
        let records = parse_bibliography(
            r#"[{"type":"report","title":"Range","issued":{"date-parts":[[2022,11],[2023,2,3]],"circa":true},"publisher":"Institute"},{"type":"book","title":"Approximate","issued":{"literal":"Spring 1999"}}]"#,
            "json",
        )?;
        assert_eq!(
            records[0].metadata.date.as_deref(),
            Some("circa 2022-11/2023-02-03")
        );
        assert_eq!(records[1].metadata.date.as_deref(), Some("Spring 1999"));
        let raw: Value = serde_json::from_str(&records[0].metadata.extra["csl_json"])?;
        assert_eq!(raw["issued"]["date-parts"][1][2], 3);
        assert_eq!(raw["issued"]["circa"], true);
        Ok(())
    }
    #[test]
    fn malformed_and_approximate_source_dates_preserve_display_and_provenance() -> Result<()> {
        for (issued, expected) in [
            (
                json!({"date-parts":[[2024]],"circa":true}),
                "2024~".to_string(),
            ),
            (
                json!({"date-parts":[[2024,2,31]]}),
                "2024-02-31".to_string(),
            ),
            (
                json!({"date-parts":[[2024,null,3]]}),
                "{\"date-parts\":[[2024,null,3]]}".to_string(),
            ),
            (
                json!({"raw":"2024-00-00 invalid"}),
                "2024-00-00 invalid".to_string(),
            ),
        ] {
            let raw = json!({"title":"Exact source date","issued":issued,"lit_source_date_display_v1":"injected"});
            let record = csl_record(&raw)?;
            assert_eq!(record.metadata.date.as_deref(), Some(expected.as_str()));
            assert_eq!(
                record.metadata.extra["lit_source_date_display_v1"],
                expected
            );
            assert_eq!(
                serde_json::from_str::<Value>(&record.metadata.extra["csl_json"])?,
                raw
            );
        }
        let opaque = json!({"issued":{"date-parts":[[2024,{"secret":"DO_NOT_EXPORT_NESTED"},"DO_NOT_EXPORT_OPAQUE"]],"raw":{"token":"DO_NOT_EXPORT_RAW"}},"title":"Opaque date source"});
        let r = csl_record(&opaque)?;
        assert!(!r.metadata.date.as_ref().unwrap().contains("DO_NOT_EXPORT"));
        assert!(!r.metadata.extra["lit_source_date_display_v1"].contains("DO_NOT_EXPORT"));
        assert_eq!(
            serde_json::from_str::<Value>(&r.metadata.extra["csl_json"])?,
            opaque
        );
        for (tag, raw, expected) in [
            ("DA", "2022/2023", "2022/2023"),
            ("DA", "2022/..", "2022/.."),
            ("DA", "2024-02-31", "2024-02-31"),
            ("DA", "2022?", "2022?"),
            ("PY", "2024/02/29/", "2024-02-29"),
            ("PY", "2024///", "2024"),
            ("PY", "2022/2023", "2022/2023"),
        ] {
            let text = format!("TY  - JOUR\nTI  - Exact date fixture\n{tag}  - {raw}\nER  -\n");
            let record = parse_bibliography(&text, "ris")?.remove(0);
            assert_eq!(
                record.metadata.date.as_deref(),
                Some(expected),
                "{tag} {raw}"
            );
        }
        Ok(())
    }
    #[test]
    fn corporate_creator_bibtex_and_ris_grouping() -> Result<()> {
        let b=parse_bibliography("@article{corporate,title={Evidence},author={{Research Institute, Division A} and Doe, Jane}}","bib")?;
        assert_eq!(
            b[0].metadata.creators,
            ["Research Institute, Division A", "Jane Doe"]
        );
        let csl: Value = serde_json::from_str(&b[0].metadata.extra["csl_json"])?;
        assert_eq!(
            csl["author"][0]["literal"],
            "Research Institute, Division A"
        );
        let ris="TY  - JOUR\nTI  - Evidence\nAU  - Research Institute, Division A,\nAU  - Doe, Jane\nER  -\n";
        let r = parse_bibliography(ris, "ris")?;
        assert_eq!(r[0].metadata.creators, b[0].metadata.creators);
        let csl: Value = serde_json::from_str(&r[0].metadata.extra["csl_json"])?;
        assert_eq!(
            csl["author"][0]["literal"],
            "Research Institute, Division A"
        );
        Ok(())
    }
    #[test]
    fn original_pdf_capture_same_unit_digest_replay_and_recovery() -> Result<()> {
        let root=tempfile::tempdir()?;
        let mut library=Library::open(root.path().join("library"))?;
        let old=CaptureRequest{api_version:1,title:"old capture".into(),..Default::default()};
        assert!(serde_json::to_value(&old)?.get("pdf").is_none());
        let bytes=b"%PDF-1.7\nindependent fixture bytes\n%%EOF\n";
        let pdf=CapturedPdf{mime:"application/pdf".into(),sha256:hex::encode(Sha256::digest(bytes)),data_base64:base64::engine::general_purpose::STANDARD.encode(bytes)};
        let id="55555555-5555-4555-8555-555555555555";
        let request=CaptureRequest{api_version:1,operation_id:Some(id.into()),title:"Full text fixture".into(),html:Some("<p>Snapshot</p>".into()),selection:Some("Selected evidence".into()),metadata:json!({"DOI":"10.1234/fulltext"}),pdf:Some(pdf.clone()),..Default::default()};
        assert_eq!(capture(&mut library,request.clone())?,id);
        let manifest=library.load(id)?;
        assert_eq!(manifest.attachments.len(),2);assert_eq!(manifest.notes[0].text,"Selected evidence");
        let a=manifest.attachments.iter().find(|a|a.media_type=="application/pdf").unwrap();assert_eq!(a.file_name,"fulltext.pdf");assert_eq!(a.sha256,pdf.sha256);assert_eq!(fs::read(library.unit_path(id)?.join(&a.relative_path))?,bytes);
        assert_eq!(capture(&mut library,request.clone())?,id);library.verify_unit(id)?;
        let mut changed=request.clone();changed.pdf.as_mut().unwrap().sha256="f".repeat(64);assert!(capture(&mut library,changed).is_err());
        for p in [CapturedPdf{mime:"text/html".into(),..pdf.clone()},CapturedPdf{sha256:"f".repeat(64),..pdf.clone()},CapturedPdf{data_base64:"aGVsbG8=".into(),..pdf.clone()}] {
            let bad=CaptureRequest{api_version:1,title:"invalid PDF".into(),html:Some("<p>must not partially publish</p>".into()),pdf:Some(p),..Default::default()};assert!(capture(&mut library,bad).is_err());assert_eq!(library.list()?.len(),1);
        }
        let archive=root.path().join("fulltext.lit");library.export_lit(id,&archive)?;
        let mut restored=Library::open(root.path().join("restored"))?;assert_eq!(restored.import_lit(&archive)?,id);restored.verify_unit(id)?;
        let restored_manifest=restored.load(id)?;assert_eq!(restored_manifest.attachments,manifest.attachments);assert_eq!(fs::read(restored.unit_path(id)?.join(&a.relative_path))?,bytes);
        let pdf_only=capture(&mut library,CaptureRequest{api_version:1,title:"PDF only".into(),pdf:Some(pdf),..Default::default()})?;assert_eq!(library.load(&pdf_only)?.attachments.len(),1);
        Ok(())
    }
    #[test]
    fn capture_is_self_contained_and_rejects_escape() -> Result<()> {
        let dest = tempfile::tempdir()?;
        let mut l = Library::open(dest.path())?;
        let mut req = CaptureRequest {
            api_version: 1,
            operation_id: None,
            expected_capture_scope: None,
            title: "Paper".into(),
            url: Some("https://example.org/paper".into()),
            html: Some("<html><body><img src=\"resources/img.png\"></body></html>".into()),
            selection: Some("highlight".into()),
            metadata: json!({"DOI":"10.1234/paper"}),
            pdf:None,
            resources: vec![CapturedResource {
                path: "resources/img.png".into(),
                mime: "image/png".into(),
                data_base64: base64::engine::general_purpose::STANDARD
                    .encode(b"fixture image bytes"),
            }],
        };
        let id = capture(&mut l, req.clone())?;
        let m = l.load(&id)?;
        assert_eq!(m.notes.len(), 1);
        assert_eq!(m.attachments[0].resources.len(), 2);
        l.verify_unit(&id)?;
        req.resources[0].path = "resources/../../bad".into();
        assert!(capture(&mut l, req).is_err());
        assert_eq!(l.list()?.len(), 1);
        Ok(())
    }
    #[test]
    fn provider_capture_review_exact_duplicates_and_provenance() -> Result<()> {
        let temp=tempfile::tempdir()?;
        let mut library=Library::open(temp.path())?;
        let id="12345678-1234-4234-8234-123456789abc";
        let pdf=b"%PDF-1.4\n%%EOF";
        let request=CaptureRequest{api_version:1,operation_id:Some(id.into()),
            title:"Synthetic IEEE paper".into(),
            url:Some("https://ieeexplore.ieee.org/document/1234?opaque=DO_NOT_PERSIST".into()),
            metadata:json!({"DOI":"10.1234/PAPER","provider_evidence":"citation","provider_pdf_source":"owner_selected_file"}),
            pdf:Some(CapturedPdf{mime:"application/pdf".into(),sha256:hex::encode(Sha256::digest(pdf)),data_base64:base64::engine::general_purpose::STANDARD.encode(pdf)}),
            ..Default::default()};
        assert_eq!(capture(&mut library,request.clone())?,id);
        let verified=library.load(id)?;
        assert_eq!(verified.metadata.extra["lit_provider_source"],"IEEE");
        assert_eq!(verified.metadata.extra["lit_provider_identity"],"ieee:1234");
        assert_eq!(verified.metadata.extra["lit_provider_metadata_evidence"],"citation");
        assert_eq!(verified.metadata.extra["lit_provider_pdf_source"],"owner_selected_file");
        assert_eq!(verified.metadata.url.as_deref(),Some("https://ieeexplore.ieee.org/document/1234"));
        assert_eq!(verified.attachments.len(),1);
        assert!(!serde_json::to_string(&verified)?.contains("DO_NOT_PERSIST"));
        assert_eq!(capture(&mut library,request.clone())?,id);
        let mut duplicate=request.clone();duplicate.operation_id=None;duplicate.pdf=None;
        duplicate.url=Some("https://kns.cnki.net/detail/detail.aspx?dbcode=CJFQ&filename=OTHER".into());
        assert!(capture(&mut library,duplicate).unwrap_err().to_string().contains("matching literature identity"));
        let mut provider_copy=request.clone();provider_copy.operation_id=None;provider_copy.metadata=json!({});
        provider_copy.pdf=None;
        assert!(capture(&mut library,provider_copy.clone()).is_err());
        assert_eq!(library.load(id)?,verified);
        library.delete(id)?;
        assert!(capture(&mut library,provider_copy).is_err()); // tombstone retained
        assert!(library.load(id)?.deleted);
        let mut cnki=CaptureRequest{api_version:1,title:"CNKI no DOI".into(),
            url:Some("https://kns.cnki.net/kcms/detail/detail.aspx?filename=Demo&dbcode=CJFQ&opaque=SECRET".into()),
            metadata:json!({"provider_evidence":"dublin-core"}),..Default::default()};
        let cnki_id=capture(&mut library,cnki.clone())?;
        assert_eq!(library.load(&cnki_id)?.metadata.extra["lit_provider_identity"],"cnki:CJFQ:DEMO");
        cnki.url=Some("https://www.cnki.net/detail/detail.aspx?dbcode=cjfq&filename=demo".into());
        assert!(capture(&mut library,cnki.clone()).is_err());
        cnki.url=Some("https://kns.cnki.net/token/DO_NOT_PERSIST/detail/detail.aspx?dbcode=CJFQ&filename=demo".into());
        let unknown=capture(&mut library,cnki)?;
        assert_eq!(library.load(&unknown)?.metadata.url.as_deref(),Some("https://kns.cnki.net/"));
        assert!(!library.load(&unknown)?.metadata.extra.contains_key("lit_provider_identity"));
        for query in [
            "dbcode=CJFQ&filename=DEMO&filename=OTHER&Filename=THIRD",
            "dbcode=CJFQ&dbcode=OTHER&dbname=SAFE&filename=DEMO",
            "DBCODE=CJFQ&dbcode=OTHER&filename=DEMO",
            "dbcode=invalid%20id&dbname=SAFE&filename=DEMO",
            "dbcode=CJFQ&filename=invalid%20id",
        ] {
            let raw=format!("https://kns.cnki.net/detail/detail.aspx?{query}");
            assert!(provider_identity(&raw).is_none());
            assert_eq!(reviewed_provider_url(&raw).as_deref(),Some("https://kns.cnki.net/"));
        }
        assert_eq!(provider_identity("https://kns.cnki.net/detail/detail.aspx?DBCODE=CJFQ&filename=DEMO").as_deref(),Some("cnki:CJFQ:DEMO"));
        let mut unreviewed=request;unreviewed.operation_id=None;unreviewed.url=Some("https://ieeexplore.ieee.org/document/5678".into());unreviewed.metadata=json!({"DOI":"10.1234/other"});
        assert!(capture(&mut library,unreviewed).unwrap_err().to_string().contains("explicitly selected"));
        Ok(())
    }
    #[test]
    fn native_capture_redacts_known_credential_urls_and_hidden_tokens() -> Result<()> {
        let dest = tempfile::tempdir()?;
        let mut lib = Library::open(dest.path())?;
        let req=CaptureRequest{api_version:1,title:"Secret-free URL fixture".into(),
            url:Some("https://example.invalid/paper?id=42&access_token=DO_NOT_KEEP#auth=FRAGMENT".into()),
            html:Some(r#"<html><head><meta name="csrf-token" content="HIDDEN_TOKEN"><meta name="citation_pdf_url" content="https://example.invalid/full.pdf?access_token=PDF_URL_SECRET"></head><body><a href="https://example.invalid/next?page=2&signature=LINK_SECRET" data-token="DATA_SECRET">Next</a></body></html>"#.into()),
            metadata:json!({"URL":"https://example.invalid/paper?id=42&session=OVERRIDE_SECRET","citation_pdf_url":"https://example.invalid/file.pdf?sig=EXPLICIT_PDF_SECRET"}),
            ..Default::default()};
        let id = capture(&mut lib, req)?;
        let m = lib.load(&id)?;
        assert_eq!(
            m.metadata.url.as_deref(),
            Some("https://example.invalid/paper?id=42")
        );
        let raw = fs::read_to_string(lib.unit_path(&id)?.join(&m.attachments[0].relative_path))?;
        assert!(raw.contains("page=2"));
        for secret in [
            "DO_NOT_KEEP",
            "FRAGMENT",
            "HIDDEN_TOKEN",
            "LINK_SECRET",
            "DATA_SECRET",
            "OVERRIDE_SECRET",
            "PDF_URL_SECRET",
            "EXPLICIT_PDF_SECRET",
        ] {
            assert!(!raw.contains(secret));
            assert!(!m.metadata.extra["csl_json"].contains(secret));
        }
        lib.verify_unit(&id)?;
        Ok(())
    }
    #[test]
    fn native_capture_operation_retry_collision_and_tombstone_preserve_authority() -> Result<()> {
        let dest = tempfile::tempdir()?;
        let id = "11111111-1111-4111-8111-111111111111";
        let mut request = CaptureRequest {
            api_version: 1,
            operation_id: Some(id.into()),
            title: "Exact capture".into(),
            html: Some("<p>Inert fixture</p>".into()),
            selection: Some("selected".into()),
            ..CaptureRequest::default()
        };
        let mut library = Library::open(dest.path())?;
        assert_eq!(
            capture_operation_status(dest.path(), id)?,
            CaptureOperationStatus::Unknown
        );
        assert_eq!(capture(&mut library, request.clone())?, id);
        let committed = library.load(id)?;
        assert_eq!(
            capture_operation_status(dest.path(), id)?,
            CaptureOperationStatus::Committed
        );
        drop(library);
        let mut library = Library::open(dest.path())?;
        assert_eq!(capture(&mut library, request.clone())?, id);
        assert_eq!(library.load(id)?, committed);
        assert_eq!(library.list()?.len(), 1);
        request.title = "Different content".into();
        assert!(capture(&mut library, request.clone()).is_err());
        assert_eq!(library.load(id)?, committed);
        assert!(library
            .create_with_metadata_and_id("Collision", Metadata::default(), id)
            .is_err());
        assert_eq!(library.load(id)?, committed);
        let collision = "22222222-2222-4222-8222-222222222222";
        library.create_with_metadata_and_id("Independent unit", Metadata::default(), collision)?;
        request.operation_id = Some(collision.into());
        assert!(capture(&mut library, request.clone()).is_err());
        assert_eq!(
            capture_operation_status(dest.path(), collision)?,
            CaptureOperationStatus::Conflict
        );
        assert_eq!(library.load(collision)?.title, "Independent unit");
        let bad = "33333333-3333-4333-8333-333333333333";
        request.operation_id = Some(bad.into());
        request.resources = vec![CapturedResource {
            path: "resources/../../escape.png".into(),
            mime: "image/png".into(),
            data_base64: "YQ==".into(),
        }];
        assert!(capture(&mut library, request).is_err());
        assert_eq!(
            capture_operation_status(dest.path(), bad)?,
            CaptureOperationStatus::Unknown
        );
        library.delete(id)?;
        assert_eq!(
            capture_operation_status(dest.path(), id)?,
            CaptureOperationStatus::Deleted
        );
        let mut replay = CaptureRequest {
            api_version: 1,
            operation_id: Some(id.into()),
            title: "Exact capture".into(),
            ..Default::default()
        };
        replay.html = Some("<p>Inert fixture</p>".into());
        replay.selection = Some("selected".into());
        assert!(capture(&mut library, replay).is_err());
        assert!(library.load(id)?.deleted);
        // Existing empty/malformed authority directories cannot be overwritten.
        let malformed = "44444444-4444-4444-8444-444444444444";
        fs::create_dir(dest.path().join("units").join(malformed))?;
        assert!(library
            .create_with_metadata_and_id("Collision", Metadata::default(), malformed)
            .is_err());
        assert!(fs::read_dir(dest.path().join("units").join(malformed))?
            .next()
            .is_none());
        Ok(())
    }
    #[test]
    fn actual_http_capture_operation_recovery_and_wrong_scope_denial() -> Result<()> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let host = server.server_addr().to_ip().unwrap().to_string();
        let dest = tempfile::tempdir()?;
        let root = dest.path().to_owned();
        let host2 = host.clone();
        let token = "test_only_connector_token_abcdefghijklmnopqrstuvwxyz";
        let scope = "a".repeat(64);
        let scope2 = scope.clone();
        let thread = std::thread::spawn(move || -> Result<()> {
            let mut library = Library::open(&root)?;
            for _ in 0..7 {
                serve_request(
                    server.recv()?,
                    token,
                    &host2,
                    &mut |r| capture(&mut library, r),
                    Some(&scope2),
                    &mut |id| capture_operation_status(&root, id),
                )?;
            }
            Ok(())
        });
        let client = reqwest::blocking::Client::new();
        let base = format!("http://{host}/v1");
        let id = "11111111-1111-4111-8111-111111111111";
        let initial = json!({"api_version":1,"operation_id":id,"expected_capture_scope":scope,"title":"Actual replay fixture"});
        let status = client
            .get(format!("{base}/status"))
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(status["idempotent_capture"], true);
        let url = format!("{base}/capture-status/{id}");
        assert_eq!(client.get(&url).send()?.status(), 401);
        assert_eq!(
            client
                .get(&url)
                .bearer_auth(token)
                .send()?
                .json::<Value>()?["status"],
            "unknown"
        );
        let mut wrong = initial.clone();
        wrong["expected_capture_scope"] = json!("b".repeat(64));
        assert_eq!(
            client
                .post(format!("{base}/capture"))
                .bearer_auth(token)
                .json(&wrong)
                .send()?
                .status(),
            409
        );
        assert_eq!(
            client
                .post(format!("{base}/capture"))
                .bearer_auth(token)
                .json(&initial)
                .send()?
                .json::<Value>()?["unit_id"],
            id
        );
        let recovered = client
            .get(&url)
            .bearer_auth(token)
            .send()?
            .json::<Value>()?;
        assert_eq!(recovered["status"], "committed");
        assert_eq!(recovered["operation_id"], id);
        assert_eq!(
            client
                .post(format!("{base}/capture"))
                .bearer_auth(token)
                .json(&initial)
                .send()?
                .json::<Value>()?["unit_id"],
            id
        );
        thread.join().unwrap()?;
        let library = Library::open(dest.path())?;
        assert_eq!(library.list()?.len(), 1);
        library.verify_unit(id)?;
        Ok(())
    }
    #[test]
    fn identifier_registry_metadata_and_checks() -> Result<()> {
        let c = normalize_crossref(
            json!({"DOI":"10.1234/C","title":["Journal work"],"type":"journal-article","container-title":["A Journal"],"issued":{"date-parts":[[2024,2,3]]},"ISSN":["1234-5678"]}),
            "10.1234/c",
        )?;
        assert_eq!(c.metadata.item_type.as_deref(), Some("article-journal"));
        assert_eq!(c.metadata.date.as_deref(), Some("2024-02-03"));
        let d = normalize_datacite(
            &json!({"doi":"10.1234/d","titles":[{"title":"Research Dataset"}],"types":{"resourceTypeGeneral":"Dataset"},"creators":[{"name":"Jane Doe","givenName":"Jane","familyName":"Doe"}],"publicationYear":2025,"publisher":"Repository","url":"https://example.org/data","subjects":[{"subject":"biology"}]}),
            "10.1234/d",
        )?;
        assert_eq!(d.metadata.item_type.as_deref(), Some("dataset"));
        assert_eq!(d.metadata.creators, ["Jane Doe"]);
        assert_eq!(d.metadata.tags, ["biology"]);
        assert_eq!(d.metadata.extra["identifier_source"], "DataCite");
        assert!(normalize_isbn("9780306406157").is_some());
        assert!(normalize_isbn("0306406152").is_some());
        assert!(normalize_isbn("9780306406158").is_none());
        assert!(normalize_isbn("X306406152").is_none());
        assert!(arxiv_matches(
            "http://arxiv.org/abs/2401.01234v2",
            "2401.01234"
        ));
        assert!(!arxiv_matches(
            "http://arxiv.org/abs/2401.012345",
            "2401.01234"
        ));
        Ok(())
    }
    #[test]
    fn connector_requires_token_and_commits_real_request() -> Result<()> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
        let host = server.server_addr().to_ip().unwrap().to_string();
        let path = tempfile::tempdir()?;
        let target = path.path().to_owned();
        let token = "test_only_connector_token_abcdefghijklmnopqrstuvwxyz";
        let host2 = host.clone();
        let thread = std::thread::spawn(move || -> Result<()> {
            let mut library = Library::open(target)?;
            for _ in 0..3 {
                let req = server.recv()?;
                serve_request(
                    req,
                    token,
                    &host2,
                    &mut |r| capture(&mut library, r),
                    None,
                    &mut |_| bail!("not configured"),
                )?;
            }
            Ok(())
        });
        let c = reqwest::blocking::Client::new();
        let url = format!("http://{host}/v1/capture");
        let request = json!({"api_version":1,"title":"Captured via HTTP"});
        let denied = c.post(&url).json(&request).send()?;
        assert_eq!(denied.status(), 401);
        let denied_origin = c
            .post(&url)
            .bearer_auth(token)
            .header("Origin", "https://evil.example")
            .json(&request)
            .send()?;
        assert_eq!(denied_origin.status(), 403);
        let result = c
            .post(&url)
            .bearer_auth(token)
            .header(
                "Origin",
                "chrome-extension://abcdefghijklmnopqrstuvwxyzabcdef",
            )
            .json(&request)
            .send()?;
        assert_eq!(result.status(), 201);
        let id = result.json::<Value>()?["unit_id"]
            .as_str()
            .unwrap()
            .to_owned();
        thread.join().unwrap()?;
        let l = Library::open(path.path())?;
        assert_eq!(l.load(&id)?.title, "Captured via HTTP");
        Ok(())
    }
}

pub mod feeds;
pub mod html;
pub mod translator;
