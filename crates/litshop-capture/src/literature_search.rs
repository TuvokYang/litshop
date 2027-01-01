//! Bounded public literature metadata discovery. No scrape, provider account,
//! full-text credential or arbitrary URL fetch. Callers review the exact query
//! and independently resolved Literature proxy route before sending it.
//!
//! Official references:
//! - https://www.crossref.org/documentation/retrieve-metadata/rest-api/
//! - https://api.crossref.org/swagger-ui/index.html (works/member works)
//! - https://api.crossref.org/members/263 (IEEE Crossref member, not Xplore)
//! - https://www.crossref.org/blog/announcing-changes-to-rest-api-rate-limits/
//! - https://europepmc.org/RestfulWebService
//! - https://info.arxiv.org/help/api/user-manual.html
//! - https://info.arxiv.org/help/api/tou.html
//! Optional owner-reviewed authenticated bibliographic adapters use official APIs:
//! - https://developer.clarivate.com/apis/wos-starter/swagger
//! - https://developer.ieee.org/docs/read/Searching_the_IEEE_Xplore_Metadata_API
//! - https://developer.ieee.org/docs/read/Metadata_API_responses
//! No full-text authority is inferred from subscription or access status.

use super::{csl_record, mods::parse_tree, Record};
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::identifier::{normalize_arxiv, normalize_doi, normalize_pmid};
use litshop_network::{resolve_device_route, ProxyTarget, ResolvedRoute};
use quick_xml::{events::Event, name::ResolveResult, NsReader};
use serde::{
    de::{self, MapAccess, SeqAccess, Visitor},
    Deserialize, Serialize,
};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fmt,
    io::Read,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard, TryLockError,
    },
    thread,
    time::{Duration, Instant},
};
use url::Url;

const MAX_QUERY: usize = 1024;
pub const MAX_SEARCH_RESULTS: usize = 25;
const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_TITLE: usize = 4096;
const MAX_FIELD: usize = 1024;
const MAX_NAMES: usize = 64;
const MAX_TAGS: usize = 64;
const TIME_BUDGET: Duration = Duration::from_secs(35);
const HTTP_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(7);
const IEEE_MEMBER: u64 = 263;

#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchProvider {
    Crossref,
    CrossrefIeee,
    EuropePmc,
    Arxiv,
    WebOfScience,
    IeeeXplore,
}
impl SearchProvider {
    pub const fn endpoint(self) -> &'static str {
        match self {
            Self::Crossref => "https://api.crossref.org/works",
            Self::CrossrefIeee => "https://api.crossref.org/members/263/works",
            Self::EuropePmc => "https://www.ebi.ac.uk/europepmc/webservices/rest/search",
            Self::Arxiv => "https://export.arxiv.org/api/query",
            Self::WebOfScience => "https://api.clarivate.com/apis/wos-starter/v1/documents",
            Self::IeeeXplore => "https://ieeexploreapi.ieee.org/api/v1/search/articles",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Crossref => "Crossref",
            Self::CrossrefIeee => "IEEE (Crossref)",
            Self::EuropePmc => "Europe PMC",
            Self::Arxiv => "arXiv",
            Self::WebOfScience => "Web of Science Starter API",
            Self::IeeeXplore => "IEEE Xplore API",
        }
    }

    pub const fn requires_api_key(self) -> bool { matches!(self, Self::WebOfScience | Self::IeeeXplore) }

    fn service_limit(self) -> (&'static Mutex<Option<Instant>>, Duration) {
        // Crossref public list requests: single connection, one per second.
        // IEEE's member search belongs to the same service, not a second quota.
        // arXiv legacy API: single connection, one per three seconds.
        // Europe PMC also receives just one bounded discovery call at a time.
        static CROSSREF: Mutex<Option<Instant>> = Mutex::new(None);
        static EUROPE_PMC: Mutex<Option<Instant>> = Mutex::new(None);
        static ARXIV: Mutex<Option<Instant>> = Mutex::new(None);
        static WOS: Mutex<Option<Instant>> = Mutex::new(None);
        static IEEE: Mutex<Option<Instant>> = Mutex::new(None);
        match self {
            Self::Crossref | Self::CrossrefIeee => (&CROSSREF, Duration::from_secs(1)),
            Self::EuropePmc => (&EUROPE_PMC, Duration::from_secs(1)),
            Self::Arxiv => (&ARXIV, Duration::from_secs(3)),
            Self::WebOfScience => (&WOS, Duration::from_secs(1)),
            Self::IeeeXplore => (&IEEE, Duration::from_secs(1)),
        }
    }
}

/// Immutable first-page query. No endpoint, query parameters, credentials or
/// unbounded pagination supplied by the caller. Use new() for all construction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiteratureQuery {
    provider: SearchProvider,
    text: String,
    limit: usize,
}
impl LiteratureQuery {
    pub fn new(provider: SearchProvider, text: impl Into<String>, limit: usize) -> Result<Self> {
        let text = text.into();
        ensure!(
            !text.trim().is_empty()
                && text.len() <= MAX_QUERY
                && !text.chars().any(char::is_control),
            "literature search text must be 1–1024 UTF-8 bytes without controls"
        );
        ensure!(
            (1..=MAX_SEARCH_RESULTS).contains(&limit),
            "literature search limit must be 1–25"
        );
        Ok(Self {
            provider,
            text: text.trim().to_owned(),
            limit,
        })
    }

