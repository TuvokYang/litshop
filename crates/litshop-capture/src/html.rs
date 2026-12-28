//! Scholarly HTML intake and deterministic offline translator projections.
//! Parses inert user-supplied HTML; never executes script, follows a source URL,
//! expands remote JSON-LD contexts or fetches missing resources. User-supplied
//! bibliographic values retain precedence at the capture boundary.
use super::translator::{OfflineDocument, OfflineElement, TranslatorInput, TranslatorKind};
use super::{capture, CaptureRequest, CapturedResource, API_VERSION, MAX_HTML};
use anyhow::{anyhow, ensure, Result};
use litshop_core::{
    identifier::{normalize_arxiv, normalize_doi, normalize_isbn, normalize_pmid},
    Library,
};
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HtmlMetadata {
    pub title: String,
    pub metadata: Value,
    pub warnings: Vec<String>,
}
const MAX_NODES: usize = 180_000;
const MAX_SELECTORS: usize = 128;
const MAX_MATCHES: usize = 1024;
const MAX_ATTRIBUTES: usize = 128;
const MAX_TEXT: usize = 256 * 1024;
fn parse_html(html: &str) -> Result<Html> {
    ensure!(html.len() <= MAX_HTML, "HTML exceeds capture limit");
    let doc = Html::parse_document(html);
    ensure!(
        doc.tree.nodes().take(MAX_NODES + 1).count() <= MAX_NODES,
        "HTML node limit exceeded"
    );
    Ok(doc)
}
fn compact(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn selector(s: &str) -> Result<Selector> {
    Selector::parse(s).map_err(|e| anyhow!("unsupported or malformed CSS selector {s:?}: {e:?}"))
}
fn element_text(e: ElementRef<'_>) -> String {
    e.text().collect::<Vec<_>>().join("")
}
fn nonempty(v: &Value) -> Option<String> {
    v.as_str()
        .map(compact)
        .filter(|s| !s.is_empty() && s.len() <= 256 * 1024)
}
fn get_text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(nonempty)
}
fn get_meta(meta: &BTreeMap<String, Vec<String>>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| meta.get(*k)?.iter().find(|v| !v.trim().is_empty()).cloned())
}
fn meta_values(meta: &BTreeMap<String, Vec<String>>, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .flat_map(|k| meta.get(*k).into_iter().flatten())
        .cloned()
        .collect()
}
fn safe_http(raw: &str, base: Option<&Url>) -> Option<String> {
    let mut url = if let Some(base) = base {
        base.join(raw).ok()?
    } else {
        Url::parse(raw).ok()?
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    Some(url.into())
}
fn document_base(doc: &Html, page_url: Option<&str>) -> Result<Option<Url>> {
    let page = page_url.map(|s| Url::parse(s)).transpose()?;
    if let Some(u) = &page {
        ensure!(
            safe_http(u.as_str(), None).is_some(),
            "invalid document URL"
        );
    }
    // Never trust a foreign <base> origin to turn relative capture assets/probes
    // into requests elsewhere. It is used only for inert selector projection,
    // and accepted only for the same HTTP(S) origin.
    if let Some(b) = doc
        .select(&selector("base[href]")?)
        .next()
        .and_then(|e| e.attr("href"))
    {
        if let Some(p) = &page {
            if let Ok(u) = p.join(b) {
                if u.origin() == p.origin() && safe_http(u.as_str(), None).is_some() {
                    return Ok(Some(u));
                }
            }
        }
    }
    Ok(page)
}
fn type_score(value: &Value) -> (u8, &'static str) {
    let types = value
        .get("@type")
        .map(|v| {
            if let Some(a) = v.as_array() {
                a.iter().filter_map(Value::as_str).collect::<Vec<_>>()
            } else {
                v.as_str().into_iter().collect()
            }
        })
        .unwrap_or_default();
    types
        .into_iter()
        .map(|v| match v.rsplit(['/', '#']).next().unwrap_or(v) {
            "ScholarlyArticle" => (10, "article-journal"),
            "MedicalScholarlyArticle" => (10, "article-journal"),
            "TechArticle" | "Article" => (8, "article"),
            "NewsArticle" => (9, "article-newspaper"),
            "BlogPosting" => (9, "post-weblog"),
            "Book" => (10, "book"),
            "Chapter" => (10, "chapter"),
            "Dataset" => (10, "dataset"),
            "Thesis" => (10, "thesis"),
            "Report" => (10, "report"),
            "SoftwareApplication" => (8, "software"),
            "VideoObject" => (8, "motion_picture"),
            "WebPage" => (3, "webpage"),
            _ => (0, "document"),
        })
        .max_by_key(|x| x.0)
        .unwrap_or((0, "document"))
}
fn jsonld_objects(v: &Value, out: &mut Vec<Value>, depth: usize) {
    if depth > 16 || out.len() >= 256 {
        return;
    }
    match v {
        Value::Array(a) => {
            for x in a.iter().take(256) {
                jsonld_objects(x, out, depth + 1)
            }
        }
        Value::Object(_) => {
            if type_score(v).0 > 0 {
                out.push(v.clone());
            }
            for k in ["@graph", "mainEntity", "subjectOf", "hasPart"] {
                if let Some(x) = v.get(k) {
                    jsonld_objects(x, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}
fn jsonld(doc: &Html, warnings: &mut Vec<String>) -> Result<Option<Value>> {
    let mut candidates = vec![];
    for e in doc
        .select(&selector("script[type]")?)
        .filter(|e| {
            e.attr("type")
                .is_some_and(|s| s.eq_ignore_ascii_case("application/ld+json"))
        })
        .take(32)
    {
        let text = element_text(e);
        if text.len() > 1024 * 1024 {
            warnings.push("Oversized JSON-LD ignored".into());
            continue;
        }
        match serde_json::from_str::<Value>(text.trim().trim_start_matches('\u{feff}')) {
            Ok(v) => jsonld_objects(&v, &mut candidates, 0),
            Err(_) => warnings
                .push("Malformed JSON-LD ignored; other bibliographic metadata retained".into()),
        }
    }
    Ok(candidates.into_iter().max_by_key(|v| {
        let (score, _) = type_score(v);
        (
            score,
            v.get("headline").is_some() || v.get("name").is_some(),
            v.get("author").is_some(),
        )
    }))
}
fn csl_name(v: &Value) -> Option<Value> {
    if let Some(s) = v.as_str() {
        return name_text(s);
    }
    let name = get_text(v, "name");
    let given = get_text(v, "givenName");
    let family = get_text(v, "familyName");
    if v.get("@type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.ends_with("Organization"))
    {
        return name.map(|n| json!({"literal":n}));
    }
    if family.is_some() || given.is_some() {
        return Some(
            json!({"given":given.unwrap_or_default(),"family":family.unwrap_or_default()}),
        );
    }
    name.and_then(|s| name_text(&s))
}
fn name_text(s: &str) -> Option<Value> {
    let s = compact(s);
    if s.is_empty() {
        return None;
    }
    if let Some((family, given)) = s.split_once(',') {
        return Some(json!({"family":family.trim(),"given":given.trim()}));
    }
    let words = s.split_whitespace().collect::<Vec<_>>();
    if words.len() >= 2
        && words.len() <= 6
        && words.iter().all(|w| {
            w.chars()
                .all(|c| c.is_alphabetic() || matches!(c, '.' | '-' | '\'' | '’'))
        })
        && !s.to_lowercase().contains("consortium")
        && !s.to_lowercase().contains("university")
        && !s.to_lowercase().contains("group")
    {
        return Some(
            json!({"family":words.last().unwrap(),"given":words[..words.len()-1].join(" ")}),
        );
    }
    Some(json!({"literal":s}))
}
fn names(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.iter().take(256).filter_map(csl_name).collect(),
        Some(v) => csl_name(v).into_iter().collect(),
        None => vec![],
    }
}
fn metadata_type(meta: &BTreeMap<String, Vec<String>>, ld: Option<&Value>) -> String {
    if meta.contains_key("citation_journal_title") || meta.contains_key("prism.publicationname") {
        return "article-journal".into();
    }
    if meta.contains_key("citation_conference_title") {
        return "paper-conference".into();
    }
    if meta.contains_key("citation_dissertation_institution") {
        return "thesis".into();
    }
    if meta.contains_key("citation_isbn") || meta.contains_key("book:isbn") {
        return "book".into();
    }
    if let Some(v) = ld {
        let (score, kind) = type_score(v);
        if score > 0 {
            return kind.into();
        }
    }
    if let Some(s) = get_meta(meta, &["dc.type", "dcterms.type", "og:type"]) {
        return match s.to_ascii_lowercase().as_str() {
            "article" | "journalarticle" | "journal article" => "article-journal",
            "book" => "book",
            "thesis" => "thesis",
            "dataset" => "dataset",
            _ => "webpage",
        }
        .into();
    }
    "webpage".into()
}
fn ld_identifiers(v: &Value, kind: &str) -> Vec<String> {
    let mut out = vec![];
    if let Some(id) = v.get("identifier") {
        let list = if let Some(a) = id.as_array() {
            a.clone()
        } else {
            vec![id.clone()]
        };
        for i in list.into_iter().take(128) {
            if let Some(s) = i.as_str() {
                out.push(s.into());
            } else if i
                .get("propertyID")
                .and_then(Value::as_str)
                .or_else(|| i.get("name").and_then(Value::as_str))
                .is_some_and(|k| k.eq_ignore_ascii_case(kind))
            {
                if let Some(s) = get_text(&i, "value") {
                    out.push(s);
                }
            }
        }
    }
    if let Some(s) = get_text(v, kind) {
        out.push(s);
    }
    if kind == "DOI" {
        if let Some(s) = get_text(v, "doi") {
            out.push(s);
        }
        if let Some(s) = get_text(v, "sameAs") {
            out.push(s);
        }
    }
    out
}
fn first_valid(values: &[String], norm: fn(&str) -> Option<String>) -> Option<String> {
    values.iter().find_map(|s| norm(s))
}
/// Parse common scholarly metadata with precedence: explicit citation/Highwire
/// tags, structured JSON-LD, Dublin Core/PRISM and OpenGraph/title fallback.
/// Unknown bibliographic meta keys are retained locally (credential-like names
/// and nonbibliographic tracking/configuration values are omitted).
pub fn extract_html_metadata(html: &str, document_url: Option<&str>) -> Result<HtmlMetadata> {
    let doc = parse_html(html)?;
    let base = document_base(&doc, document_url)?;
    let mut warnings = vec![];
    let mut meta: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in doc.select(&selector("meta[content]")?).take(4096) {
        let Some(key) = e
            .attr("name")
            .or_else(|| e.attr("property"))
            .or_else(|| e.attr("itemprop"))
        else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = compact(e.attr("content").unwrap_or(""));
        // PDF delivery URLs are ephemeral access locators, not bibliographic
        // authority; signed query parameters must never enter source-meta.
        // Browser acquisition consumes them locally before snapshot capture.
        if matches!(key.as_str(), "citation_pdf_url" | "citation_fulltext_pdf_url")
            || value.is_empty()
            || value.len() > 8192
            || key.len() > 128
            || [
                "token",
                "password",
                "csrf",
                "nonce",
                "secret",
                "api-key",
                "apikey",
                "authorization",
            ]
            .iter()
            .any(|x| key.contains(x))
        {
            continue;
        }
        let recognized = key.starts_with("citation_")
            || key.starts_with("dc.")
            || key.starts_with("dcterms.")
            || key.starts_with("prism.")
            || key.starts_with("og:")
            || key.starts_with("article:")
            || key.starts_with("book:")
            || matches!(
                key.as_str(),
                "author"
                    | "description"
                    | "keywords"
                    | "isbn"
                    | "doi"
                    | "title"
                    | "datepublished"
                    | "headline"
                    | "name"
                    | "identifier"
                    | "page"
                    | "pagination"
                    | "journalname"
                    | "inlanguage"
            );
        if recognized {
            let values = meta.entry(key).or_default();
            if values.len() < 256 && !values.contains(&value) {
                values.push(value);
            }
        }
    }
    let ld = jsonld(&doc, &mut warnings)?;
    let ld = ld.as_ref();
    let title = get_meta(&meta, &["citation_title"])
        .or_else(|| ld.and_then(|v| get_text(v, "headline").or_else(|| get_text(v, "name"))))
        .or_else(|| {
            get_meta(
                &meta,
                &[
                    "dc.title",
                    "dcterms.title",
                    "og:title",
                    "title",
                    "headline",
                    "name",
                ],
            )
        })
        .or_else(|| {
            doc.select(&selector("title").ok()?)
                .next()
                .map(element_text)
                .map(|s| compact(&s))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            doc.select(&selector("h1").ok()?)
                .next()
                .map(element_text)
                .map(|s| compact(&s))
                .filter(|s| !s.is_empty())
        })
        .or_else(|| base.as_ref().and_then(|u| u.host_str().map(str::to_owned)))
        .unwrap_or_else(|| "Untitled web document".into());
    if title == "Untitled web document" {
        warnings.push("No title found; default title used".into());
    }
    let kind = metadata_type(&meta, ld);
    let mut data = json!({"title":title,"type":kind});
    let highwire = meta_values(&meta, &["citation_author"]);
    let structured = ld.map(|v| names(v.get("author"))).unwrap_or_default();
    let authors = if !structured.is_empty() {
        structured
    } else if !highwire.is_empty() {
        highwire.iter().filter_map(|s| name_text(s)).collect()
    } else {
        meta_values(
            &meta,
            &["dc.creator", "dcterms.creator", "author", "article:author"],
        )
        .iter()
        .filter_map(|s| {
            if s.starts_with("http://") || s.starts_with("https://") {
                None
            } else {
                name_text(s)
            }
        })
        .collect()
    };
    if !authors.is_empty() {
        data["author"] = json!(authors);
    }
    if let Some(v) = ld {
        let editor = names(v.get("editor"));
        if !editor.is_empty() {
            data["editor"] = json!(editor);
        }
    }
    let mut doi = meta_values(
        &meta,
        &[
            "citation_doi",
            "prism.doi",
            "doi",
            "dc.identifier",
            "dcterms.identifier",
            "identifier",
        ],
    );
    if let Some(v) = ld {
        doi.extend(ld_identifiers(v, "DOI"));
    }
    if let Some(u) = base.as_ref() {
        doi.push(u.to_string());
    }
    if let Some(d) = first_valid(&doi, normalize_doi) {
        data["DOI"] = json!(d);
    } else if meta.contains_key("citation_doi") || meta.contains_key("prism.doi") {
        warnings.push(
            "Explicit DOI metadata is malformed; original retained in source-bibliographic-meta"
                .into(),
        );
    }
    let mut isbn = meta_values(
        &meta,
        &[
            "citation_isbn",
            "book:isbn",
            "isbn",
            "dc.identifier",
            "dcterms.identifier",
        ],
    );
    if let Some(v) = ld {
        isbn.extend(ld_identifiers(v, "ISBN"));
        if let Some(s) = get_text(v, "isbn") {
            isbn.push(s);
        }
    }
    let unique_isbn = isbn
        .iter()
        .filter_map(|s| normalize_isbn(s))
        .collect::<BTreeSet<_>>();
    if let Some(first) = first_valid(&isbn, normalize_isbn) {
        data["ISBN"] = json!(first);
    }
    if unique_isbn.len() > 1 {
        data["source-isbn-variants"] = json!(unique_isbn);
        warnings.push("Several distinct ISBN editions found; retained canonical variants".into());
    } else if unique_isbn.is_empty() && meta.contains_key("citation_isbn") {
        warnings.push("Explicit ISBN metadata/checksum is invalid; original retained".into());
    }
    let mut pmid = meta_values(&meta, &["citation_pmid"]);
    let mut arxiv = meta_values(&meta, &["citation_arxiv_id"]);
    if let Some(v) = ld {
        pmid.extend(ld_identifiers(v, "PMID"));
        arxiv.extend(ld_identifiers(v, "arXiv"));
    }
    if let Some(p) = first_valid(&pmid, normalize_pmid) {
        data["PMID"] = json!(p);
    }
    if let Some(a) = first_valid(&arxiv, normalize_arxiv) {
        data["archive"] = json!("arXiv");
        data["archive_location"] = json!(a);
    }
    let canonical = doc
        .select(&selector("link[rel][href]")?)
        .filter(|e| {
            e.attr("rel").is_some_and(|s| {
                s.split_whitespace()
                    .any(|r| r.eq_ignore_ascii_case("canonical"))
            })
        })
        .find_map(|e| safe_http(e.attr("href")?, base.as_ref()))
        .or_else(|| {
            ld.and_then(|v| get_text(v, "url"))
                .and_then(|s| safe_http(&s, base.as_ref()))
        })
        .or_else(|| base.as_ref().map(ToString::to_string));
    if let Some(url) = canonical {
        data["URL"] = json!(url);
    }
    let issued = get_meta(
        &meta,
        &[
            "citation_publication_date",
            "citation_date",
            "prism.publicationdate",
        ],
    )
    .or_else(|| {
        ld.and_then(|v| get_text(v, "datePublished").or_else(|| get_text(v, "dateCreated")))
    })
    .or_else(|| {
        get_meta(
            &meta,
            &[
                "dc.date",
                "dcterms.issued",
                "article:published_time",
                "datepublished",
            ],
        )
    });
    if let Some(s) = issued {
        data["date"] = json!(s);
        data["issued"] = super::scholarly_date::scholarly_date(&s);
    }
    for (keys, dest) in [
        (
            vec![
                "citation_journal_title",
                "citation_conference_title",
                "citation_book_title",
                "prism.publicationname",
                "journalname",
            ],
            "container-title",
        ),
        (
            vec![
                "citation_journal_abbrev",
                "prism.abbreviatedpublicationname",
            ],
            "container-title-short",
        ),
        (vec!["citation_volume", "prism.volume"], "volume"),
        (vec!["citation_issue", "prism.number"], "issue"),
        (vec!["citation_publisher", "dc.publisher"], "publisher"),
        (vec!["citation_issn", "prism.issn"], "ISSN"),
        (
            vec!["citation_language", "dc.language", "inlanguage"],
            "language",
        ),
        (
            vec![
                "citation_abstract",
                "dc.description",
                "description",
                "og:description",
            ],
            "abstract",
        ),
        (
            vec!["citation_keywords", "dc.subject", "keywords"],
            "keyword",
        ),
    ] {
        if let Some(v) = get_meta(&meta, &keys) {
            data[dest] = json!(v);
        }
    }
    if let Some(ld) = ld {
        for (src, dest) in [
            ("volumeNumber", "volume"),
            ("issueNumber", "issue"),
            ("abstract", "abstract"),
            ("description", "abstract"),
            ("inLanguage", "language"),
            ("issn", "ISSN"),
        ] {
            if data.get(dest).is_none() {
                if let Some(s) = get_text(ld, src) {
                    data[dest] = json!(s);
                }
            }
        }
        if data.get("publisher").is_none() {
            if let Some(s) = ld
                .get("publisher")
                .and_then(|p| nonempty(p).or_else(|| get_text(p, "name")))
            {
                data["publisher"] = json!(s);
            }
        }
        if data.get("container-title").is_none() {
            if let Some(s) = ld.get("isPartOf").and_then(|p| {
                get_text(p, "name").or_else(|| p.get("isPartOf").and_then(|x| get_text(x, "name")))
            }) {
                data["container-title"] = json!(s);
            }
        }
        if data.get("keyword").is_none() {
            if let Some(s) = get_text(ld, "keywords").or_else(|| {
                ld.get("keywords").and_then(Value::as_array).map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(";")
                })
            }) {
                data["keyword"] = json!(s);
            }
        }
    }
    let first = get_meta(&meta, &["citation_firstpage", "prism.startingpage"]).or_else(|| {
        ld.and_then(|v| {
            get_text(v, "pageStart").or_else(|| {
                v.get("pageStart")
                    .and_then(Value::as_i64)
                    .map(|n| n.to_string())
            })
        })
    });
    let last = get_meta(&meta, &["citation_lastpage", "prism.endingpage"]).or_else(|| {
        ld.and_then(|v| {
            get_text(v, "pageEnd").or_else(|| {
                v.get("pageEnd")
                    .and_then(Value::as_i64)
                    .map(|n| n.to_string())
            })
        })
    });
    if let Some(f) = first {
        data["page"] = json!(if let Some(l) = last {
            if l != f {
                format!("{f}-{l}")
            } else {
                f
            }
        } else {
            f
        });
    } else if let Some(p) = ld.and_then(|v| get_text(v, "pagination")) {
        data["page"] = json!(p);
    }
    if data.get("language").is_none() {
        if let Some(lang) = doc.root_element().attr("lang") {
            if !lang.trim().is_empty() {
                data["language"] = json!(lang);
            }
        }
    }
    data["source-bibliographic-meta"] = json!(meta);
    data["source-html-warnings"] = json!(warnings);
    Ok(HtmlMetadata {
        title,
        metadata: data,
        warnings,
    })
}
/// Resolve only the requested CSS selectors against actual parsed offline HTML.
/// `getAttribute` receives raw attributes, node.href/src separately contain
/// resolved safe HTTP(S) URLs. No selector is guessed and unsupported/oversize
/// projections return explicit errors instead of truncating result matches.
#[derive(Default)]
struct ProjectionPlan(BTreeMap<String, ProjectionPlan>);
impl ProjectionPlan {
    fn insert(&mut self, key: &str) -> Result<()> {
        let parts = key.split(" => ").collect::<Vec<_>>();
        ensure!(
            !parts.is_empty() && parts.len() <= 4 && key.len() <= 4096,
            "invalid scoped CSS selector"
        );
        let mut parent = self;
        for s in parts {
            ensure!(
                !s.trim().is_empty() && s.len() <= 1024,
                "invalid CSS selector"
            );
            selector(s)?; // validate all selectors even when parent has no matches
            parent = parent.0.entry(s.to_owned()).or_default();
        }
        Ok(())
    }
}
#[derive(Default)]
struct ProjectionBudget {
    elements: usize,
    bytes: usize,
}
fn project_element(
    e: ElementRef<'_>,
    base: &Url,
    plan: &ProjectionPlan,
    budget: &mut ProjectionBudget,
) -> Result<OfflineElement> {
    budget.elements += 1;
    ensure!(
        budget.elements <= 4096,
        "combined selector match count exceeds projection budget"
    );
    let text = element_text(e);
    ensure!(
        text.len() <= 128 * 1024,
        "selector text exceeds projection budget"
    );
    let attributes = e
        .value()
        .attrs()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect::<BTreeMap<_, _>>();
    ensure!(
        attributes.len() <= MAX_ATTRIBUTES && attributes.values().all(|v| v.len() <= 65536),
        "selector attributes exceed projection budget"
    );
    budget.bytes += text.len()
        + attributes
            .iter()
            .map(|(k, v)| k.len() + v.len())
            .sum::<usize>();
    ensure!(
        budget.bytes <= 800 * 1024,
        "combined projection exceeds host message budget"
    );
    let href = e.attr("href").and_then(|s| safe_http(s, Some(base)));
    let src = e.attr("src").and_then(|s| safe_http(s, Some(base)));
    let mut selectors = BTreeMap::new();
    for (key, child) in &plan.0 {
        let parsed = selector(key)?;
        let mut matches = Vec::new();
        for descendant in e.select(&parsed).take(MAX_MATCHES + 1) {
            ensure!(
                matches.len() < MAX_MATCHES,
                "scoped selector matched too many elements"
            );
            matches.push(project_element(descendant, base, child, budget)?);
        }
        selectors.insert(key.clone(), matches);
    }
    Ok(OfflineElement {
        text,
        attributes,
        href,
        src,
        selectors,
    })
}
fn project_root(
    doc: &Html,
    base: &Url,
    plan: &ProjectionPlan,
    budget: &mut ProjectionBudget,
) -> Result<BTreeMap<String, Vec<OfflineElement>>> {
    let mut out = BTreeMap::new();
    for (key, child) in &plan.0 {
        let parsed = selector(key)?;
        let mut matches = vec![];
        for e in doc.select(&parsed).take(MAX_MATCHES + 1) {
            ensure!(
                matches.len() < MAX_MATCHES,
                "selector matched too many elements"
            );
            matches.push(project_element(e, base, child, budget)?);
        }
        out.insert(key.clone(), matches);
    }
    Ok(out)
}
pub fn project_translator_document(
    html: &str,
    url: &str,
    selectors: &[String],
) -> Result<OfflineDocument> {
    ensure!(
        selectors.len() <= MAX_SELECTORS,
        "too many requested offline CSS selectors"
    );
    let doc = parse_html(html)?;
    let base = document_base(&doc, Some(url))?.ok_or_else(|| anyhow!("document URL required"))?;
    let title = doc
        .select(&selector("title")?)
        .next()
        .map(element_text)
        .map(|s| compact(&s));
    let mut warnings = vec![];
    let mut text = doc
        .select(&selector("body")?)
        .next()
        .map(element_text)
        .map(|s| compact(&s));
    if text.as_ref().is_some_and(|s| s.len() > MAX_TEXT) {
        let s = text.as_mut().unwrap();
        let mut i = MAX_TEXT;
        while !s.is_char_boundary(i) {
            i -= 1;
        }
        s.truncate(i);
        warnings.push("Offline body text truncated to projection budget; explicit selector matches remain exact".into());
    }
    // Explicit selector paths: "scope => descendant => grandchild". No
    // implicit free-form node queries, network or script execution.
    let mut plan = ProjectionPlan::default();
    for key in selectors {
        plan.insert(key)?;
    }
    let mut budget = ProjectionBudget::default();
    let projection = project_root(&doc, &base, &plan, &mut budget)?;
    let result = OfflineDocument {
        title,
        text,
        selectors: projection,
        warnings,
    };
    ensure!(
        serde_json::to_vec(&result)?.len() < 850 * 1024,
        "combined offline projection exceeds host message budget"
    );
    Ok(result)
}
pub fn translator_web_input(
    html: &str,
    url: &str,
    selectors: &[String],
    selected_ids: Vec<String>,
) -> Result<TranslatorInput> {
    let input = TranslatorInput {
        kind: TranslatorKind::Web,
        detect_only: false,
        text: None,
        url: Some(url.to_owned()),
        document: Some(project_translator_document(html, url, selectors)?),
        selected_ids,
        responses: BTreeMap::new(),
    };
    input.validate()?;
    Ok(input)
}
/// Capture a standalone offline HTML document as a portable native unit, with
/// inferred metadata and caller-supplied already-authorized local resources.
pub fn capture_html(
    library: &mut Library,
    html: &str,
    url: Option<&str>,
    resources: Vec<CapturedResource>,
) -> Result<String> {
    let inferred = extract_html_metadata(html, url)?;
    capture(
        library,
        CaptureRequest {
            operation_id: None,
            expected_capture_scope: None,
            api_version: API_VERSION,
            title: inferred.title,
            url: url.map(str::to_owned),
            html: Some(html.to_owned()),
            selection: None,
            metadata: inferred.metadata,
            resources,
            pdf: None,
        },
    )
}
