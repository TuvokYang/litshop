//! Native document citation API backed by the maintained Hayagriva CSL engine.
//! Render document clusters together so numbering, citation order, bibliography
//! sorting, disambiguation and note-position rules share one processor state.
use anyhow::{anyhow, bail, ensure, Context, Result};
use hayagriva::{
    archive,
    citationberg::{
        self, json::Item, taxonomy::Locator, IndependentStyle, LocaleCode, LocaleFile, Style,
    },
    BibliographyDriver, BibliographyRequest, CitationItem, CitationRequest as DriverRequest,
    CitePurpose, ElemChild, ElemChildren, Formatted, LocatorPayload, SpecificLocator,
};
use litshop_core::{
    identifier::{normalize_arxiv, normalize_doi, normalize_isbn, normalize_pmid},
    Library, LibraryReader, UnitManifest,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

mod fields;
pub use fields::{
    apply_bibliographic_field_overrides, bibliographic_field_value, bibliographic_field_values,
    BibliographicField,
};

pub const API_VERSION: u32 = 1;
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CitationRequest {
    pub api_version: u32,
    pub document_id: String,
    pub document_revision: u64,
    /// Bundled style identifier, e.g. `apa`, `ieee`, `chicago-author-date`.
    pub style: String,
    /// Optional independent or dependent CSL XML supplied by user. No remote style fetching.
    pub style_xml: Option<String>,
    /// Exact locally supplied independent parent for a dependent style.
    pub parent_style_xml: Option<String>,
    pub locale: Option<String>,
    /// Optional custom CSL locale XML files.
    pub locale_xml: Vec<String>,
    pub clusters: Vec<CitationCluster>,
    /// Include additional uncited items in bibliography.
    pub bibliography_only: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CitationCluster {
    pub id: String,
    pub items: Vec<CitationItemRequest>,
    pub prefix: String,
    pub suffix: String,
    pub note_number: Option<usize>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CitationItemRequest {
    pub unit_id: String,
    pub locator: Option<String>,
    pub label: Option<String>,
    pub purpose: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormattedText {
    pub plain: String,
    pub html: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClusterOutput {
    pub id: String,
    pub note_number: Option<usize>,
    pub text: FormattedText,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BibliographyEntry {
    pub unit_id: String,
    pub text: FormattedText,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CitationOutput {
    pub api_version: u32,
    pub document_id: String,
    pub document_revision: u64,
    pub style: String,
    pub locale: Option<String>,
    pub clusters: Vec<ClusterOutput>,
    pub bibliography: Vec<BibliographyEntry>,
    pub hanging_indent: bool,
    pub line_spacing: i16,
    pub entry_spacing: i16,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub unit_revisions: BTreeMap<String, u64>,
}

pub fn list_styles() -> Vec<String> {
    archive::ArchivedStyle::all()
        .iter()
        .flat_map(|s| s.names())
        .map(|s| (*s).to_owned())
        .collect()
}
/// Actual bundled independent style identity/title, without exposing CSL XML,
/// external files or network resolution. Callers select their own approved
/// subset; styles without a bibliography are not Quick Copy candidates.
pub fn bundled_bibliography_style(name:&str)->Option<(String,String)> {
    let archived=archive::ArchivedStyle::by_name(name)?;
    match archived.get(){
        Style::Independent(style) if style.bibliography.is_some()=>Some((style.info.id,style.info.title.value)),
        _=>None,
    }
}

fn style(request: &CitationRequest) -> Result<IndependentStyle> {
    let requested = if let Some(xml) = &request.style_xml {
        ensure!(xml.len() <= 4 * 1024 * 1024, "CSL style exceeds 4 MiB");
        Style::from_xml(xml).map_err(|e| anyhow!("CSL style invalid: {e}"))?
    } else {
        let id = if request.style.trim().is_empty() {
            "apa"
        } else {
            &request.style
        };
        archive::ArchivedStyle::by_name(id)
            .ok_or_else(|| anyhow!("unknown bundled style {id}"))?
            .get()
    };
    match requested {
        Style::Independent(s) => {
            ensure!(
                request.parent_style_xml.is_none(),
                "independent style cannot have a supplied parent"
            );
            Ok(s)
        }
        Style::Dependent(s) => {
            let parent_id = s.parent_link.href.as_str();
            let mut parent = if let Some(xml) = &request.parent_style_xml {
                ensure!(xml.len() <= 4 * 1024 * 1024, "CSL parent exceeds 4 MiB");
                IndependentStyle::from_xml(xml)
                    .map_err(|e| anyhow!("independent parent CSL invalid: {e}"))?
            } else {
                // Only resolve bundled IDs, never fetch arbitrary URLs or files.
                // Exact semantic ID avoids accepting an unrelated style with the
                // same trailing slug at another host.
                let slug = parent_id.rsplit('/').next().unwrap_or_default();
                archive::ArchivedStyle::by_name(slug)
                    .and_then(|a| match a.get() {
                        Style::Independent(i) if i.info.id == parent_id => Some(i),
                        _ => None,
                    })
                    .ok_or_else(|| anyhow!("dependent CSL parent not bundled; supply the exact independent parent locally"))?
            };
            ensure!(
                parent.info.id == parent_id,
                "CSL parent ID does not match dependent style"
            );
            if let Some(locale) = s.default_locale {
                parent.default_locale = Some(locale);
            }
            Ok(parent)
        }
    }
}

fn normalize_type(t: &str) -> &str {
    match t {
        "journalArticle" | "article-journal" => "article-journal",
        "magazineArticle" | "article-magazine" => "article-magazine",
        "newspaperArticle" | "article-newspaper" => "article-newspaper",
        "book" => "book",
        "bookSection" | "chapter" => "chapter",
        "conferencePaper" | "paper-conference" => "paper-conference",
        "thesis" => "thesis",
        "report" => "report",
        "webpage" | "webPage" => "webpage",
        "blogPost" | "post-weblog" => "post-weblog",
        "forumPost" | "post" => "post",
        "artwork" | "graphic" => "graphic",
        "bill" => "bill",
        "hearing" => "hearing",
        "podcast" | "radioBroadcast" | "tvBroadcast" | "broadcast" => "broadcast",
        "standard" => "standard",
        "dataset" => "dataset",
        "patent" => "patent",
        "film" | "videoRecording" | "motion_picture" => "motion_picture",
        "audioRecording" | "song" => "song",
        "software" | "computerProgram" => "software",
        "manuscript" => "manuscript",
        "article" | "preprint" => "article",
        "speech" | "presentation" => "speech",
        "legal_case" | "case" => "legal_case",
        "legislation" | "statute" => "legislation",
        "map" => "map",
        "entry" | "dictionaryEntry" | "entry-dictionary" => "entry-dictionary",
        "encyclopediaArticle" | "entry-encyclopedia" => "entry-encyclopedia",
        "interview" => "interview",
        "personal_communication" | "letter" | "email" | "instantMessage" => {
            "personal_communication"
        }
        "review" => "review",
        "review-book" => "review-book",
        "event" => "event",
        "classic" | "collection" | "figure" | "musical_score" | "pamphlet" | "performance"
        | "periodical" | "regulation" | "treaty" => t,
        _ => "document",
    }
}
/// Parse an entire calendar endpoint; never infer a date from a numeric
/// prefix followed by malformed, partial or unrecognized trailing text.
fn date_endpoint(s: &str) -> Option<Vec<i32>> {
    if s.len() > 64 {
        return None;
    }
    let parts: Vec<&str> = s.trim().split('-').collect();
    if !(1..=3).contains(&parts.len())
        || parts[0].len() != 4
        || parts.iter().skip(1).any(|p| !(1..=2).contains(&p.len()))
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let values: Vec<i32> = parts
        .iter()
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    valid_calendar_parts(&values).then_some(values)
}
fn valid_calendar_parts(parts: &[i32]) -> bool {
    if !(1..=3).contains(&parts.len()) || !(1..=9999).contains(&parts[0]) {
        return false;
    }
    let year = parts[0];
    if let Some(&month) = parts.get(1) {
        if !(1..=12).contains(&month) {
            return false;
        }
        if let Some(&day) = parts.get(2) {
            let limit = match month {
                2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if !(1..=limit).contains(&day) {
                return false;
            }
        }
    }
    true
}
fn ordered_date_parts(start: &[i32], end: &[i32]) -> bool {
    start
        .iter()
        .zip(end)
        .find_map(|(a, b)| (a != b).then_some(a < b))
        .unwrap_or(true)
}
fn single_date_endpoint(s: &str) -> Option<Vec<i32>> {
    if s.contains('/') && !s.contains('-') {
        // Legacy/RIS convention for complete slash calendar components.
        // A four-digit second component is an interval, not a month.
        date_endpoint(&s.replace('/', "-"))
    } else {
        date_endpoint(s)
    }
}
/// Recognize the bounded EDTF forms which CSL cannot express faithfully:
/// uncertain, unspecified digit, open interval, or qualified interval.
/// Preserve as literal for export, but never turn them into exact dates.
fn unsupported_edtf(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_digit() || matches!(b, b'X' | b'x' | b'-' | b'/' | b'.' | b'?' | b'%' | b'~')
        })
        && (s.contains(['?', '%', 'X', 'x'])
            || s.starts_with('/')
            || s.ends_with('/')
            || s.contains("..")
            || s.contains('/')
                && s.contains('~')
                && !s
                    .strip_suffix('~')
                    .is_some_and(|base| single_date_endpoint(base).is_some()))
}
fn strict_date_endpoint(s: &str) -> Option<Vec<i32>> {
    let d = date_endpoint(s)?;
    let expected = match d.as_slice() {
        [y] => format!("{y:04}"),
        [y, m] => format!("{y:04}-{m:02}"),
        [y, m, d] => format!("{y:04}-{m:02}-{d:02}"),
        _ => return None,
    };
    (expected == s).then_some(d)
}
fn date_parts(s: &str) -> Option<Value> {
    let s = s.trim();
    if s.len() > 128 {
        return None;
    }
    if unsupported_edtf(s) {
        return None;
    }
    if let Some(raw) = s.strip_suffix('~') {
        let d = single_date_endpoint(raw)?;
        return Some(json!({"date-parts":[d],"circa":true}));
    }
    if let Some(d) = single_date_endpoint(s) {
        return Some(json!({"date-parts":[d]}));
    }
    if let Some((start, end)) = s.split_once('/') {
        let start = date_endpoint(start)?;
        let end = date_endpoint(end)?;
        if !ordered_date_parts(&start, &end) {
            return None;
        }
        return Some(json!({"date-parts":[start,end]}));
    }
    None
}
/// Derive a CSL type/date only from the explicitly visible current native
/// value. Scoped integrations must not inherit arbitrary source CSL metadata.
pub fn visible_csl_type(native:&str)->&str { normalize_type(native) }
pub fn visible_csl_date(native:&str)->Value {
    date_parts(native).unwrap_or_else(||json!({"literal":native}))
}
/// Mirror the capture boundary's native date display. Retain the exact
/// original CSL range, uncertainty, season and literal when unchanged.
fn source_date_display(issued: &Value) -> Option<String> {
    let format_endpoint = |p: &Value| -> Option<String> {
        let p = p.as_array()?;
        let y = p.first()?.as_i64()?;
        let m = p.get(1).and_then(Value::as_u64);
        let d = p.get(2).and_then(Value::as_u64);
        Some(match (m, d) {
            (Some(m), Some(d)) => format!("{y:04}-{m:02}-{d:02}"),
            (Some(m), None) => format!("{y:04}-{m:02}"),
            _ => format!("{y:04}"),
        })
    };
    if let Some(parts) = issued.get("date-parts").and_then(Value::as_array) {
        if (1..=2).contains(&parts.len()) {
            if let Some(endpoints) = parts
                .iter()
                .map(format_endpoint)
                .collect::<Option<Vec<_>>>()
            {
                return Some(endpoints.join("/"));
            }
        }
    }
    issued
        .get("literal")
        .and_then(Value::as_str)
        .or_else(|| issued.get("raw").and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn author(s: &str) -> Value {
    if let Some((family, given)) = s.split_once(',') {
        return json!({"family":family.trim(),"given":given.trim()});
    }
    if let Some((given, family)) = s.trim().rsplit_once(' ') {
        json!({"family":family,"given":given})
    } else {
        json!({"literal":s.trim()})
    }
}
fn source_creators(m: &UnitManifest) -> Option<Vec<Value>> {
    for key in ["zotero_metadata", "translator_structured"] {
        if let Some(a) = m
            .metadata
            .extra
            .get(key)
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| v.get("creators").and_then(Value::as_array).cloned())
        {
            return Some(a);
        }
    }
    None
}
fn structured_display(m: &UnitManifest) -> Option<Vec<String>> {
    source_creators(m).map(|cs| {
        cs.iter()
            .map(|c| {
                format!(
                    "{} {}",
                    c["given"].as_str().unwrap_or(""),
                    c["family"].as_str().unwrap_or("")
                )
                .trim()
                .to_owned()
            })
            .filter(|s| !s.is_empty())
            .collect()
    })
}
/// CSL creator role projection. The exact Zotero role remains in native
/// migration metadata; only semantically corresponding CSL roles map here.
fn csl_creator_role(role: &str) -> Option<&'static str> {
    Some(match role {
        "author" | "inventor" | "artist" | "programmer" | "cartographer" | "interviewee"
        | "presenter" | "sponsor" | "cosponsor" | "creator" | "" => "author",
        "bookAuthor" => "container-author",
        "editor" => "editor",
        "seriesEditor" => "collection-editor",
        "translator" => "translator",
        "director" => "director",
        "composer" => "composer",
        "interviewer" => "interviewer",
        "contributor" => "contributor",
        "recipient" => "recipient",
        "reviewedAuthor" => "reviewed-author",
        "originalCreator" => "original-author",
        "performer" | "castMember" => "performer",
        "producer" => "producer",
        "scriptwriter" => "script-writer",
        "host" | "podcaster" => "host",
        "guest" => "guest",
        "narrator" => "narrator",
        "executiveProducer" => "executive-producer",
        "seriesCreator" => "series-creator",
        "chair" => "chair",
        "organizer" => "organizer",
        _ => return None,
    })
}
/// Date evidence may be malformed, but only known scalar calendar data may
/// cross a portable bibliography boundary. Arbitrary nested source objects
/// or opaque strings embedded as calendar components remain solely in native
/// csl_json provenance. A malformed sentinel is not valid render input.
fn portable_source_date(value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return value
            .as_str()
            .filter(|s| s.len() <= 4096)
            .map_or_else(|| json!({"date-parts":[]}), |s| json!({"literal":s}));
    };
    let mut known = Map::new();
    for (key, value) in obj {
        let scalar = |v: &Value, limit| {
            v.is_null()
                || v.is_boolean()
                || v.is_number()
                || v.as_str().is_some_and(|s| s.len() <= limit)
        };
        let safe = match key.as_str() {
            "date-parts" => {
                let parts = value.as_array().filter(|a| a.len() <= 16).map(|a| {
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
                });
                parts
                    .flatten()
                    .map(Value::Array)
                    .unwrap_or_else(|| json!([]))
            }
            "raw" | "literal" => {
                if value.as_str().is_some_and(|s| s.len() <= 4096) {
                    value.clone()
                } else {
                    Value::Null
                }
            }
            "season" | "circa" => {
                if scalar(value, 32) {
                    value.clone()
                } else {
                    Value::Null
                }
            }
            _ => continue,
        };
        known.insert(key.clone(), safe);
    }
    Value::Object(known)
}
fn source_csl(m: &UnitManifest) -> Map<String, Value> {
    let mut map = Map::new();
    if let Some(raw) = m
        .metadata
        .extra
        .get("csl_json")
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned())
    {
        // Keep only known CSL values, not arbitrary raw resolver payloads.
        for (key, value) in raw {
            let names = matches!(
                key.as_str(),
                "author"
                    | "editor"
                    | "translator"
                    | "recipient"
                    | "director"
                    | "composer"
                    | "container-author"
                    | "collection-editor"
                    | "original-author"
                    | "interviewer"
                    | "illustrator"
                    | "contributor"
                    | "chair"
                    | "reviewed-author"
                    | "compiler"
                    | "curator"
                    | "editorial-director"
                    | "editor-translator"
                    | "executive-producer"
                    | "guest"
                    | "host"
                    | "narrator"
                    | "organizer"
                    | "performer"
                    | "producer"
                    | "script-writer"
                    | "series-creator"
            );
            let date = matches!(
                key.as_str(),
                "issued" | "accessed" | "submitted" | "event-date" | "original-date"
            );
            let simple = (value.is_string() || value.as_i64().is_some())
                && matches!(
                    key.as_str(),
                    "id" | "type"
                        | "title"
                        | "title-short"
                        | "container-title"
                        | "container-title-short"
                        | "collection-title"
                        | "collection-number"
                        | "volume"
                        | "issue"
                        | "number"
                        | "edition"
                        | "page"
                        | "page-first"
                        | "number-of-pages"
                        | "number-of-volumes"
                        | "dimensions"
                        | "source"
                        | "call-number"
                        | "references"
                        | "part-title"
                        | "part-number"
                        | "scale"
                        | "publisher"
                        | "publisher-place"
                        | "event-title"
                        | "event-place"
                        | "genre"
                        | "medium"
                        | "DOI"
                        | "ISBN"
                        | "ISSN"
                        | "PMID"
                        | "PMCID"
                        | "URL"
                        | "language"
                        | "archive"
                        | "archive_location"
                        | "archive-place"
                        | "status"
                        | "original-title"
                        | "original-publisher"
                        | "original-publisher-place"
                        | "jurisdiction"
                        | "authority"
                        | "section"
                        | "version"
                        | "citation-key"
                        | "abstract"
                );
            if date {
                // Keep known source date fields as inert provenance even if
                // malformed. Do not deserialize an unchecked raw date here:
                // upstream FixedDate parsing may truncate a suffix or panic
                // on zero components. Document rendering validates first.
                map.insert(key, portable_source_date(&value));
            } else if simple || names {
                let test = json!({"field":value.clone()});
                if serde_json::from_value::<Item>(test).is_ok() {
                    map.insert(key, value);
                }
            }
        }
    }
    // Preserve migrated and translator-supplied role/structured names only
    // while the native display list still matches the source. An editor must
    // not become an author simply because the native search indexes both.
    if let Some(creators) = source_creators(m) {
        let display = creators
            .iter()
            .map(|c| {
                format!(
                    "{} {}",
                    c["given"].as_str().unwrap_or(""),
                    c["family"].as_str().unwrap_or("")
                )
                .trim()
                .to_owned()
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let source_authors = creators
            .iter()
            .filter(|c| csl_creator_role(c["role"].as_str().unwrap_or("author")) == Some("author"))
            .map(|c| {
                format!(
                    "{} {}",
                    c["given"].as_str().unwrap_or(""),
                    c["family"].as_str().unwrap_or("")
                )
                .trim()
                .to_owned()
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        if display == m.metadata.creators || source_authors == m.metadata.creators {
            let mut roles: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
            for c in creators {
                let Some(role) = csl_creator_role(c["role"].as_str().unwrap_or("author")) else {
                    continue;
                };
                let family = c["family"].as_str().unwrap_or("");
                let given = c["given"].as_str().unwrap_or("");
                let literal = c["literal_name"]
                    .as_bool()
                    .or_else(|| c["literal"].as_bool())
                    .unwrap_or(false);
                let name = if literal {
                    json!({"literal":format!("{given} {family}").trim()})
                } else {
                    json!({"family":family,"given":given})
                };
                roles.entry(role).or_default().push(name);
            }
            for (k, v) in roles {
                map.insert(k.to_owned(), json!(v));
            }
        }
    }
    map
}
/// Export stable native item identity and CSL JSON-projection; no source cloud
/// account, secret config, attachment path, or entire raw migration metadata.
fn csl_author_display(author: &Value, full: bool) -> String {
    if let Some(s) = author
        .get("literal")
        .and_then(Value::as_str)
        .or_else(|| author.as_str())
    {
        return s.to_owned();
    }
    let keys: &[&str] = if full {
        &[
            "given",
            "dropping-particle",
            "non-dropping-particle",
            "family",
        ]
    } else {
        &["given", "family"]
    };
    let mut name = keys
        .iter()
        .filter_map(|key| author.get(key).and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();
    if full {
        if let Some(suffix) = author
            .get("suffix")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            if !name.is_empty() {
                name.push_str(", ");
            }
            name.push_str(suffix);
        }
    }
    name
}
fn zotero_value<'a>(
    md: &'a litshop_core::Metadata,
    aliases: &BTreeMap<String, String>,
    base: &str,
) -> Option<&'a str> {
    md.extra
        .get(base)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            aliases
                .get(base)
                .and_then(|k| md.extra.get(k))
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
        })
}
fn zotero_aliases(md: &litshop_core::Metadata) -> BTreeMap<String, String> {
    if md.extra.get("zotero_base_type").map(String::as_str) != md.item_type.as_deref() {
        return BTreeMap::new();
    }
    md.extra
        .get("zotero_base_fields")
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_default()
}
/// Zotero's normalized date prefix (YYYY-MM-DD plus original display text)
/// uses zero for unspecified month/day. Retain original string in native
/// metadata; reject ambiguous/uncertain text as literal rather than inventing
/// an exact date. Plain ISO dates/closed intervals retain actual precision.
fn zotero_date_value(raw: &str) -> Value {
    let value = raw.trim();
    if unsupported_edtf(value) {
        return json!({"literal":raw});
    }
    if let Some(d) = date_parts(value) {
        return d;
    }
    if value.contains('/') {
        return json!({"literal":raw});
    }
    if let Some(prefix) = value.get(..10).filter(|s| {
        s.as_bytes().get(4) == Some(&b'-')
            && s.as_bytes().get(7) == Some(&b'-')
            && s.bytes()
                .enumerate()
                .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit())
    }) {
        let rest = value.get(10..).unwrap_or("");
        let lower = rest.to_ascii_lowercase();
        let source_year = prefix[..4].parse::<i32>().unwrap_or(0);
        let different_year = rest.split(|c: char| !c.is_ascii_digit()).any(|part| {
            part.len() == 4
                && part
                    .parse::<i32>()
                    .is_ok_and(|y| (1000..=9999).contains(&y) && y != source_year)
        });
        let ambiguous = lower.contains(['?', '~', '–', '—'])
            || different_year
            || lower
                .split_whitespace()
                .any(|word| matches!(word, "c." | "ca" | "to"))
            || [
                "circa",
                "ca.",
                "approx",
                "before",
                "after",
                "uncertain",
                "unknown",
                "maybe",
                "n.d.",
                "spring",
                "summer",
                "autumn",
                "winter",
                " fall ",
            ]
            .iter()
            .any(|needle| lower.contains(needle));
        if !ambiguous && (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('T')) {
            let y = prefix.get(..4).unwrap().parse::<i32>().unwrap_or(0);
            let m = prefix.get(5..7).unwrap().parse::<i32>().unwrap_or(0);
            let d = prefix.get(8..10).unwrap().parse::<i32>().unwrap_or(0);
            if (1..=9999).contains(&y) {
                if m == 0 && d == 0 {
                    return json!({"date-parts":[[y]]});
                }
                if (1..=12).contains(&m) && d == 0 {
                    return json!({"date-parts":[[y,m]]});
                }
                if let Some(parts) = strict_date_endpoint(prefix) {
                    return json!({"date-parts":[parts]});
                }
            }
        }
    }
    json!({"literal":raw})
}
/// Select the same native publication authority for both reading and editing.
fn publication_projection(
    md: &litshop_core::Metadata,
    raw: &Map<String, Value>,
) -> (&'static str, bool) {
    let projected = if md.extra.contains_key("zotero_source")
        && md.extra.get("zotero_base_type").map(String::as_str) == md.item_type.as_deref()
    {
        match md
            .extra
            .get("zotero_native_publication_field")
            .map(String::as_str)
        {
            Some("publisher") => Some("publisher"),
            Some("container-title") => Some("container-title"),
            _ => None,
        }
    } else {
        None
    };
    let has = |key| {
        raw.get(key)
            .is_some_and(|v| v.is_string() || v.as_i64().is_some())
    };
    let known = projected.is_some() || has("container-title") || has("publisher");
    let ty = normalize_type(
        md.item_type
            .as_deref()
            .or_else(|| raw.get("type").and_then(Value::as_str))
            .unwrap_or("document"),
    );
    let field = projected.unwrap_or_else(|| {
        if has("container-title") {
            "container-title"
        } else if has("publisher") || ty == "book" {
            "publisher"
        } else {
            "container-title"
        }
    });
    (field, known)
}

pub fn unit_to_csl(m: &UnitManifest) -> Value {
    let md = &m.metadata;
    let imported_zotero = md.extra.contains_key("zotero_source");
    let aliases = zotero_aliases(md);
    let mut map = source_csl(m);
    map.insert("id".into(), json!(m.id));
    map.insert("title".into(), json!(m.title));
    map.insert(
        "type".into(),
        json!(normalize_type(
            md.item_type
                .as_deref()
                .or_else(|| map.get("type").and_then(Value::as_str))
                .unwrap_or("document")
        )),
    );
    // Prefer explicitly stored structured creator names if still consistent with
    // native display list, otherwise use native edits rather than stale source.
    let structured_matches = map
        .get("author")
        .and_then(Value::as_array)
        .map(|authors| {
            // Accept the exact current richer display and the legacy display
            // from earlier native versions, until the user edits the list.
            [true, false].into_iter().any(|full| {
                authors
                    .iter()
                    .map(|a| csl_author_display(a, full))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    == md.creators
            })
        })
        .unwrap_or(false)
        || structured_display(m).as_ref() == Some(&md.creators);
    if !structured_matches && !md.creators.is_empty() {
        map.insert(
            "author".into(),
            json!(md.creators.iter().map(|s| author(s)).collect::<Vec<_>>()),
        );
    }
    if md.creators.is_empty() && !structured_matches {
        map.remove("author");
    }
    // Native edits override stale source values; the transfer formats carry
    // current keywords and abstract without exposing nonbibliographic metadata.
    map.remove("keyword");
    if !md.tags.is_empty() {
        map.insert("keyword".into(), json!(md.tags.join("; ")));
    }
    map.remove("abstract");
    if let Some(text) = &md.abstract_text {
        map.insert("abstract".into(), json!(text));
    }
    map.remove("citation-key");
    if let Some(key) = md.extra.get("citationKey").filter(|s| {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
    }) {
        map.insert("citation-key".into(), json!(key));
    }
    map.remove("DOI");
    if let Some(doi) = md.doi.as_deref().and_then(normalize_doi) {
        map.insert("DOI".into(), json!(doi));
    }
    map.remove("URL");
    if let Some(url) = &md.url {
        map.insert("URL".into(), json!(url));
    }
    let raw_date = map.remove("issued");
    if let Some(date) = &md.date {
        if let Some(raw) = raw_date.filter(|raw| {
            // New capture/import records explicitly bind the displayed
            // native date to the original CSL value. Older records retain
            // their legacy equivalent-display behavior for compatibility.
            md.extra
                .get("lit_source_date_display_v1")
                .map(String::as_str)
                .map_or_else(
                    || source_date_display(raw).as_deref() == Some(date.as_str()),
                    |expected| expected == date,
                )
        }) {
            map.insert("issued".into(), raw);
        } else if imported_zotero && zotero_value(md, &aliases, "date") == Some(date.as_str()) {
            // Zotero's normalized zero-date prefix is a migration convention,
            // not a grammar for subsequent manual edits. Use it only while
            // the native date still equals the preserved exact source field.
            if !date.trim().is_empty() {
                map.insert("issued".into(), zotero_date_value(date));
            }
        } else if let Some(d) = date_parts(date) {
            map.insert("issued".into(), d);
        } else if !date.trim().is_empty() {
            map.insert("issued".into(), json!({"literal":date}));
        }
    }
    // Capture projects container-title when present, otherwise publisher.
    // Choose that same source field; a native edit or clear must not be
    // silently replaced by stale raw CSL or the duplicate source publisher.
    let (publication_field, raw_publication_known) = publication_projection(md, &map);
    map.remove(publication_field);
    if let Some(p) = &md.publication {
        map.insert(publication_field.into(), json!(p));
    }
    for (src, dst) in [
        ("volume", "volume"),
        ("issue", "issue"),
        ("pages", "page"),
        ("page", "page"),
        ("ISBN", "ISBN"),
        ("ISSN", "ISSN"),
        ("publisher", "publisher"),
        ("place", "publisher-place"),
        ("edition", "edition"),
        ("language", "language"),
        ("archive", "archive"),
        ("archiveLocation", "archive_location"),
        ("PMID", "PMID"),
        ("shortTitle", "title-short"),
        ("journalAbbreviation", "container-title-short"),
    ] {
        if dst != publication_field || md.publication.is_none() && !raw_publication_known {
            if let Some(v) = md.extra.get(src) {
                map.insert(dst.into(), json!(v));
            }
        }
    }
    if imported_zotero {
        // Use schema-declared canonical base fields, not guesses based on
        // similar names. Preserve direct native extra edits and suppress the
        // authoritative native publication field when explicitly cleared.
        for (base, dst) in [
            ("publisher", "publisher"),
            ("place", "publisher-place"),
            ("authority", "authority"),
            ("number", "number"),
            ("volume", "volume"),
            ("pages", "page"),
            ("medium", "medium"),
            ("type", "genre"),
            ("status", "status"),
        ] {
            if (dst != publication_field || !raw_publication_known && md.publication.is_none())
                && !map.contains_key(dst)
            {
                if let Some(v) = zotero_value(md, &aliases, base) {
                    map.insert(dst.into(), json!(v));
                }
            }
        }
        let kind = md.item_type.as_deref().unwrap_or("");
        let mapping = [
            ("shortTitle", "title-short"),
            ("journalAbbreviation", "container-title-short"),
            ("series", "collection-title"),
            ("seriesNumber", "collection-number"),
            ("numPages", "number-of-pages"),
            ("numberOfVolumes", "number-of-volumes"),
            ("versionNumber", "version"),
            ("section", "section"),
            ("libraryCatalog", "source"),
            ("callNumber", "call-number"),
            ("runningTime", "dimensions"),
            ("artworkSize", "dimensions"),
            ("partNumber", "part-number"),
            ("partTitle", "part-title"),
            ("scale", "scale"),
            ("conferenceName", "event-title"),
            ("meetingName", "event-title"),
            ("eventPlace", "event-place"),
        ];
        for (src, dst) in mapping {
            if !map.contains_key(dst) {
                if let Some(v) = md.extra.get(src).filter(|v| !v.trim().is_empty()) {
                    map.insert(dst.into(), json!(v));
                }
            }
        }
        if !matches!(kind, "audioRecording" | "podcast") && !map.contains_key("collection-title") {
            if let Some(v) = md.extra.get("seriesTitle").filter(|v| !v.trim().is_empty()) {
                map.insert("collection-title".into(), json!(v));
            }
        }
        if kind == "presentation" {
            if let Some(p) = map.remove("publisher-place") {
                map.entry("event-place").or_insert(p);
            }
        }
        if matches!(kind, "case" | "bill" | "statute" | "hearing") {
            if let Some(v) = md.extra.get("history").filter(|v| !v.trim().is_empty()) {
                map.entry("references").or_insert(json!(v));
            }
        }
        if kind == "patent" {
            if let Some(v) = md.extra.get("country").filter(|v| !v.trim().is_empty()) {
                map.entry("jurisdiction").or_insert(json!(v));
            }
            if let Some(v) = md.extra.get("filingDate").filter(|v| !v.trim().is_empty()) {
                map.entry("submitted")
                    .or_insert_with(|| zotero_date_value(v));
            }
        }
        if let Some(v) = zotero_value(md, &aliases, "originalDate") {
            map.entry("original-date")
                .or_insert_with(|| zotero_date_value(v));
        }
        if let Some(v) = md.extra.get("accessDate").filter(|v| !v.trim().is_empty()) {
            map.entry("accessed")
                .or_insert_with(|| zotero_date_value(v));
        }
    }
    // Identifier fields in imported raw CSL may be invalid or stale. Only
    // canonical native identifiers enter the citation processor.
    let isbn = md.extra.get("ISBN").and_then(|s| normalize_isbn(s));
    map.remove("ISBN");
    if let Some(v) = isbn {
        map.insert("ISBN".into(), json!(v));
    }
    let pmid = md.extra.get("PMID").and_then(|s| normalize_pmid(s));
    map.remove("PMID");
    if let Some(v) = pmid {
        map.insert("PMID".into(), json!(v));
    }
    // arXiv's exact resolved version has a portable standard CSL archive
    // representation. Do not collapse it into the unversioned work.
    if let Some(id) = md.extra.get("arXiv").and_then(|s| normalize_arxiv(s)) {
        if map
            .get("archive")
            .and_then(Value::as_str)
            .is_none_or(|s| s.eq_ignore_ascii_case("arxiv"))
        {
            map.insert("archive".into(), json!("arXiv"));
            map.insert("archive_location".into(), json!(id));
        }
    }
    fields::project_overrides(md, publication_field, &mut map);
    Value::Object(map)
}
fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn render_formatted(f: &Formatted) -> String {
    use citationberg::{FontStyle, FontVariant, FontWeight, TextDecoration, VerticalAlign};
    let mut s = escape_html(&f.text);
    let wrap = |s: String, tag: &str| format!("<{tag}>{s}</{tag}>");
    if f.formatting.font_style == FontStyle::Italic {
        s = wrap(s, "i");
    }
    if f.formatting.font_weight == FontWeight::Bold {
        s = wrap(s, "b");
    }
    if f.formatting.text_decoration == TextDecoration::Underline {
        s = wrap(s, "u");
    }
    if f.formatting.font_variant == FontVariant::SmallCaps {
        s = format!("<span style=\"font-variant:small-caps\">{s}</span>");
    }
    if f.formatting.vertical_align == VerticalAlign::Sup {
        s = wrap(s, "sup");
    }
    if f.formatting.vertical_align == VerticalAlign::Sub {
        s = wrap(s, "sub");
    }
    s
}
fn child_text(child: &ElemChild, plain: &mut String, html: &mut String) {
    match child {
        ElemChild::Text(f) | ElemChild::Link { text: f, .. } => {
            plain.push_str(&f.text);
            html.push_str(&render_formatted(f));
        }
        ElemChild::Elem(e) => {
            for c in &e.children.0 {
                child_text(c, plain, html)
            }
        }
        ElemChild::Markup(s) => {
            plain.push_str(s);
            html.push_str(&escape_html(s));
        }
        ElemChild::Transparent { .. } => {}
    }
}
fn rendered(children: &ElemChildren, first: Option<&ElemChild>) -> FormattedText {
    let mut plain = String::new();
    let mut html = String::new();
    if let Some(first) = first {
        child_text(first, &mut plain, &mut html);
        plain.push(' ');
        html.push(' ');
    }
    for c in &children.0 {
        child_text(c, &mut plain, &mut html);
    }
    FormattedText { plain, html }
}
fn request_purpose(p: Option<&str>) -> Result<Option<CitePurpose>> {
    Ok(match p {
        None | Some("normal") => None,
        Some("author") => Some(CitePurpose::Author),
        Some("year") => Some(CitePurpose::Year),
        Some("prose") => Some(CitePurpose::Prose),
        Some("full") => Some(CitePurpose::Full),
        Some(x) => bail!("unsupported citation purpose {x}"),
    })
}
/// Resolve native item IDs and render the entire versioned document state.
/// The call is pure/read-only; request/output revision allows a document adapter
/// to reject stale results before replacing its own citation controls.
pub trait CitationSource {
    fn load_unit(&self, id: &str) -> Result<UnitManifest>;
}
impl CitationSource for Library {
    fn load_unit(&self, id: &str) -> Result<UnitManifest> {
        self.load(id)
    }
}
impl CitationSource for LibraryReader {
    fn load_unit(&self, id: &str) -> Result<UnitManifest> {
        self.load(id)
    }
}
/// Validate exact calendar components before passing dates to a processor.
/// The runtime copy normalizes valid raw CSL dates to typed parts, avoiding
/// an upstream parser that accepts a numeric prefix or underflows month zero.
/// The authoritative unit and portable source CSL are never mutated.
fn checked_csl_parts(value: &Value) -> Option<Vec<Vec<i32>>> {
    let endpoints = value.as_array()?;
    if !(1..=2).contains(&endpoints.len()) {
        return None;
    }
    let endpoints = endpoints
        .iter()
        .map(|p| {
            let p = p.as_array()?;
            if !(1..=3).contains(&p.len()) {
                return None;
            }
            let d = p
                .iter()
                .map(|x| {
                    x.as_i64().and_then(|n| i32::try_from(n).ok()).or_else(|| {
                        x.as_str()
                            .filter(|s| {
                                !s.is_empty()
                                    && s.len() <= 4
                                    && s.bytes().all(|b| b.is_ascii_digit())
                            })
                            .and_then(|s| s.parse::<i32>().ok())
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            valid_calendar_parts(&d).then_some(d)
        })
        .collect::<Option<Vec<_>>>()?;
    if endpoints.len() == 2 && !ordered_date_parts(&endpoints[0], &endpoints[1]) {
        return None;
    }
    Some(endpoints)
}
fn prepare_citable_dates(csl: &mut Value, id: &str) -> Result<()> {
    for field in [
        "issued",
        "accessed",
        "submitted",
        "event-date",
        "original-date",
    ] {
        let Some(date) = csl.get_mut(field) else {
            continue;
        };
        let obj=date.as_object_mut().ok_or_else(||anyhow!("unit {id} has malformed CSL date components in {field}; original date export remains unchanged"))?;
        if obj
            .get("literal")
            .and_then(Value::as_str)
            .is_some_and(unsupported_edtf)
            || obj
                .get("raw")
                .and_then(Value::as_str)
                .is_some_and(unsupported_edtf)
        {
            bail!("unit {id} retains an EDTF open/uncertain/unsupported date in {field}; correct it explicitly before citing; original date export remains unchanged");
        }
        let mut parts = if let Some(v) = obj.get("date-parts") {
            Some(checked_csl_parts(v).ok_or_else(||anyhow!("unit {id} has malformed CSL date components in {field}; correct the date before citing; original date export remains unchanged"))?)
        } else {
            None
        };
        let mut circa = obj
            .get("circa")
            .is_some_and(|v| v == true || v == 1 || v == "true");
        if let Some(raw) = obj.get("raw") {
            let parsed=raw.as_str().and_then(date_parts).ok_or_else(||anyhow!("unit {id} has malformed CSL raw date in {field}; correct it explicitly before citing; original date export remains unchanged"))?;
            let parsed_parts = checked_csl_parts(&parsed["date-parts"])
                .ok_or_else(|| anyhow!("unit {id} has malformed CSL raw date in {field}"))?;
            if let Some(parts) = &parts {
                ensure!(parts==&parsed_parts,"unit {id} has conflicting raw and typed CSL dates in {field}; original date export remains unchanged");
            }
            if parsed.get("circa") == Some(&json!(true)) {
                ensure!(obj.get("circa").is_none()||circa,"unit {id} has conflicting CSL date approximation in {field}; original date export remains unchanged");
                circa = true;
            }
            parts = Some(parsed_parts);
            obj.remove("raw");
        }
        if let Some(parts) = parts {
            obj.insert("date-parts".into(), json!(parts));
            if circa {
                obj.insert("circa".into(), json!(true));
            }
        } else {
            let literal=obj.get("literal").and_then(Value::as_str).filter(|s|!s.trim().is_empty()&&s.len()<=4096).ok_or_else(||anyhow!("unit {id} has malformed CSL date components in {field}; original date export remains unchanged"))?;
            let value = literal.trim();
            // A malformed numeric-looking literal must not be interpreted by
            // a third-party processor as its first year/month. Other textual
            // literals remain explicit literal data (native engine may reject).
            if value
                .get(..4)
                .is_some_and(|prefix| prefix.bytes().all(|b| b.is_ascii_digit()))
                && date_parts(value).is_none()
            {
                bail!("unit {id} has malformed or unsupported literal date in {field}; correct it explicitly before citing; original date export remains unchanged");
            }
        }
    }
    Ok(())
}
fn validate_request(request: &CitationRequest) -> Result<BTreeSet<&str>> {
    ensure!(
        request.api_version == API_VERSION,
        "unsupported citation document API"
    );
    ensure!(
        !request.document_id.is_empty() && request.document_id.len() <= 256,
        "document_id required"
    );
    ensure!(
        request.clusters.len() <= 10_000 && request.bibliography_only.len() <= 20_000,
        "document citation limit"
    );
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for c in &request.clusters {
        ensure!(
            !c.id.is_empty()
                && c.id.len() <= 128
                && c.id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                && seen.insert(&c.id),
            "invalid or duplicate citation cluster id"
        );
        ensure!(
            !c.items.is_empty() && c.items.len() <= 128,
            "invalid cluster size"
        );
        ensure!(
            c.prefix.len() <= 1024 && c.suffix.len() <= 1024,
            "cluster affix too long"
        );
        for i in &c.items {
            ids.insert(i.unit_id.as_str());
        }
    }
    for id in &request.bibliography_only {
        ids.insert(id.as_str());
    }
    Ok(ids)
}
pub fn render(library: &impl CitationSource, request: &CitationRequest) -> Result<CitationOutput> {
    let ids = validate_request(request)?;
    let mut projected = BTreeMap::new();
    for id in ids {
        let m = library.load_unit(id).with_context(|| format!("referenced unit {id} missing"))?;
        projected.insert(id.to_owned(), (m.revision, unit_to_csl(&m)));
    }
    render_projected(&projected, request)
}

/// Render an exact already-authorized CSL projection set with the same native
/// processor as document citations. No library handles or network capabilities.
/// This is not an authorization boundary: callers must supply safe projections.
pub fn render_projected(projected: &BTreeMap<String,(u64,Value)>, request:&CitationRequest) -> Result<CitationOutput> {
    let ids = validate_request(request)?;
    ensure!(projected.len()==ids.len() && ids.iter().all(|id|projected.contains_key(*id)),
        "projected citation IDs differ from requested document");
    let mut items = BTreeMap::new();
    let mut unit_revisions = BTreeMap::new();
    for id in ids {
        let (revision, mut csl) = projected.get(id).context("projected citation missing")?.clone();
        ensure!(revision>0 && csl["id"].as_str()==Some(id), "projected citation identity/revision differs");
        unit_revisions.insert(id.to_owned(), revision);
        prepare_citable_dates(&mut csl, id)?;
        let typed: Item = serde_json::from_value(csl)
            .with_context(|| format!("unit {id} has invalid CSL data"))?;
        // Hayagriva 0.10.1's CSL JSON resolver panics on any valid date
        // range when a style accesses it. Fail at the boundary, including
        // raw and date-parts ranges for all date variables, rather than
        // aborting the connector/desktop or silently changing the date.
        for (field, value) in &typed.0 {
            if let citationberg::json::Value::Date(date) = value {
                let interval = match date {
                    citationberg::json::DateValue::Raw { raw, .. } => raw.end.is_some(),
                    citationberg::json::DateValue::DateParts { date_parts, .. } => {
                        // Inspect typed components without calling upstream's
                        // conversion (which also unwraps an empty endpoint).
                        ensure!(date_parts.0.iter().all(|part| {
                            (1..=3).contains(&part.0.len())
                                && part.0.get(1).is_none_or(|m| (1..=12).contains(m))
                                && part.0.get(2).is_none_or(|d| (1..=31).contains(d))
                        }), "unit {id} has malformed CSL date components in {field}; correct the date before citing");
                        date_parts.0.len() > 1
                    }
                };
                ensure!(!interval,
                    "unit {id} has a CSL date range in {field}; the current citation engine cannot render intervals. Original metadata and exports are retained unchanged; choose a single date explicitly in a separate record before citing");
            }
        }
        items.insert(id, typed);
    }
    let style = style(request)?;
    let mut locales = archive::locales();
    ensure!(request.locale_xml.len() <= 32, "too many locale files");
    for xml in &request.locale_xml {
        ensure!(xml.len() <= 2 * 1024 * 1024, "locale XML too large");
        locales.insert(
            0,
            LocaleFile::from_xml(xml)
                .map_err(|e| anyhow!("bad locale XML: {e}"))?
                .into(),
        );
    }
    if let Some(s) = &request.locale {
        ensure!(
            s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid locale code"
        );
    }
    let locale = request.locale.as_ref().map(|s| LocaleCode(s.clone()));
    let mut driver = BibliographyDriver::new();
    let mut cited = BTreeSet::new();
    for cluster in &request.clusters {
        let mut refs = vec![];
        for cite in &cluster.items {
            cited.insert(cite.unit_id.as_str());
            let mut loc = None;
            if let Some(s) = &cite.locator {
                ensure!(s.len() <= 512 && !s.trim().is_empty(), "invalid locator");
                let label = cite
                    .label
                    .as_deref()
                    .unwrap_or("page")
                    .parse::<Locator>()
                    .map_err(|_| anyhow!("invalid CSL locator label"))?;
                loc = Some(SpecificLocator(label, LocatorPayload::Str(s)));
            }
            refs.push(CitationItem::new(
                &items[cite.unit_id.as_str()],
                loc,
                None,
                false,
                request_purpose(cite.purpose.as_deref())?,
            ));
        }
        driver.citation(DriverRequest::new(
            refs,
            &style,
            locale.clone(),
            &locales,
            cluster.note_number,
        ));
    }
    for id in &request.bibliography_only {
        if cited.insert(id.as_str()) {
            driver.citation(DriverRequest::new(
                vec![CitationItem::new(
                    &items[id.as_str()],
                    None,
                    None,
                    true,
                    None,
                )],
                &style,
                locale.clone(),
                &locales,
                None,
            ));
        }
    }
    let result = driver.finish(BibliographyRequest::new(&style, locale, &locales));
    let clusters = request
        .clusters
        .iter()
        .zip(result.citations.iter())
        .map(|(cluster, c)| {
            let mut t = rendered(&c.citation, None);
            t.plain = format!("{}{}{}", cluster.prefix, t.plain, cluster.suffix);
            t.html = format!(
                "{}{}{}",
                escape_html(&cluster.prefix),
                t.html,
                escape_html(&cluster.suffix)
            );
            ClusterOutput {
                id: cluster.id.clone(),
                note_number: c.note_number,
                text: t,
            }
        })
        .collect::<Vec<_>>();
    ensure!(
        clusters.len() == request.clusters.len(),
        "CSL returned an unexpected cluster count"
    );
    let (bibliography, hanging_indent, line_spacing, entry_spacing) =
        if let Some(b) = result.bibliography {
            (
                b.items
                    .into_iter()
                    .map(|item| BibliographyEntry {
                        unit_id: item.key,
                        text: rendered(&item.content, item.first_field.as_ref()),
                    })
                    .collect(),
                b.hanging_indent,
                b.line_spacing.get(),
                b.entry_spacing,
            )
        } else {
            (vec![], false, 1, 0)
        };
    Ok(CitationOutput {
        api_version: API_VERSION,
        document_id: request.document_id.clone(),
        document_revision: request.document_revision,
        style: if request.style_xml.is_some() {
            "custom-csl".into()
        } else if request.style.is_empty() {
            "apa".into()
        } else {
            request.style.clone()
        },
        locale: request.locale.clone(),
        clusters,
        bibliography,
        hanging_indent,
        line_spacing,
        entry_spacing,
        warnings: vec![],
        unit_revisions,
    })
}
/// Standard document markers let adapters update existing Word/LibreOffice/Docs
/// text without rewriting unrelated content or needing provider accounts.
pub fn replacement_plan(output: &CitationOutput) -> Result<BTreeMap<String, String>> {
    ensure!(
        output.api_version == API_VERSION,
        "invalid citation output version"
    );
    let mut out = BTreeMap::new();
    for c in &output.clusters {
        ensure!(
            !c.id.is_empty()
                && c.id.len() <= 128
                && c.id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "invalid cluster marker"
        );
        ensure!(
            out.insert(format!("{{{{lit:cite:{}}}}}", c.id), c.text.plain.clone())
                .is_none(),
            "duplicate cluster marker"
        );
    }
    out.insert(
        "{{lit:bibliography}}".into(),
        output
            .bibliography
            .iter()
            .map(|b| b.text.plain.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    Ok(out)
}
/// Produce a Google Docs batchUpdate body; caller supplies their own authorized
/// document and optional Google revision ID. No network access or cloud account.
pub fn google_docs_batch(
    output: &CitationOutput,
    required_revision_id: Option<&str>,
) -> Result<Value> {
    // Successive replaceAllText operations may otherwise accidentally
    // rewrite citation text introduced by an earlier replacement request.
    let plan = replacement_plan(output)?;
    ensure!(
        !plan.values().any(|text| text.contains("{{lit:")),
        "citation output contains reserved replacement marker; use explicit named range updates"
    );
    let mut value = json!({"requests":plan.into_iter().map(|(marker,text)|json!({"replaceAllText":{"containsText":{"text":marker,"matchCase":true},"replaceText":text}})).collect::<Vec<_>>()});
    if let Some(r) = required_revision_id {
        ensure!(!r.trim().is_empty(), "Google Docs revision cannot be blank");
        value["writeControl"] = json!({"requiredRevisionId":r});
    }
    Ok(value)
}

/// Repeatable Docs refresh by explicit named-range IDs obtained from the user's
/// current authorized `documents.get` response. Requiring a provider revision
/// token makes stale document writes fail closed, and missing IDs are errors.
pub fn google_docs_named_range_batch(
    output: &CitationOutput,
    named_range_ids: &BTreeMap<String, String>,
    required_revision_id: &str,
) -> Result<Value> {
    ensure!(
        !required_revision_id.trim().is_empty(),
        "Google Docs revision required"
    );
    let mut requests = Vec::new();
    let mut unique_ids = BTreeSet::new();
    for (marker, text) in replacement_plan(output)? {
        let name = marker.trim_start_matches("{{").trim_end_matches("}}");
        let id = named_range_ids
            .get(name)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| anyhow!("missing current named range {name}"))?;
        ensure!(
            unique_ids.insert(id),
            "duplicate Google Docs named range identifier"
        );
        requests.push(json!({"replaceNamedRangeContent":{"namedRangeId":id,"text":text}}));
    }
    Ok(json!({"requests":requests,"writeControl":{"requiredRevisionId":required_revision_id}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::Metadata;
    #[test]
    fn csl_date_ranges_literal_and_native_clear_override_stale_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        let raw = json!({"type":"book","title":"Source title","publisher":"Old Press","URL":"https://example.invalid/old",
            "issued":{"date-parts":[[2022,11],[2023,2,3]],"circa":true}});
        let mut md = Metadata {
            item_type: Some("book".into()),
            date: Some("2022-11/2023-02-03".into()),
            publication: Some("Old Press".into()),
            url: Some("https://example.invalid/old".into()),
            ..Default::default()
        };
        md.extra.insert("csl_json".into(), raw.to_string());
        md.extra.insert("publisher".into(), "Old Press".into());
        let id = lib.create_with_metadata("Source title", md.clone())?;
        let preserved = unit_to_csl(&lib.load(&id)?);
        assert_eq!(preserved["issued"], raw["issued"]);
        assert_eq!(preserved["publisher"], "Old Press");
        md.date = Some("2025-02-28".into());
        md.publication = Some("New Press".into());
        md.url = None;
        lib.set_metadata(&id, md.clone())?;
        let edited = unit_to_csl(&lib.load(&id)?);
        assert_eq!(edited["issued"], json!({"date-parts":[[2025,2,28]]}));
        assert_eq!(edited["publisher"], "New Press");
        assert!(edited.get("URL").is_none());
        md.date = None;
        md.publication = None;
        lib.set_metadata(&id, md.clone())?;
        let cleared = unit_to_csl(&lib.load(&id)?);
        assert!(cleared.get("issued").is_none());
        assert!(cleared.get("publisher").is_none());
        md.date = Some("Spring 1999".into());
        lib.set_metadata(&id, md)?;
        let literal = unit_to_csl(&lib.load(&id)?);
        assert_eq!(literal["issued"], json!({"literal":"Spring 1999"}));
        Ok(())
    }
    #[test]
    fn csl_document_clusters_order_locator_and_safe_html() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = Library::open(dir.path())?;
        let id = lib.create("A Study <unsafe>")?;
        lib.set_metadata(
            &id,
            Metadata {
                creators: vec!["Jane Doe".into()],
                date: Some("2024".into()),
                publication: Some("Journal".into()),
                item_type: Some("journalArticle".into()),
                doi: Some("10.1234/test".into()),
                ..Metadata::default()
            },
        )?;
        let second = lib.create("Second Paper")?;
        lib.set_metadata(
            &second,
            Metadata {
                creators: vec!["Alice Other".into()],
                date: Some("2023".into()),
                item_type: Some("book".into()),
                ..Metadata::default()
            },
        )?;
        let cite = |id: &str| CitationItemRequest {
            unit_id: id.to_owned(),
            ..CitationItemRequest::default()
        };
        let request = CitationRequest {
            api_version: 1,
            document_id: "doc".into(),
            document_revision: 9,
            style: "ieee".into(),
            clusters: vec![
                CitationCluster {
                    id: "c1".into(),
                    items: vec![cite(&second), cite(&id)],
                    ..Default::default()
                },
                CitationCluster {
                    id: "c2".into(),
                    items: vec![cite(&id)],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let rendered = render(&lib, &request)?;
        assert_eq!(rendered.clusters.len(), 2);
        assert_eq!(rendered.bibliography.len(), 2);
        assert_eq!(rendered.bibliography[0].unit_id, second);
        assert!(rendered.clusters[1].text.plain.contains('2'));
        assert!(!rendered.bibliography[1].text.html.contains("<unsafe>"));
        assert_eq!(rendered.document_revision, 9);
        let mut apa = request;
        apa.style = "apa".into();
        apa.clusters[1].items[0].locator = Some("42".into());
        let r = render(&lib, &apa)?;
        assert!(r.clusters[1].text.plain.contains("42"));
        assert!(r.clusters[1].text.plain.contains("Doe"));
        assert!(r.clusters[1].text.plain.contains("2024"));
        let body = google_docs_batch(&r, Some("rev"))?;
        assert_eq!(body["writeControl"]["requiredRevisionId"], "rev");
        assert_eq!(body["requests"].as_array().unwrap().len(), 3);
        let ids = BTreeMap::from([
            ("lit:cite:c1".into(), "range1".into()),
            ("lit:cite:c2".into(), "range2".into()),
            ("lit:bibliography".into(), "range3".into()),
        ]);
        assert_eq!(
            google_docs_named_range_batch(&r, &ids, "rev")?["requests"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        let mut duplicate = ids.clone();
        duplicate.insert("lit:cite:c2".into(), "range1".into());
        assert!(google_docs_named_range_batch(&r, &duplicate, "rev").is_err());
        let mut unsafe_marker = r.clone();
        unsafe_marker.clusters[0].text.plain = "{{lit:cite:c2}}".into();
        assert!(google_docs_batch(&unsafe_marker, Some("rev")).is_err());
        assert!(google_docs_named_range_batch(&unsafe_marker, &ids, "rev").is_ok());
        unsafe_marker.clusters[0].id = "c2".into();
        assert!(replacement_plan(&unsafe_marker).is_err());
        Ok(())
    }
}

mod connector;
pub use connector::{serve_document_connector, serve_document_connector_with_backend};

mod export;
pub use export::{export_bibliography, export_bibliography_with_notes, export_projected_bibliography, BibliographyFormat};

mod pandoc;
pub use pandoc::render_with_pandoc;

/// Server/operator-owned engine selection. Never deserialize this from an
/// untrusted document request; native is the default.
#[derive(Debug, Clone, Default)]
pub enum CitationBackend {
    #[default]
    Native,
    Pandoc(std::path::PathBuf),
}
impl CitationBackend {
    /// Validate only the user-supplied local binary path; no subprocess,
    /// discovery, download or credential access. Runtime checks at render.
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Native => Ok(()),
            Self::Pandoc(path) => {
                ensure!(
                    path.is_absolute() && path.is_file(),
                    "configure an absolute trusted local Pandoc executable"
                );
                ensure!(
                    path.canonicalize()?.is_file(),
                    "trusted local Pandoc executable missing"
                );
                Ok(())
            }
        }
    }
    /// Public capability summary: no executable path or user information.
    pub fn capabilities(&self) -> Value {
        match self {
            Self::Native => {
                json!({"engine":"native","date_intervals":false,"note_styles":true,"custom_locale_files":true})
            }
            Self::Pandoc(_) => {
                json!({"engine":"pandoc","date_intervals":true,"note_styles":false,"custom_locale_files":false,"locator_scope":"english-numeric-page"})
            }
        }
    }
}
pub fn render_with_backend(
    library: &impl CitationSource,
    request: &CitationRequest,
    backend: &CitationBackend,
) -> Result<CitationOutput> {
    match backend {
        CitationBackend::Native => render(library, request),
        CitationBackend::Pandoc(path) => render_with_pandoc(library, request, path),
    }
}