    pub fn provider(&self) -> SearchProvider {
        self.provider
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn limit(&self) -> usize {
        self.limit
    }

    fn url(&self) -> Result<Url> {
        let mut url = Url::parse(self.provider.endpoint())?;
        let limit = self.limit.to_string();
        let mut pairs = url.query_pairs_mut();
        match self.provider {
            SearchProvider::Crossref | SearchProvider::CrossrefIeee => {
                // Omit unbounded reference lists, full-text links, abstracts and
                // other unnecessary fields. All returned URLs are constructed
                // from validated identifiers rather than provider links.
                pairs
                    .append_pair("query.bibliographic", &self.text)
                    .append_pair("rows", &limit)
                    .append_pair("select", "DOI,title,author,container-title,published,issued,type,publisher,volume,issue,page,ISSN,subject,member");
            }
            SearchProvider::EuropePmc => {
                pairs
                    .append_pair("query", &self.text)
                    .append_pair("format", "json")
                    .append_pair("resultType", "lite")
                    .append_pair("pageSize", &limit)
                    .append_pair("cursorMark", "*");
            }
            SearchProvider::Arxiv => {
                // Search user-supplied words as an AND of exact lexical terms;
                // quote each term to avoid interpreting arbitrary field syntax.
                let query = self
                    .text
                    .split_whitespace()
                    .map(|word| {
                        format!(
                            "all:\"{}\"",
                            word.replace('\\', "\\\\").replace('"', "\\\"")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                pairs
                    .append_pair("search_query", &query)
                    .append_pair("start", "0")
                    .append_pair("max_results", &limit);
            }
            SearchProvider::WebOfScience => {
                ensure!(!self.text.contains(['"', '\\']), "Web of Science literal topic cannot contain quotes or backslashes");
                let topic = if let Some(doi)=normalize_doi(&self.text){format!("DO=(\"{doi}\")")}else{format!("TS=(\"{}\")", self.text)};
                pairs.append_pair("db", "WOS").append_pair("q", &topic).append_pair("limit", &limit).append_pair("page", "1");
            }
            SearchProvider::IeeeXplore => {
                if let Some(doi)=normalize_doi(&self.text){pairs.append_pair("doi",&doi);}else{pairs.append_pair("querytext", &self.text);}
                pairs.append_pair("max_records", &limit).append_pair("start_record", "1").append_pair("format", "json");
            }
        }
        drop(pairs);
        Ok(url)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LiteratureIdentity {
    Doi(String),
    Arxiv(String),
    Pmid(String),
    Pmcid(String),
    EuropePmc { source: String, id: String },
    WebOfScience(String),
    IeeeXplore(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchProvenance {
    pub provider: SearchProvider,
    /// Fixed service endpoint; never includes user's query or any credential.
    pub endpoint: String,
    /// Exact provider response bytes, not a fabricated bibliographic hash.
    pub response_sha256: String,
}

/// Opaque in-process evidence from an official arXiv Atom result. The exact
/// versioned identity and the official matching PDF link must both be present.
/// Indicates public availability for personal/research use, NOT permission to
/// redistribute the e-print. Never Deserialize or accept a caller's raw URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublicPdfEvidence {
    arxiv_id: String,
    url: String,
}
impl PublicPdfEvidence {
    pub fn arxiv_id(&self) -> &str {
        &self.arxiv_id
    }
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Search metadata remains untrusted descriptive content (not instructions or
/// write permission). Only actual in-process searches construct this opaque hit;
/// serialized copies are evidence/display data and cannot mint PDF authority.
#[derive(Debug, Clone, Serialize)]
pub struct LiteratureHit {
    record: Record,
    provider: SearchProvider,
    identity: LiteratureIdentity,
    provenance: SearchProvenance,
    public_pdf: Option<PublicPdfEvidence>,
}
impl LiteratureHit {
    pub fn record(&self) -> &Record {
        &self.record
    }
    pub fn provider(&self) -> SearchProvider {
        self.provider
    }
    pub fn identity(&self) -> &LiteratureIdentity {
        &self.identity
    }
    pub fn provenance(&self) -> &SearchProvenance {
        &self.provenance
    }
    pub fn public_pdf(&self) -> Option<&PublicPdfEvidence> {
        self.public_pdf.as_ref()
    }
}

/// A single actual bounded provider page. The provider's reported total may
/// exceed the page size or include malformed/duplicate entries skipped locally.
#[derive(Debug, Clone, Serialize)]
pub struct SearchPage {
    pub hits: Vec<LiteratureHit>,
    pub total: Option<u64>,
}

pub fn resolve_literature_route() -> Result<ResolvedRoute> {
    resolve_device_route(&ProxyTarget::Literature)
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "literature search cancelled"
    );
    Ok(())
}

pub(crate) fn service_slot(
    provider: SearchProvider,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<MutexGuard<'static, Option<Instant>>> {
    let (lock, interval) = provider.service_limit();
    loop {
        check_cancel(cancel)?;
        ensure!(
            Instant::now() < deadline,
            "literature search service is busy; retry later"
        );
        match lock.try_lock() {
            Ok(mut guard) => {
                if guard.is_none_or(|last| last.elapsed() >= interval) {
                    *guard = Some(Instant::now());
                    return Ok(guard);
                }
                // No request yet: other callers may fairly take the slot.
                drop(guard);
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Poisoned(_)) => bail!("literature provider service is unavailable"),
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Exactly one owner-reviewed public metadata request, with cancellation before
/// network access and between bounded chunks. Blocking transport cancellation
/// during connect/read is bounded by the finite HTTP request timeout. No retries,
/// redirect, cookie jar, authentication header, arbitrary URL or implicit proxy.
pub fn search_literature(
    query: &LiteratureQuery,
    route: &ResolvedRoute,
    cancel: &AtomicBool,
) -> Result<SearchPage> {
    ensure!(!query.provider.requires_api_key(), "Selected provider requires an owner-approved API credential");
    search_with_auth(query, route, cancel, None)
}
/// Trusted host transport only. Credential values come from the exact
/// reviewed SecretManager service grant, never a model tool or serialized DTO.
pub fn search_literature_authenticated(query: &LiteratureQuery, route: &ResolvedRoute, cancel: &AtomicBool, api_key: &str) -> Result<SearchPage> {
    ensure!(query.provider.requires_api_key() && valid_api_key(api_key), "Invalid provider credential");
    search_with_auth(query, route, cancel, Some(api_key))
}
fn valid_api_key(value: &str) -> bool { (4..=4096).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic()) }
fn prepare_request(client: &reqwest::blocking::Client, query: &LiteratureQuery, api_key: Option<&str>) -> Result<reqwest::blocking::RequestBuilder> {
    ensure!(query.provider.requires_api_key() == api_key.is_some(), "Provider credential selection differs");
    let mut url = query.url()?;
    // IEEE's official API requires this query parameter. It is not used as
    // provenance or logged. Never retry or redirect a credential-bearing request.
    if query.provider == SearchProvider::IeeeXplore { url.query_pairs_mut().append_pair("apikey", api_key.context("Missing provider credential")?); }
    let accept = if query.provider == SearchProvider::Arxiv { "application/atom+xml" } else { "application/json" };
    let mut builder = client.get(url).header(reqwest::header::ACCEPT, accept);
    if query.provider == SearchProvider::WebOfScience {
        let mut header = reqwest::header::HeaderValue::from_str(api_key.context("Missing provider credential")?).map_err(|_| anyhow!("Invalid API credential"))?;
        header.set_sensitive(true); builder = builder.header("X-ApiKey", header);
    }
    Ok(builder)
}
fn search_with_auth(query: &LiteratureQuery, route: &ResolvedRoute, cancel: &AtomicBool, api_key: Option<&str>) -> Result<SearchPage> {
    check_cancel(cancel)?;
    let deadline = Instant::now() + TIME_BUDGET;
    let mut slot = service_slot(query.provider, cancel, deadline)?;
    check_cancel(cancel)?;
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .min(HTTP_TIMEOUT);
    ensure!(!remaining.is_zero(), "literature search timed out");
    let client = route
        .blocking_client_builder()?
        .https_only(true)
        .connect_timeout(remaining.min(CONNECT_TIMEOUT))
        .timeout(remaining)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .user_agent("litshop/0.2 public literature discovery")
        .build()
        .map_err(|_| anyhow!("could not initialize literature network client"))?;
    let request = prepare_request(&client, query, api_key)?;
    check_cancel(cancel)?;
    // Measure throttling from the actual request start, not from the earlier
    // client construction step (which can take time on native trust stores).
    *slot = Some(Instant::now());
    let mut response = request.send()
        .map_err(|error| {
            // reqwest error Debug/display can embed the full query URL. Do not
            // propagate it to logs, saved tool results or diagnostics.
            if error.is_timeout() {
                anyhow!("literature search request timed out")
            } else if error.is_connect() {
                anyhow!("literature provider connection failed")
            } else {
                anyhow!("literature provider request failed")
            }
        })?;
    check_cancel(cancel)?;
    let status = response.status();
    ensure!(
        status.is_success(),
        "literature provider returned HTTP {}",
        status.as_u16()
    );
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= MAX_RESPONSE as u64),
        "literature search response exceeds 4 MiB"
    );
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        check_cancel(cancel)?;
        ensure!(Instant::now() < deadline, "literature search timed out");
        let n = response
            .read(&mut chunk)
            .map_err(|_| anyhow!("literature provider response read failed"))?;
        if n == 0 {
            break;
        }
        ensure!(
            bytes.len() + n <= MAX_RESPONSE,
            "literature search response exceeds 4 MiB"
        );
        bytes.extend_from_slice(&chunk[..n]);
    }
    drop(response);
    drop(slot);
    check_cancel(cancel)?;
    if let Some(key) = api_key { ensure!(!bytes.windows(key.len()).any(|b| b == key.as_bytes()), "Provider response withheld by credential boundary"); }
    let result = parse_response(query, &bytes)?;
    check_cancel(cancel)?;
    Ok(result)
}

/// Reject duplicate JSON object keys so DOI, member and other structured
/// identities cannot silently take the last contradictory value. serde_json's
/// own recursion limit remains enabled, and the response size is bounded.
struct StrictJson(Value);
impl<'de> Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct ValueVisitor;
        impl<'de> Visitor<'de> for ValueVisitor {
            type Value = StrictJson;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("unambiguous JSON")
            }
            fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(json!(v)))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(json!(v)))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(json!(v)))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Self::Value, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| StrictJson(Value::Number(n)))
                    .ok_or_else(|| E::custom("nonfinite JSON number"))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(json!(v)))
            }
            fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(Value::String(v)))
            }
            fn visit_unit<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(Value::Null))
            }
            fn visit_none<E: de::Error>(self) -> std::result::Result<Self::Value, E> {
                Ok(StrictJson(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut rows = Vec::new();
                while let Some(StrictJson(v)) = seq.next_element()? {
                    rows.push(v);
                }
                Ok(StrictJson(Value::Array(rows)))
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut access: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut map = Map::new();
                while let Some((k, StrictJson(v))) = access.next_entry::<String, StrictJson>()? {
                    if map.insert(k, v).is_some() {
                        return Err(de::Error::custom("duplicate JSON object key"));
                    }
                }
                Ok(StrictJson(Value::Object(map)))
            }
        }
        deserializer.deserialize_any(ValueVisitor)
    }
}
fn json_response(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice::<StrictJson>(bytes)
        .map(|x| x.0)
        .map_err(|_| anyhow!("invalid or ambiguous literature provider JSON"))
}

/// Inert bounded bibliographic text; unknown URLs and raw provider JSON are
/// never stored. Do not carry arbitrary access tokens, cookie-bearing fields or
/// uncertain copyrighted Crossref/Europe PMC abstracts in search records.
fn text(raw: &str, max: usize) -> Option<String> {
    if raw.len() > max {
        return None;
    }
    let clean = raw.chars().map(|ch| {
        if ch.is_control() || matches!(ch,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}') {
            ' '
        } else { ch }
    }).collect::<String>();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    (!clean.is_empty()).then_some(clean)
}
fn field(value: &Value, key: &str, max: usize) -> Option<String> {
    text(value.get(key)?.as_str()?, max)
}
fn first_field(value: &Value, key: &str, max: usize) -> Option<String> {
    value
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find_map(|s| text(s, max))
}
fn put(csl: &mut Map<String, Value>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        csl.insert(key.into(), json!(value));
    }
}
fn doi_url(doi: &str) -> Result<String> {
    let (prefix, suffix) = doi.split_once('/').ok_or_else(|| anyhow!("invalid DOI"))?;
    let mut url = Url::parse("https://doi.org/")?;
    url.path_segments_mut()
        .map_err(|_| anyhow!("invalid DOI resolver"))?
        .pop_if_empty()
        .push(prefix)
        .push(suffix);
    Ok(url.into())
}
fn year_date(raw: &str) -> Option<Value> {
    if raw.len() != 4 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year: u32 = raw.parse().ok()?;
    (year != 0).then(|| json!({"date-parts":[[year]]}))
}
fn validated_date_parts(value: &Value) -> Option<Value> {
    let parts = value.get("date-parts")?.as_array()?.first()?.as_array()?;
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    let year = parts[0].as_i64()?;
    if !(1..=9999).contains(&year) {
        return None;
    }
    let mut out = vec![year];
    if let Some(v) = parts.get(1) {
        let month = v.as_i64()?;
        if !(1..=12).contains(&month) {
            return None;
        }
        out.push(month);
    }
    if let Some(v) = parts.get(2) {
        let day = v.as_i64()?;
        if !(1..=31).contains(&day) {
            return None;
        }
        out.push(day);
    }
    Some(json!({"date-parts":[out]}))
}
fn date_string(raw: &str) -> Option<Value> {
    if raw.len() < 10 {
        return year_date(raw);
    }
    let raw = raw.get(..10)?;
    let mut fields = raw.split('-');
    let year = fields.next()?;
    let month: u32 = fields.next()?.parse().ok()?;
    let day: u32 = fields.next()?.parse().ok()?;
    if fields.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    year_date(year)?;
    Some(json!({"date-parts":[[year.parse::<u32>().ok()?,month,day]]}))
}
fn tags(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .filter(|v| seen.insert(v.clone()))
        .take(MAX_TAGS)
        .collect()
}
fn hit(
    mut record: Record,
    identity: LiteratureIdentity,
    provenance: &SearchProvenance,
    public_pdf: Option<PublicPdfEvidence>,
) -> Result<LiteratureHit> {
    record.metadata.extra.insert(
        "literature_source_provider".into(),
        provenance.provider.label().into(),
    );
    record.metadata.extra.insert(
        "literature_source_identity".into(),
        serde_json::to_string(&identity)?,
    );
    record.metadata.extra.insert(
        "literature_response_sha256".into(),
        provenance.response_sha256.clone(),
    );
    record.metadata.extra.insert(
        "literature_source_endpoint".into(),
        provenance.endpoint.clone(),
    );
    Ok(LiteratureHit {
        record,
        identity,
        provider: provenance.provider,
        provenance: provenance.clone(),
        public_pdf,
    })
}

fn crossref_type(kind: Option<&str>) -> &'static str {
    match kind.unwrap_or("") {
        "journal-article" => "article-journal",
        "book" | "monograph" | "edited-book" | "reference-book" | "proceedings" => "book",
        "book-chapter" | "book-section" => "chapter",
        "proceedings-article" => "paper-conference",
        "dissertation" => "thesis",
        "report" => "report",
        "dataset" => "dataset",
        "posted-content" => "article",
        "standard" => "standard",
        _ => "document",
    }
}
fn crossref_record(row: &Value, provenance: &SearchProvenance) -> Result<Option<LiteratureHit>> {
    let Some(doi) = row["DOI"].as_str().and_then(normalize_doi) else {
        return Ok(None);
    };
    let Some(title) = first_field(row, "title", MAX_TITLE) else {
        return Ok(None);
    };
    let mut csl = Map::new();
    csl.insert("title".into(), json!(title));
    csl.insert("type".into(), json!(crossref_type(row["type"].as_str())));
    csl.insert("DOI".into(), json!(doi));
    csl.insert("URL".into(), json!(doi_url(&doi)?));
    put(
        &mut csl,
        "container-title",
        first_field(row, "container-title", MAX_FIELD),
    );
    put(&mut csl, "ISSN", first_field(row, "ISSN", 64));
    for key in ["publisher", "volume", "issue", "page"] {
        put(&mut csl, key, field(row, key, MAX_FIELD));
    }
    if let Some(date) =
        validated_date_parts(&row["issued"]).or_else(|| validated_date_parts(&row["published"]))
    {
        csl.insert("issued".into(), date);
    }
    let authors = row["author"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MAX_NAMES)
        .filter_map(|name| {
            let mut n = Map::new();
            for key in [
                "given",
                "family",
                "literal",
                "suffix",
                "dropping-particle",
                "non-dropping-particle",
            ] {
                put(&mut n, key, field(name, key, 512));
            }
            if n.is_empty() {
                None
            } else {
                Some(Value::Object(n))
            }
        })
        .collect::<Vec<_>>();
    csl.insert("author".into(), json!(authors));
    let subjects = tags(
        row["subject"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|s| text(s, MAX_FIELD)),
    );
    let mut record = csl_record(&Value::Object(csl))?;
    record.metadata.tags = subjects;
    if provenance.provider == SearchProvider::CrossrefIeee {
        record
            .metadata
            .extra
            .insert("crossref_member".into(), IEEE_MEMBER.to_string());
    }
    Ok(Some(hit(
        record,
        LiteratureIdentity::Doi(doi),
        provenance,
        None,
    )?))
}
fn crossref_page(
    query: &LiteratureQuery,
    value: &Value,
    provenance: &SearchProvenance,
) -> Result<SearchPage> {
    ensure!(
        value["status"].as_str() == Some("ok")
            && value["message-type"].as_str() == Some("work-list"),
        "unexpected Crossref search response"
    );
    let rows = value["message"]["items"]
        .as_array()
        .ok_or_else(|| anyhow!("Crossref result list missing"))?;
    ensure!(rows.len() <= query.limit, "Crossref result limit exceeded");
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        if query.provider == SearchProvider::CrossrefIeee {
            // Fail closed for every record; do not infer IEEE from DOI prefix,
            // publisher string or returned external URLs.
            ensure!(
                row["member"].as_u64() == Some(IEEE_MEMBER),
                "Crossref IEEE member mismatch"
            );
        }
        if let Some(hit) = crossref_record(row, provenance)? {
            if seen.insert(hit.identity.clone()) {
                hits.push(hit);
            }
        }
    }
    Ok(SearchPage {
        hits,
        total: value["message"]["total-results"].as_u64(),
    })
}

fn canonical_pmcid(raw: &str) -> Option<String> {
    let n = raw.strip_prefix("PMC")?;
    if n.is_empty() || n.len() > 12 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = n.parse().ok()?;
    (n > 0).then(|| format!("PMC{n}"))
}
fn source_id(raw: &str, max: usize) -> bool {
    !raw.is_empty()
        && raw.len() <= max
        && raw != "."
        && raw != ".."
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
fn epmc_url(source: &str, id: &str) -> Result<String> {
    let mut url = Url::parse("https://europepmc.org/article/")?;
    url.path_segments_mut()
        .map_err(|_| anyhow!("invalid Europe PMC URL"))?
        .pop_if_empty()
        .push(source)
        .push(id);
    Ok(url.into())
}
fn epmc_record(row: &Value, provenance: &SearchProvenance) -> Result<Option<LiteratureHit>> {
    let Some(source) = row["source"].as_str().filter(|s| source_id(s, 12)) else {
        return Ok(None);
    };
    let Some(id) = row["id"].as_str().filter(|s| source_id(s, 128)) else {
        return Ok(None);
    };
    let Some(title) = field(row, "title", MAX_TITLE) else {
        return Ok(None);
    };
    let doi = row["doi"].as_str().and_then(normalize_doi);
    let mut pmid = row["pmid"].as_str().and_then(normalize_pmid);
    let mut pmcid = row["pmcid"].as_str().and_then(canonical_pmcid);
    if source == "MED" {
        let Some(exact) = normalize_pmid(id) else {
            return Ok(None);
        };
        if pmid.as_ref().is_some_and(|p| p != &exact) {
            return Ok(None);
        }
        pmid = Some(exact);
    }
    if source == "PMC" {
        let Some(exact) = canonical_pmcid(id) else {
            return Ok(None);
        };
        if pmcid.as_ref().is_some_and(|p| p != &exact) {
            return Ok(None);
        }
        pmcid = Some(exact);
    }
    let identity = if let Some(doi) = &doi {
        LiteratureIdentity::Doi(doi.clone())
    } else if let Some(pmid) = &pmid {
        LiteratureIdentity::Pmid(pmid.clone())
    } else if let Some(pmcid) = &pmcid {
        LiteratureIdentity::Pmcid(pmcid.clone())
    } else {
        LiteratureIdentity::EuropePmc {
            source: source.into(),
            id: id.into(),
        }
    };
    let mut csl = Map::new();
    csl.insert("title".into(), json!(title));
    csl.insert(
        "type".into(),
        json!(if source == "PPR" {
            "article"
        } else {
            "article-journal"
        }),
    );
    csl.insert("URL".into(), json!(epmc_url(source, id)?));
    put(&mut csl, "DOI", doi);
    put(&mut csl, "PMID", pmid);
    put(&mut csl, "PMCID", pmcid);
    for (output, input) in [
        ("container-title", "journalTitle"),
        ("volume", "journalVolume"),
        ("issue", "issue"),
        ("page", "pageInfo"),
        ("ISSN", "journalIssn"),
    ] {
        put(&mut csl, output, field(row, input, MAX_FIELD));
    }
    if let Some(date) = row["firstPublicationDate"]
        .as_str()
        .and_then(date_string)
        .or_else(|| row["pubYear"].as_str().and_then(year_date))
    {
        csl.insert("issued".into(), date);
    }
    // The lite endpoint returns a factual, provider-formatted authorString.
    // Retain it as a literal rather than splitting surnames and initials.
    if let Some(names) = field(row, "authorString", 4096) {
        csl.insert("author".into(), json!([{"literal":names}]));
    }
    let mut record = csl_record(&Value::Object(csl))?;
    record
        .metadata
        .extra
        .insert("europe_pmc_source".into(), source.into());
    record
        .metadata
        .extra
        .insert("europe_pmc_id".into(), id.into());
    // Europe PMC's isOpenAccess/hasPDF flags are not a grant for an
    // arbitrary provider-returned link. No PDF evidence is minted here.
    Ok(Some(hit(record, identity, provenance, None)?))
}
fn epmc_page(
    query: &LiteratureQuery,
    value: &Value,
    provenance: &SearchProvenance,
) -> Result<SearchPage> {
    let rows = value["resultList"]["result"]
        .as_array()
        .ok_or_else(|| anyhow!("Europe PMC result list missing"))?;
    ensure!(
        rows.len() <= query.limit,
        "Europe PMC result limit exceeded"
    );
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    for row in rows {
        if let Some(hit) = epmc_record(row, provenance)? {
            if seen.insert(hit.identity.clone()) {
                hits.push(hit);
            }
        }
    }
    Ok(SearchPage {
        hits,
        total: value["hitCount"].as_u64(),
    })
}

const ATOM_NS: &[u8] = b"http://www.w3.org/2005/Atom";
const OPENSEARCH_NS: &[u8] = b"http://a9.com/-/spec/opensearch/1.1/";
const ARXIV_NS: &[u8] = b"http://arxiv.org/schemas/atom";

/// The general inert XML tree strips namespace prefixes. Verify every
/// security-relevant Atom name/attribute before passing to that bounded tree,
/// so foreign local-name lookalikes cannot mint a PDF capability.
fn validate_atom_namespaces(raw: &str) -> Result<()> {
    let mut reader = NsReader::from_str(raw.trim_start_matches('\u{feff}'));
    let mut depth = 0usize;
    let mut count = 0usize;
    let mut roots = 0usize;
    loop {
        let (ns, event) = reader
            .read_resolved_event()
            .map_err(|_| anyhow!("invalid arXiv Atom response"))?;
        let ns = match ns {
            ResolveResult::Bound(v) => Some(v.0),
            ResolveResult::Unbound => None,
            ResolveResult::Unknown(_) => bail!("unbound arXiv XML namespace"),
        };
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                count += 1;
                ensure!(
                    count <= 100_000 && depth < 64,
                    "arXiv Atom node/depth limit exceeded"
                );
                let local = e.local_name();
                let name = local.as_ref();
                if depth == 0 {
                    roots += 1;
                    ensure!(
                        roots == 1 && name == b"feed" && ns == Some(ATOM_NS),
                        "unexpected arXiv Atom namespace"
                    );
                }
                match name {
                    b"feed" | b"entry" | b"id" | b"title" | b"author" | b"name" | b"link"
                    | b"category" | b"published" | b"updated" | b"summary" => {
                        ensure!(ns == Some(ATOM_NS), "foreign arXiv Atom element")
                    }
                    b"totalResults" => {
                        ensure!(ns == Some(OPENSEARCH_NS), "foreign arXiv result count")
                    }
                    b"doi" | b"journal_ref" => {
                        ensure!(ns == Some(ARXIV_NS), "foreign arXiv identity field")
                    }
                    _ => {}
                }
                if matches!(name, b"link" | b"category") {
                    for attribute in e.attributes() {
                        let a = attribute.map_err(|_| anyhow!("invalid arXiv XML attribute"))?;
                        let local = a.key.local_name();
                        if matches!(
                            local.as_ref(),
                            b"href" | b"title" | b"rel" | b"type" | b"term"
                        ) {
                            ensure!(
                                a.key.as_ref() == local.as_ref(),
                                "foreign arXiv Atom attribute"
                            );
                        }
                    }
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
            }
            Event::End(_) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| anyhow!("invalid arXiv XML end"))?;
            }
            Event::DocType(_) => bail!("arXiv XML DTD forbidden"),
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(roots == 1 && depth == 0, "truncated arXiv Atom response");
    Ok(())
}

/// Only exact official arXiv abs/pdf link spellings from the TLS API. Its Atom
/// IDs historically use http; that is accepted as an identity spelling only,
/// never a network destination. All actual download destinations are HTTPS.
fn arxiv_href(raw: &str, prefix: &str, allow_pdf_ext: bool) -> Option<String> {
    let raw = raw.trim();
    if raw.contains('\\')
        || raw.contains('%')
        || raw.contains('?')
        || raw.contains('#')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let rest = raw
        .strip_prefix("https://arxiv.org/")
        .or_else(|| raw.strip_prefix("http://arxiv.org/"))?;
    let id = rest.strip_prefix(prefix)?.strip_prefix('/')?;
    let id = if allow_pdf_ext {
        id.strip_suffix(".pdf").unwrap_or(id)
    } else {
        id
    };
    let normalized = normalize_arxiv(id)?;
    if normalized != id
        || id
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    // Exact canonical URL, no parser normalization/dot-segment surprises.
    let canonical = format!("https://arxiv.org/{prefix}/{id}");
    let url = Url::parse(&canonical).ok()?;
    (url.as_str() == canonical).then(|| id.to_owned())
}

fn arxiv_page(
    query: &LiteratureQuery,
    bytes: &[u8],
    provenance: &SearchProvenance,
) -> Result<SearchPage> {
    let raw = std::str::from_utf8(bytes).map_err(|_| anyhow!("non-UTF-8 arXiv Atom response"))?;
    validate_atom_namespaces(raw)?;
    let root = parse_tree(raw).map_err(|_| anyhow!("invalid arXiv Atom metadata"))?;
    ensure!(root.name == "feed", "unexpected arXiv Atom feed");
    let entries = root.children("entry").collect::<Vec<_>>();
    ensure!(entries.len() <= query.limit, "arXiv result limit exceeded");
    let mut hits = Vec::new();
    let mut seen = BTreeSet::new();
    for entry in entries {
        ensure!(
            entry.children("id").count() <= 1 && entry.children("title").count() <= 1,
            "ambiguous arXiv result identity"
        );
        let Some(raw_id) = entry.child_text("id") else {
            continue;
        };
        // The API reports malformed queries as a 200 Atom error entry.
        ensure!(
            !raw_id.starts_with("http://arxiv.org/api/errors")
                && !raw_id.starts_with("https://arxiv.org/api/errors"),
            "arXiv rejected the search query"
        );
        let Some(id) = arxiv_href(&raw_id, "abs", false) else {
            continue;
        };
        let Some(title) = entry.child_text("title").and_then(|v| text(&v, MAX_TITLE)) else {
            continue;
        };
        let identity = LiteratureIdentity::Arxiv(id.clone());
        if !seen.insert(identity.clone()) {
            continue;
        }
        let mut csl = Map::new();
        csl.insert("title".into(), json!(title));
        csl.insert("type".into(), json!("article"));
        csl.insert("URL".into(), json!(format!("https://arxiv.org/abs/{id}")));
        csl.insert("archive".into(), json!("arXiv"));
        csl.insert("archive_location".into(), json!(id));
        csl.insert("arXiv".into(), json!(id));
        put(
            &mut csl,
            "DOI",
            entry.child_text("doi").as_deref().and_then(normalize_doi),
        );
        if let Some(date) = entry
            .child_text("published")
            .or_else(|| entry.child_text("updated"))
            .as_deref()
            .and_then(date_string)
        {
            csl.insert("issued".into(), date);
        }
        // arXiv explicitly releases descriptive metadata under CC0; keep
        // bounded inert summary, not arbitrary author-supplied links/markup.
        put(
            &mut csl,
            "abstract",
            entry.child_text("summary").and_then(|v| text(&v, 8192)),
        );
        let authors = entry
            .children("author")
            .take(MAX_NAMES)
            .filter_map(|a| a.child_text("name").and_then(|v| text(&v, 512)))
            .map(|name| json!({"literal":name}))
            .collect::<Vec<_>>();
        csl.insert("author".into(), json!(authors));
        let categories = tags(
            entry
                .children("category")
                .filter_map(|n| n.attr("term"))
                .filter(|s| source_id(s, 64))
                .map(str::to_owned),
        );
        let mut record = csl_record(&Value::Object(csl))?;
        record.metadata.tags = categories;
        let versioned = id
            .rsplit_once('v')
            .is_some_and(|(_, v)| v.parse::<u32>().ok().is_some_and(|n| n > 0));
        let base = if versioned {
            id.rsplit_once('v').unwrap().0
        } else {
            &id
        };
        record
            .metadata
            .extra
            .insert("arxiv_base".into(), base.into());
        let pdf = entry
            .children("link")
            .filter(|l| l.attr("title") == Some("pdf") || l.attr("type") == Some("application/pdf"))
            .collect::<Vec<_>>();
        // An explicit exact version is mandatory; an unversioned "latest"
        // locator or conflicting/mismatched link cannot authorize a fetch.
        let public_pdf = if versioned
            && pdf.len() == 1
            && pdf[0].attr("rel") == Some("related")
            && pdf[0].attr("type") == Some("application/pdf")
            && pdf[0]
                .attr("href")
                .and_then(|href| arxiv_href(href, "pdf", true))
                .as_deref()
                == Some(id.as_str())
        {
            Some(PublicPdfEvidence {
                arxiv_id: id.clone(),
                url: format!("https://arxiv.org/pdf/{id}"),
            })
        } else {
            None
        };
        hits.push(hit(record, identity, provenance, public_pdf)?);
    }
    let total = root
        .child_text("totalResults")
        .and_then(|v| v.parse::<u64>().ok());
    Ok(SearchPage { hits, total })
}

pub(crate) fn wos_uid(raw: &str) -> Option<String> {
    let suffix = raw.strip_prefix("WOS:")?;
    (!suffix.is_empty() && suffix.len() <= 48 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| format!("WOS:{suffix}"))
}
pub(crate) fn ieee_number(raw: &str) -> Option<String> {
    if raw.len() > 18 || raw.is_empty() || !raw.bytes().all(|v| v.is_ascii_digit()) { return None; }
    let n = raw.parse::<u64>().ok()?; (n > 0 && n.to_string() == raw).then(|| n.to_string())
}
fn ieee_document_url(id: &str) -> String { format!("https://ieeexplore.ieee.org/document/{id}") }
fn wos_record_url(uid: &str) -> Result<String> {
    let mut url = Url::parse("https://www.webofscience.com/api/gateway")?;
    url.query_pairs_mut().append_pair("GWVersion", "2").append_pair("SrcApp", "").append_pair("SrcAuth", "WosAPI")
        .append_pair("KeyUT", uid).append_pair("DestLinkType", "FullRecord").append_pair("DestApp", "WOS");
    Ok(url.into())
}
fn authenticated_page(query: &LiteratureQuery, value: &Value, provenance: &SearchProvenance) -> Result<SearchPage> {
    let wos = query.provider == SearchProvider::WebOfScience;
    let total=if wos {value["metadata"]["total"].as_u64()} else {value["total_records"].as_u64().or_else(||value["totalfound"].as_u64())};
    let rows = if wos { value.get("hits") } else { value.get("articles") }.and_then(Value::as_array);
    if rows.is_none() && total==Some(0) && (!wos || value["metadata"]["page"].as_u64()==Some(1)) {return Ok(SearchPage{hits:vec![],total});}
    let rows=rows.context("Official literature result list missing")?;
    ensure!(rows.len() <= query.limit && total.is_none_or(|n| n>=rows.len() as u64), "Official literature result limit exceeded");
    if wos { ensure!(value["metadata"]["page"].as_u64() == Some(1), "Unexpected Web of Science response page"); }
    let mut hits = Vec::new(); let mut seen = BTreeSet::new(); let mut seen_ids = BTreeSet::new();
    for row in rows {
        let Some(title) = field(row, "title", MAX_TITLE) else { continue; };
        let id = if wos { row["uid"].as_str().and_then(wos_uid) } else {
            row["article_number"].as_str().and_then(ieee_number).or_else(|| row["article_number"].as_u64().and_then(|n|ieee_number(&n.to_string())))
        };
        let Some(id) = id else { continue; };
        let doi = (if wos { row["identifiers"]["doi"].as_str() } else { row["doi"].as_str() }).and_then(normalize_doi);
        // Exact DOI search is not a title/fuzzy join. Never return an
        // unrelated record when an official service reports multiple hits.
        if let Some(requested)=normalize_doi(query.text()){if doi.as_ref()!=Some(&requested){continue;}}
        let identity = doi.clone().map(LiteratureIdentity::Doi).unwrap_or_else(|| if wos { LiteratureIdentity::WebOfScience(id.clone()) } else { LiteratureIdentity::IeeeXplore(id.clone()) });
        if !seen.insert(identity.clone()) || !seen_ids.insert(id.clone()) { continue; }
        let link = if wos { wos_record_url(&id)? } else { ieee_document_url(&id) };
        let mut csl = Map::new(); csl.insert("title".into(), json!(title));
        let kind = if wos { row["types"].as_array().and_then(|v|v.first()).and_then(Value::as_str) } else { row["content_type"].as_str() };
        let kind = match kind.unwrap_or("") { "Article"|"Review"|"Journals"|"Magazines"|"Early Access" => "article-journal", "Proceedings Paper"|"Conferences" => "paper-conference", "Book"|"Books / ebooks" => "book", "Book Chapter" => "chapter", "Standards" => "standard", _ => "document" };
        csl.insert("type".into(),json!(kind));
        if let Some(d) = &doi { csl.insert("DOI".into(),json!(d)); }
        csl.insert("URL".into(),json!(if let Some(d)=&doi { doi_url(d)? } else { link.clone() }));
        let (source, title_key, year_key, authors, author_key) = if wos { (&row["source"], "sourceTitle", "publishYear", &row["names"]["authors"], "displayName") } else { (row, "publication_title", "publication_year", &row["authors"]["authors"], "full_name") };
        put(&mut csl,"container-title",field(source,title_key,MAX_FIELD));
        let year = source[year_key].as_u64().filter(|y|(1..=9999).contains(y)).map(|y| y.to_string()).or_else(|| source[year_key].as_str().map(str::to_owned));
        if let Some(issued)=year.as_deref().and_then(year_date) { csl.insert("issued".into(),issued); }
        for key in ["volume","issue"] { put(&mut csl,key,field(source,key,MAX_FIELD)); }
        put(&mut csl,"page",if wos {field(&source["pages"],"range",MAX_FIELD)} else {field(source,"start_page",MAX_FIELD)});
        put(&mut csl,"publisher",field(row,"publisher",MAX_FIELD));
        let authors=authors.as_array().into_iter().flatten().take(MAX_NAMES).filter_map(|a|field(a,author_key,512)).map(|literal|json!({"literal":literal})).collect::<Vec<_>>();
        csl.insert("author".into(),json!(authors));
        let mut record=csl_record(&Value::Object(csl))?;
        record.metadata.extra.insert(if wos {"wos_uid"} else {"ieee_article_number"}.into(), id);
        record.metadata.extra.insert("literature_record_url".into(),link);
        let status=if wos {"metadata_only"} else {match row["access_type"].as_str().or_else(||row["accessType"].as_str()) { Some("Open Access") => "publisher_open_access_reported", Some("Ephemera") => "publisher_ephemera_reported", Some("Locked") => "publisher_locked", _ => "unknown" }};
        record.metadata.extra.insert("literature_access_status".into(),status.into());
        hits.push(hit(record,identity,provenance,None)?);
    }
    Ok(SearchPage{hits,total})
}

fn parse_response(query: &LiteratureQuery, bytes: &[u8]) -> Result<SearchPage> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_RESPONSE,
        "literature search response size invalid"
    );
    let provenance = SearchProvenance {
        provider: query.provider,
        endpoint: query.provider.endpoint().into(),
        response_sha256: hex::encode(Sha256::digest(bytes)),
    };
    match query.provider {
        SearchProvider::Crossref | SearchProvider::CrossrefIeee => {
            crossref_page(query, &json_response(bytes)?, &provenance)
        }
        SearchProvider::EuropePmc => epmc_page(query, &json_response(bytes)?, &provenance),
        SearchProvider::Arxiv => arxiv_page(query, bytes, &provenance),
        SearchProvider::WebOfScience | SearchProvider::IeeeXplore => authenticated_page(query, &json_response(bytes)?, &provenance),
    }
}

/// Synthetic fixtures for same-crate acquisition test harness only. It does
/// not exist in production and cannot issue caller-fabricated PDF capabilities.
#[cfg(test)]
pub(crate) fn parse_search_fixture(query: &LiteratureQuery, bytes: &[u8]) -> Result<SearchPage> {
    parse_response(query, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(provider: SearchProvider, limit: usize) -> LiteratureQuery {
        LiteratureQuery::new(provider, "open science", limit).unwrap()
    }

    fn crossref_fixture(member: Option<u64>) -> Vec<u8> {
        let mut row = json!({
            "DOI":"10.1109/LITSHOP.1",
            "title":["Example scientific paper"],
            "type":"proceedings-article",
            "publisher":"Institute of Electrical and Electronics Engineers (IEEE)",
            "author":[{"given":"A.","family":"Example"}],
            "container-title":["Example journal"],
            "issued":{"date-parts":[[2024,2,1]]},
            "subject":["machine learning"],
            "URL":"https://malicious.invalid/?apikey=DO_NOT_RETAIN",
            "link":[{"URL":"https://malicious.invalid/?token=DO_NOT_RETAIN"}],
            "abstract":"DO_NOT_RETAIN",
        });
        if let Some(member) = member {
            row["member"] = json!(member);
        }
        serde_json::to_vec(&json!({
            "status":"ok","message-type":"work-list",
            "message":{"total-results":6789,"items":[row]}
        }))
        .unwrap()
    }

    fn atom(id: &str, pdf: &str) -> String {
        format!(
            r#"<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom" xmlns:opensearch="http://a9.com/-/spec/opensearch/1.1/">
<opensearch:totalResults>20</opensearch:totalResults>
<entry><id>{id}</id><title>Example preprint</title><published>2024-02-01T00:00:00Z</published><summary>Inert descriptive metadata</summary>
<author><name>A. Example</name></author><category term="cs.AI"/><arxiv:doi>10.1234/example</arxiv:doi>
<link title="pdf" type="application/pdf" rel="related" href="{pdf}"/>
</entry></feed>"#
        )
    }

    #[test]
    fn search_query_bounds_exact_origins_and_percent_encoded_values() -> Result<()> {
        for provider in [
            SearchProvider::Crossref,
            SearchProvider::CrossrefIeee,
            SearchProvider::EuropePmc,
            SearchProvider::Arxiv,
        ] {
            let q = LiteratureQuery::new(provider, "term&rows=999&host=https://evil.invalid", 2)?;
            let url = q.url()?;
            assert_eq!(url.scheme(), "https");
            assert_eq!(url.host_str(), Url::parse(provider.endpoint())?.host_str());
            assert_eq!(url.path(), Url::parse(provider.endpoint())?.path());
            assert!(
                url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
            );
            let pairs = url.query_pairs().collect::<Vec<_>>();
            assert!(!pairs
                .iter()
                .any(|(k, v)| k == "host" || (k == "rows" && v == "999")));
            assert!(pairs
                .iter()
                .any(
                    |(k, v)| matches!(k.as_ref(), "rows" | "pageSize" | "max_results") && v == "2"
                ));
        }
        assert!(LiteratureQuery::new(SearchProvider::Crossref, "", 2).is_err());
        assert!(LiteratureQuery::new(SearchProvider::Crossref, "a\n", 2).is_err());
        assert!(
            LiteratureQuery::new(SearchProvider::Crossref, "a".repeat(MAX_QUERY + 1), 2).is_err()
        );
        assert!(LiteratureQuery::new(SearchProvider::Crossref, "term", 0).is_err());
        assert!(
            LiteratureQuery::new(SearchProvider::Crossref, "term", MAX_SEARCH_RESULTS + 1).is_err()
        );
        assert_eq!(
            SearchProvider::CrossrefIeee.endpoint(),
            "https://api.crossref.org/members/263/works"
        );
        Ok(())
    }

    #[test]
    fn crossref_ieee_validates_member_and_preserves_only_bibliographic_fields() -> Result<()> {
        let q = query(SearchProvider::CrossrefIeee, 1);
        let bytes = crossref_fixture(Some(263));
        let result = parse_search_fixture(&q, &bytes)?;
        assert_eq!(result.total, Some(6789));
        assert_eq!(result.hits.len(), 1);
        let h = &result.hits[0];
        assert_eq!(
            h.identity(),
            &LiteratureIdentity::Doi("10.1109/litshop.1".into())
        );
        assert_eq!(
            h.record().metadata.doi.as_deref(),
            Some("10.1109/litshop.1")
        );
        assert_eq!(h.record().metadata.creators, vec!["A. Example"]);
        assert_eq!(
            h.record()
                .metadata
                .extra
                .get("crossref_member")
                .map(String::as_str),
            Some("263")
        );
        assert_eq!(
            h.provenance().response_sha256,
            hex::encode(Sha256::digest(&bytes))
        );
        assert_eq!(
            h.provenance().endpoint,
            SearchProvider::CrossrefIeee.endpoint()
        );
        assert!(h.public_pdf().is_none());
        let saved = serde_json::to_string(h)?;
        assert!(!saved.contains("DO_NOT_RETAIN") && !saved.contains("malicious.invalid"));
        assert!(parse_search_fixture(&q, &crossref_fixture(Some(42))).is_err());
        assert!(parse_search_fixture(&q, &crossref_fixture(None)).is_err());
        assert!(
            parse_search_fixture(&query(SearchProvider::Crossref, 1), &crossref_fixture(None))
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn duplicate_provider_json_keys_and_result_overflow_are_rejected() -> Result<()> {
        let q = query(SearchProvider::CrossrefIeee, 1);
        let raw = String::from_utf8(crossref_fixture(Some(263)))?;
        let duplicate = raw.replace("\"member\":263", "\"member\":1,\"member\":263");
        assert_ne!(raw, duplicate);
        assert!(parse_search_fixture(&q, duplicate.as_bytes()).is_err());
        let mut v: Value = serde_json::from_str(&raw)?;
        let extra = v["message"]["items"][0].clone();
        v["message"]["items"].as_array_mut().unwrap().push(extra);
        assert!(parse_search_fixture(&q, &serde_json::to_vec(&v)?).is_err());
        let page = parse_search_fixture(
            &query(SearchProvider::CrossrefIeee, 2),
            &serde_json::to_vec(&v)?,
        )?;
        assert_eq!(page.hits.len(), 1, "equal DOI only once");
        assert!(parse_search_fixture(&q, &vec![b' '; MAX_RESPONSE + 1]).is_err());
        Ok(())
    }

    #[test]
    fn europe_pmc_identity_and_facts_never_treat_oa_flag_as_arbitrary_url_authority() -> Result<()>
    {
        let q = query(SearchProvider::EuropePmc, 3);
        let raw = serde_json::to_vec(&json!({"hitCount":7,"resultList":{"result":[
            {"source":"MED","id":"123","pmid":"123","pmcid":"PMC456","doi":"10.1234/example","title":"Example medical study",
            "authorString":"A. Example","journalTitle":"Journal","pubYear":"2022","isOpenAccess":"Y",
            "hasPDF":"Y","fullTextUrlList":{"fullTextUrl":[{"url":"https://evil.invalid/?secret=DO_NOT_RETAIN"}]}},
            {"source":"MED","id":"999","pmid":"666","title":"Contradictory identity"},
            {"source":"PPR","id":"PPR123","title":"Example preprint"}
        ]}}))?;
        let page = parse_search_fixture(&q, &raw)?;
        assert_eq!(page.total, Some(7));
        assert_eq!(page.hits.len(), 2);
        assert_eq!(
            page.hits[0].identity(),
            &LiteratureIdentity::Doi("10.1234/example".into())
        );
        assert_eq!(
            page.hits[0]
                .record()
                .metadata
                .extra
                .get("PMID")
                .map(String::as_str),
            Some("123")
        );
        assert_eq!(
            page.hits[0]
                .record()
                .metadata
                .extra
                .get("PMCID")
                .map(String::as_str),
            Some("PMC456")
        );
        assert!(page.hits.iter().all(|hit| hit.public_pdf().is_none()));
        assert_eq!(
            page.hits[1].identity(),
            &LiteratureIdentity::EuropePmc {
                source: "PPR".into(),
                id: "PPR123".into()
            }
        );
        assert!(!serde_json::to_string(&page)?.contains("DO_NOT_RETAIN"));
        Ok(())
    }

    #[test]
    fn arxiv_pdf_evidence_is_exact_versioned_official_identity_not_arbitrary_link() -> Result<()> {
        let q = query(SearchProvider::Arxiv, 1);
        let id = "http://arxiv.org/abs/2401.01234v2";
        let expected = "https://arxiv.org/pdf/2401.01234v2";
        let page = parse_search_fixture(&q, atom(id, expected).as_bytes())?;
        let h = &page.hits[0];
        assert_eq!(h.provider(), SearchProvider::Arxiv);
        assert_eq!(
            h.identity(),
            &LiteratureIdentity::Arxiv("2401.01234v2".into())
        );
        let proof = h.public_pdf().unwrap();
        assert_eq!(proof.arxiv_id(), "2401.01234v2");
        assert_eq!(proof.url(), expected);
        assert_eq!(
            h.record().metadata.extra.get("arXiv").map(String::as_str),
            Some("2401.01234v2")
        );
        for wrong in [
            "https://arxiv.org/pdf/2401.01234v1",
            "https://arxiv.org/pdf/2401.01234",
            "https://arxiv.org.evil.invalid/pdf/2401.01234v2",
            "https://user@arxiv.org/pdf/2401.01234v2",
            "https://arxiv.org/pdf/2401.01234v2?credential=secret",
            "https://arxiv.org/pdf/2401.01234v2#fragment",
            "https://arxiv.org/pdf/../pdf/2401.01234v2",
            "https://arxiv.org/pdf/%32%3401.01234v2",
        ] {
            let page = parse_search_fixture(&q, atom(id, wrong).as_bytes())?;
            assert!(
                page.hits[0].public_pdf().is_none(),
                "unexpected capability for {wrong}"
            );
        }
        let unversioned = atom(
            "https://arxiv.org/abs/2401.01234",
            "https://arxiv.org/pdf/2401.01234",
        );
        assert!(parse_search_fixture(&q, unversioned.as_bytes())?.hits[0]
            .public_pdf()
            .is_none());
        let legacy = atom(
            "http://arxiv.org/abs/hep-th/9901001v2",
            "http://arxiv.org/pdf/hep-th/9901001v2.pdf",
        );
        assert_eq!(
            parse_search_fixture(&q, legacy.as_bytes())?.hits[0]
                .public_pdf()
                .unwrap()
                .url(),
            "https://arxiv.org/pdf/hep-th/9901001v2"
        );
        let foreign =
            atom(id, expected).replace("<link title", "<x:link xmlns:x=\"urn:evil\" title");
        assert!(parse_search_fixture(&q, foreign.as_bytes()).is_err());
        let attribute = atom(id, expected)
            .replace("href=", "x:href=")
            .replace("<link title", "<link xmlns:x=\"urn:evil\" title");
        assert!(parse_search_fixture(&q, attribute.as_bytes()).is_err());
        let duplicate = atom(id, expected).replace(
            "<entry>",
            "<entry><id>http://arxiv.org/abs/2401.01234v1</id>",
        );
        assert!(parse_search_fixture(&q, duplicate.as_bytes()).is_err());
        let dtd = format!(
            "<!DOCTYPE feed [<!ENTITY x SYSTEM \"file:///private/secret\">]>{}",
            atom(id, expected)
        );
        assert!(parse_search_fixture(&q, dtd.as_bytes()).is_err());
        Ok(())
    }

    #[test]
    fn cancellation_before_network_and_explicit_routes() -> Result<()> {
        let cancel = AtomicBool::new(true);
        let error = search_literature(
            &query(SearchProvider::Crossref, 1),
            &ResolvedRoute::direct(),
            &cancel,
        )
        .unwrap_err();
        assert!(error.to_string().contains("cancelled"));
        Ok(())
    }

    /// Test-only route selection. Direct is always the default. A developer
    /// can consciously select the same System route exposed in device settings
    /// without saving/altering any user's proxy configuration or auto-fallback.
    fn test_public_route() -> Result<ResolvedRoute> {
        match std::env::var("LITSHOP_TEST_PUBLIC_ROUTE") {
            Ok(mode) if mode == "system" => {
                ResolvedRoute::from_route(&litshop_network::ProxyRoute::System)
            }
            Ok(mode) if mode == "direct" => Ok(ResolvedRoute::direct()),
            Err(std::env::VarError::NotPresent) => Ok(ResolvedRoute::direct()),
            _ => bail!("invalid explicit public test route"),
        }
    }

    #[test]
    #[ignore = "explicit public-network smoke; one nonsecret query, no downloads"]
    fn real_europe_pmc_public_search() -> Result<()> {
        let query = LiteratureQuery::new(SearchProvider::EuropePmc, "TITLE:\"open science\"", 1)?;
        let page = search_literature(&query, &test_public_route()?, &AtomicBool::new(false))?;
        ensure!(
            !page.hits.is_empty(),
            "public Europe PMC fixture returned no metadata"
        );
        assert!(page.hits[0].public_pdf().is_none());
        eprintln!(
            "Europe PMC actual metadata: {} ({:?})",
            page.hits[0].record().title,
            page.hits[0].identity()
        );
        Ok(())
    }

    #[test]
    #[ignore = "explicit public-network smoke; one nonsecret query, no downloads"]
    fn real_arxiv_public_search() -> Result<()> {
        let page = search_literature(
            &query(SearchProvider::Arxiv, 1),
            &test_public_route()?,
            &AtomicBool::new(false),
        )?;
        ensure!(
            !page.hits.is_empty(),
            "public arXiv fixture returned no metadata"
        );
        assert!(page.hits[0].public_pdf().is_some());
        eprintln!(
            "arXiv actual metadata: {} ({:?})",
            page.hits[0].record().title,
            page.hits[0].identity()
        );
        Ok(())
    }

    #[test]
    #[ignore = "explicit public-network smoke; one nonsecret query, no downloads"]
    fn real_crossref_ieee_public_search() -> Result<()> {
        let query =
            LiteratureQuery::new(SearchProvider::CrossrefIeee, "digital signal processing", 1)?;
        let page = search_literature(&query, &test_public_route()?, &AtomicBool::new(false))?;
        ensure!(
            !page.hits.is_empty(),
            "public Crossref IEEE fixture returned no metadata"
        );
        assert!(page.hits[0].public_pdf().is_none());
        eprintln!(
            "Crossref IEEE actual metadata: {} ({:?})",
            page.hits[0].record().title,
            page.hits[0].identity()
        );
        Ok(())
    }
}

#[cfg(test)]
mod authenticated_provider_tests {
    use super::*;
    #[test]
    fn official_provider_requests_and_normalized_records_without_network() -> Result<()> {
        let key="SYNTHETIC-LITERATURE-KEY-123";
        let client=reqwest::blocking::Client::builder().build()?;
        let w=LiteratureQuery::new(SearchProvider::WebOfScience,"word + 中文",2)?;
        let request=prepare_request(&client,&w,Some(key))?.build().map_err(|_|anyhow!("Fixture request invalid"))?;
        assert_eq!(request.url().host_str(),Some("api.clarivate.com"));
        assert_eq!(request.url().path(),"/apis/wos-starter/v1/documents");
        assert!(!request.url().as_str().contains(key));assert_eq!(request.headers()["x-apikey"].to_str().unwrap(),key);assert!(request.headers()["x-apikey"].is_sensitive());
        let pairs=request.url().query_pairs().collect::<std::collections::BTreeMap<_,_>>();
        assert_eq!(pairs["q"],"TS=(\"word + 中文\")");assert_eq!(pairs["db"],"WOS");
        let data=json!({"metadata":{"page":1,"total":25},"hits":[
            {"uid":"WOS:1234567","title":"Synthetic title", "types":["Article"],"identifiers":{"doi":"10.5000/EXAMPLE"},"names":{"authors":[{"displayName":"A. Example"}]},"source":{"sourceTitle":"Journal", "publishYear":2025},"links":{"record":"https://invalid.test/?apikey=NEVER_RETAIN"}},
            {"uid":"WOS:B1234","title":"Without DOI","source":{"publishYear":2023}}]});
        let page=parse_search_fixture(&w,&serde_json::to_vec(&data)?)?;assert_eq!(page.total,Some(25));assert_eq!(page.hits.len(),2);
        assert_eq!(page.hits[0].identity(),&LiteratureIdentity::Doi("10.5000/example".into()));
        assert_eq!(page.hits[1].identity(),&LiteratureIdentity::WebOfScience("WOS:B1234".into()));
        assert!(!serde_json::to_string(&page)?.contains("NEVER_RETAIN"));
        let i=LiteratureQuery::new(SearchProvider::IeeeXplore,"term&foo=bar",2)?;
        let request=prepare_request(&client,&i,Some(key))?.build().map_err(|_|anyhow!("Fixture request invalid"))?;
        assert_eq!(request.url().host_str(),Some("ieeexploreapi.ieee.org"));assert_eq!(request.url().path(),"/api/v1/search/articles");
        let pairs=request.url().query_pairs().collect::<std::collections::BTreeMap<_,_>>();
        assert_eq!(pairs["querytext"],"term&foo=bar");assert_eq!(pairs["apikey"],key);assert!(!pairs.contains_key("foo"));
        let data=json!({"total_records":2,"articles":[{"article_number":1234,"doi":"10.1109/ABC","title":"Verified synthetic article","authors":{"authors":[{"full_name":"Example Name"}]},"publication_year":2020,"content_type":"Journals","access_type":"Open Access","pdf_url":"https://invalid.test/file.pdf?token=NEVER_RETAIN"},
            {"article_number":"2345","title":"Locked example","accessType":"Locked"}]});
        let page=parse_search_fixture(&i,&serde_json::to_vec(&data)?)?;assert_eq!(page.hits.len(),2);
        assert_eq!(page.hits[0].record().metadata.extra["literature_access_status"],"publisher_open_access_reported");assert!(page.hits[0].public_pdf().is_none());
        assert_eq!(page.hits[1].identity(),&LiteratureIdentity::IeeeXplore("2345".into()));assert_eq!(page.hits[1].record().metadata.url.as_deref(),Some("https://ieeexplore.ieee.org/document/2345"));
        assert!(!serde_json::to_string(&page)?.contains("NEVER_RETAIN"));
        let handoff=crate::provider_handoff::IeeeResultHandoff::prepare(&page.hits[0])?;assert_eq!(handoff.url(),"https://ieeexplore.ieee.org/document/1234");
        let wdoi=LiteratureQuery::new(SearchProvider::WebOfScience,"https://doi.org/10.1109/ABC",1)?;
        assert_eq!(wdoi.url()?.query_pairs().find(|(k,_)|k=="q").unwrap().1,"DO=(\"10.1109/abc\")");
        let idoi=LiteratureQuery::new(SearchProvider::IeeeXplore,"10.1109/ABC",2)?;
        assert_eq!(idoi.url()?.query_pairs().find(|(k,_)|k=="doi").unwrap().1,"10.1109/abc");
        assert_eq!(parse_search_fixture(&idoi,&serde_json::to_vec(&data)?)?.hits.len(),1);
        assert!(prepare_request(&client,&i,None).is_err());assert!(search_literature(&w,&ResolvedRoute::direct(),&AtomicBool::new(false)).is_err());
        assert!(parse_search_fixture(&i,br#"{"articles":[],"articles":[]}"#).is_err());
        Ok(())
    }
}
