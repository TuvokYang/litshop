//! Public identifier services: exact identity matching before native publication.
//! Only the user-selected identifier goes to a fixed public registry. The same
//! parser accepts an explicitly supplied offline response; never downloads
//! attachment links or resolves XML entities/remote DTDs.
use super::mods::{parse_tree, Node};
use super::{csl_record, public_capture_url, Identifier, IdentifierKind, Record};
use anyhow::{anyhow, bail, ensure, Context, Result};
use litshop_core::identifier::{normalize_arxiv, normalize_doi, normalize_isbn, normalize_pmid};
use quick_xml::{events::Event, Reader};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeSet, io::Read, time::Duration};
use url::Url;
const MAX_RESPONSE: usize = 16 * 1024 * 1024;
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IdentifierProvider {
    Crossref,
    Datacite,
    OpenLibrary,
    Pubmed,
    Arxiv,
}
fn canonical(identifier: &Identifier) -> Result<String> {
    let raw = identifier.value.trim();
    ensure!(
        !raw.is_empty() && raw.len() <= 1024 && !raw.chars().any(char::is_control),
        "invalid identifier"
    );
    match identifier.kind {
        IdentifierKind::Doi => normalize_doi(raw).ok_or_else(|| anyhow!("invalid DOI")),
        IdentifierKind::Isbn => {
            normalize_isbn(raw).ok_or_else(|| anyhow!("invalid ISBN checksum or syntax"))
        }
        IdentifierKind::Pmid => normalize_pmid(raw).ok_or_else(|| anyhow!("invalid PMID")),
        IdentifierKind::Arxiv => {
            normalize_arxiv(raw).ok_or_else(|| anyhow!("invalid arXiv identifier"))
        }
    }
}
/// Accept pasted official identifier URLs and prefixed/bare identifiers
/// without guessing ambiguous long numeric values. No network or mutation.
pub fn parse_identifier_text(raw: &str) -> Result<Identifier> {
    let raw = raw.trim();
    ensure!(
        !raw.is_empty() && raw.len() <= 1024 && !raw.chars().any(char::is_control),
        "invalid identifier"
    );
    let lower = raw.to_ascii_lowercase();
    let kind = if lower.starts_with("doi:")
        || lower.starts_with("urn:doi:")
        || lower.starts_with("https://doi.org/")
        || lower.starts_with("http://doi.org/")
        || lower.starts_with("https://dx.doi.org/")
        || lower.starts_with("http://dx.doi.org/")
    {
        IdentifierKind::Doi
    } else if lower.starts_with("isbn") || lower.starts_with("urn:isbn:") {
        IdentifierKind::Isbn
    } else if lower.starts_with("pmid:")
        || lower.starts_with("https://pubmed.ncbi.nlm.nih.gov/")
        || lower.starts_with("http://pubmed.ncbi.nlm.nih.gov/")
    {
        IdentifierKind::Pmid
    } else if lower.starts_with("arxiv:")
        || lower.starts_with("https://arxiv.org/")
        || lower.starts_with("http://arxiv.org/")
    {
        IdentifierKind::Arxiv
    } else if normalize_doi(raw).is_some() {
        IdentifierKind::Doi
    } else if normalize_isbn(raw).is_some() {
        IdentifierKind::Isbn
    } else if normalize_arxiv(raw).is_some() {
        IdentifierKind::Arxiv
    } else if raw.len() <= 9 && normalize_pmid(raw).is_some() {
        IdentifierKind::Pmid
    } else {
        bail!("unknown or ambiguous identifier; specify DOI, ISBN, PMID or arXiv prefix")
    };
    let identifier = Identifier {
        kind,
        value: raw.to_owned(),
    };
    let value = canonical(&identifier)?;
    Ok(Identifier {
        kind: identifier.kind,
        value,
    })
}
fn registry_url(provider: IdentifierProvider, id: &str) -> Result<Url> {
    let mut url = Url::parse(match provider {
        IdentifierProvider::Crossref => "https://api.crossref.org/works/",
        IdentifierProvider::Datacite => "https://api.datacite.org/dois/",
        IdentifierProvider::OpenLibrary => "https://openlibrary.org/api/books",
        IdentifierProvider::Pubmed => "https://eutils.ncbi.nlm.nih.gov/entrez/eutils/efetch.fcgi",
        IdentifierProvider::Arxiv => "https://export.arxiv.org/api/query",
    })?;
    match provider {
        IdentifierProvider::Crossref | IdentifierProvider::Datacite => {
            url.path_segments_mut()
                .map_err(|_| anyhow!("invalid registry URL"))?
                .pop_if_empty()
                .push(id);
        }
        IdentifierProvider::OpenLibrary => {
            url.query_pairs_mut()
                .append_pair("bibkeys", &format!("ISBN:{id}"))
                .append_pair("format", "json")
                .append_pair("jscmd", "data");
        }
        IdentifierProvider::Pubmed => {
            url.query_pairs_mut()
                .append_pair("db", "pubmed")
                .append_pair("id", id)
                .append_pair("retmode", "xml")
                .append_pair("tool", "litshop");
        }
        IdentifierProvider::Arxiv => {
            url.query_pairs_mut().append_pair("id_list", id);
        }
    }
    Ok(url)
}
fn fetch_registry(url: Url) -> Result<Vec<u8>> {
    ensure!(
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none(),
        "invalid public registry URL"
    );
    ensure!(url.host_str().is_some(), "missing registry host");
    let origin = url.origin();
    let client = super::metadata_http_client_builder()?
        .https_only(true)
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() < 4
                && attempt.url().scheme() == "https"
                && attempt.url().origin() == origin
                && attempt.url().username().is_empty()
                && attempt.url().password().is_none()
            {
                attempt.follow()
            } else {
                attempt.error("public identifier registry redirect denied")
            }
        }))
        .user_agent("litshop/0.2 reference lookup")
        .build()?;
    let response = client.get(url).send()?.error_for_status()?;
    ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= MAX_RESPONSE as u64),
        "registry metadata response too large"
    );
    let mut bytes = Vec::new();
    response
        .take(MAX_RESPONSE as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= MAX_RESPONSE,
        "registry metadata response too large"
    );
    Ok(bytes)
}
fn first(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .find(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn str_value(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}
fn set_source(record: &mut Record, source: &str, requested: &str, raw: &[u8]) {
    record
        .metadata
        .extra
        .insert("identifier_source".into(), source.into());
    record
        .metadata
        .extra
        .insert("identifier_requested".into(), requested.into());
    use sha2::{Digest, Sha256};
    record.metadata.extra.insert(
        "identifier_response_sha256".into(),
        hex::encode(Sha256::digest(raw)),
    );
}
fn safe_url(v: &Value) -> Option<String> {
    v.as_str().and_then(public_capture_url)
}
fn exact_tags<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert((*s).to_owned()))
        .map(str::to_owned)
        .collect()
}
fn clean_markup(text: &str) -> String {
    // Inert parse to plain text; no resource loads. Preserve original in
    // provider-specific metadata when an abstract contains source markup.
    let html = scraper::Html::parse_fragment(text);
    html.root_element()
        .text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub(super) fn normalize_crossref(mut m: Value, id: &str) -> Result<Record> {
    let provider_doi = str_value(&m, "DOI").ok_or_else(|| anyhow!("Crossref DOI missing"))?;
    ensure!(
        normalize_doi(&provider_doi).as_deref() == Some(id),
        "Crossref response DOI does not match requested identifier"
    );
    let original = m.clone();
    m["title"] = json!(first(&m, "title").ok_or_else(|| anyhow!("Crossref record missing title"))?);
    if let Some(s) = first(&m, "container-title") {
        m["container-title"] = json!(s);
    }
    if let Some(s) = first(&m, "short-container-title") {
        m["container-title-short"] = json!(s);
    }
    if m.get("issued").is_none_or(Value::is_null) {
        if let Some(v) = m.get("published").cloned() {
            m["issued"] = v;
        }
    }
    let kind = match m["type"].as_str().unwrap_or("") {
        "journal-article" => "article-journal",
        "book" | "monograph" | "edited-book" | "reference-book" => "book",
        "book-chapter" | "book-section" => "chapter",
        "proceedings-article" => "paper-conference",
        "proceedings" => "book",
        "dissertation" => "thesis",
        "report" => "report",
        "dataset" => "dataset",
        "posted-content" => "article",
        "standard" => "standard",
        "peer-review" => "review",
        "reference-entry" => "entry",
        "journal-issue" => "periodical",
        "journal-volume" => "periodical",
        "component" => "document",
        "grant" => "document",
        _ => "document",
    };
    m["type"] = json!(kind);
    // Keep all valid ISBN variants for the selected work, not just the first.
    if let Some(v) = first(&m, "ISSN") {
        m["ISSN"] = json!(v);
    }
    if let Some(v) = m["abstract"].as_str() {
        m["abstract"] = json!(clean_markup(v));
    }
    if let Some(v) = m.get("URL") {
        m["URL"] = json!(safe_url(v));
    }
    if let Some(event) = m.get("event").cloned() {
        if let Some(name) = str_value(&event, "name") {
            m["event-title"] = json!(name);
        }
        if let Some(place) = str_value(&event, "location") {
            m["event-place"] = json!(place);
        }
    }
    if let Some(num) = str_value(&m, "article-number") {
        m["number"] = json!(num);
    }
    if let Some(subjects) = m["subject"].as_array() {
        m["keyword"] = json!(subjects
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; "));
    }
    // Keep one exact provider metadata object separately, not a duplicate
    // entire REST payload as CSL. Project only recognized bibliographic keys.
    let mut csl = serde_json::Map::new();
    for key in [
        "title",
        "type",
        "DOI",
        "ISBN",
        "ISSN",
        "URL",
        "issued",
        "container-title",
        "container-title-short",
        "publisher",
        "publisher-place",
        "volume",
        "issue",
        "page",
        "number",
        "edition",
        "language",
        "abstract",
        "keyword",
        "event-title",
        "event-place",
        "author",
        "editor",
        "translator",
        "collection-title",
        "collection-number",
    ] {
        if let Some(mut value) = m.get(key).cloned() {
            if matches!(key, "author" | "editor" | "translator") {
                if let Some(names) = value.as_array_mut() {
                    for n in names {
                        if let Some(fields) = n.as_object_mut() {
                            fields.retain(|k, _| {
                                matches!(
                                    k.as_str(),
                                    "given"
                                        | "family"
                                        | "literal"
                                        | "suffix"
                                        | "non-dropping-particle"
                                        | "dropping-particle"
                                        | "comma-suffix"
                                )
                            });
                        }
                    }
                }
            }
            csl.insert(key.to_owned(), value);
        }
    }
    let mut record = csl_record(&Value::Object(csl))?;
    record.metadata.tags = exact_tags(
        original["subject"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    record
        .metadata
        .extra
        .insert("identifier_source".into(), "Crossref".into());
    record.metadata.extra.insert(
        "crossref_source_metadata".into(),
        serde_json::to_string(&original)?,
    );
    Ok(record)
}
fn datacite_name(v: &Value) -> Option<Value> {
    if v["nameType"] == "Organizational" || v["familyName"].as_str().is_none() {
        return str_value(v, "name").map(|n| json!({"literal":n}));
    }
    Some(
        json!({"family":v["familyName"].as_str().unwrap_or(""),"given":v["givenName"].as_str().unwrap_or("")}),
    )
}
/// Strict ISO endpoints and closed intervals. Unknown/partial textual dates
/// remain explicit literal, never truncate to an apparently exact year.
fn date_value(raw: &str) -> Value {
    fn endpoint(s: &str) -> Option<Vec<i32>> {
        let p = s.split('-').collect::<Vec<_>>();
        if !(1..=3).contains(&p.len())
            || p[0].len() != 4
            || !p.iter().all(|x| x.bytes().all(|b| b.is_ascii_digit()))
            || p.iter().skip(1).any(|x| x.len() != 2)
        {
            return None;
        }
        let d = p
            .iter()
            .map(|x| x.parse::<i32>().ok())
            .collect::<Option<Vec<_>>>()?;
        if !(1..=9999).contains(&d[0]) {
            return None;
        }
        if let Some(m) = d.get(1) {
            if !(1..=12).contains(m) {
                return None;
            }
        }
        if let Some(day) = d.get(2) {
            let m = d[1];
            let y = d[0];
            let max = match m {
                2 if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            if !(1..=max).contains(day) {
                return None;
            }
        }
        Some(d)
    }
    let s = raw.trim();
    if let Some(p) = endpoint(s) {
        return json!({"date-parts":[p]});
    }
    if let Some((a, b)) = s.split_once('/') {
        if let (Some(a), Some(b)) = (endpoint(a), endpoint(b)) {
            return json!({"date-parts":[a,b]});
        }
    }
    if let Some(s) = s.strip_suffix('~') {
        if let Some(p) = endpoint(s) {
            return json!({"date-parts":[p],"circa":true});
        }
    }
    json!({"literal":raw})
}
pub(super) fn normalize_datacite(m: &Value, id: &str) -> Result<Record> {
    let doi = str_value(m, "doi").ok_or_else(|| anyhow!("DataCite DOI missing"))?;
    ensure!(
        normalize_doi(&doi).as_deref() == Some(id),
        "DataCite response DOI does not match requested identifier"
    );
    let title = m["titles"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|v| v.get("titleType").is_none_or(Value::is_null))
                .or_else(|| a.first())
        })
        .and_then(|v| str_value(v, "title"))
        .ok_or_else(|| anyhow!("DataCite title missing"))?;
    let kind = match m["types"]["resourceTypeGeneral"].as_str().unwrap_or("") {
        "Dataset" => "dataset",
        "Software" => "software",
        "Book" => "book",
        "BookChapter" => "chapter",
        "JournalArticle" => "article-journal",
        "ConferencePaper" => "paper-conference",
        "Dissertation" => "thesis",
        "Report" => "report",
        "Preprint" => "article",
        "Film" | "Audiovisual" => "motion_picture",
        "Image" => "graphic",
        "Sound" => "song",
        "Standard" => "standard",
        "Presentation" | "Poster" => "speech",
        "Patent" => "patent",
        "Journal" => "periodical",
        "Text" => "document",
        _ => "document",
    };
    let authors = m["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(datacite_name)
        .collect::<Vec<_>>();
    let publisher = m["publisher"]
        .as_str()
        .or_else(|| m["publisher"]["name"].as_str());
    let desc = m["descriptions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| d["descriptionType"] == "Abstract")
        .and_then(|d| d["description"].as_str());
    let subjects = m["subjects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["subject"].as_str())
        .collect::<Vec<_>>();
    let mut csl = json!({"title":title,"type":kind,"DOI":doi,"URL":safe_url(&m["url"]),"author":authors,"publisher":publisher,"abstract":desc.map(clean_markup),"keyword":subjects.join("; "),"version":m["version"],"language":m["language"]});
    let issued = m["dates"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|d| d["dateType"] == "Issued")
        .filter_map(|d| str_value(d, "date"))
        .collect::<BTreeSet<_>>();
    if issued.len() == 1 {
        csl["issued"] = date_value(issued.first().unwrap());
    } else if let Some(y) = m["publicationYear"]
        .as_i64()
        .filter(|y| (1..=9999).contains(y))
    {
        csl["issued"] = json!({"date-parts":[[y]]});
    }
    for (kind, key) in [
        ("Editor", "editor"),
        ("Producer", "producer"),
        ("Translator", "translator"),
    ] {
        let names = m["contributors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["contributorType"] == kind)
            .filter_map(datacite_name)
            .collect::<Vec<_>>();
        if !names.is_empty() {
            csl[key] = json!(names);
        }
    }
    let candidates = m["relatedItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| {
            v["relationType"] == "IsPartOf"
                && matches!(
                    v["relatedItemType"].as_str(),
                    Some("Journal" | "Book" | "ConferenceProceeding" | "Collection")
                )
        })
        .collect::<Vec<_>>();
    if let [related] = candidates.as_slice() {
        if let Some(t) = related["titles"]
            .as_array()
            .and_then(|a| a.iter().find_map(|v| str_value(v, "title")))
        {
            csl["container-title"] = json!(t);
        }
        for key in ["volume", "issue", "edition"] {
            if let Some(v) = related.get(key) {
                csl[key] = v.clone();
            }
        }
        if let Some(first) = str_value(related, "firstPage") {
            csl["page"] = json!(str_value(related, "lastPage")
                .map(|last| format!("{first}-{last}"))
                .unwrap_or(first));
        }
        if related["relatedItemIdentifier"]["relatedItemIdentifierType"] == "ISSN" {
            csl["ISSN"] = related["relatedItemIdentifier"]["relatedItemIdentifier"].clone();
        }
    }
    let mut record = csl_record(&csl)?;
    record.metadata.tags = exact_tags(subjects.iter().copied());
    record
        .metadata
        .extra
        .insert("identifier_source".into(), "DataCite".into());
    record.metadata.extra.insert(
        "datacite_relations".into(),
        serde_json::to_string(&m["relatedIdentifiers"])?,
    );
    record
        .metadata
        .extra
        .insert("datacite_source_metadata".into(), serde_json::to_string(m)?);
    if issued.len() > 1 {
        record.metadata.extra.insert("identifier_date_diagnostic".into(),"multiple distinct DataCite Issued dates; only publication year projected, originals retained".into());
    }
    Ok(record)
}
fn normalize_openlibrary(v: &Value, id: &str) -> Result<Record> {
    let key = format!("ISBN:{id}");
    let book = v
        .get(&key)
        .ok_or_else(|| anyhow!("ISBN not found in Open Library"))?;
    let ids = book["identifiers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| matches!(k.as_str(), "isbn_10" | "isbn_13"))
        .flat_map(|(_, v)| v.as_array().into_iter().flatten().filter_map(Value::as_str))
        .collect::<Vec<_>>();
    let canonical_ids = ids
        .iter()
        .filter_map(|s| normalize_isbn(s))
        .collect::<BTreeSet<_>>();
    ensure!(
        ids.is_empty() || canonical_ids.contains(id),
        "Open Library edition identifiers do not match requested ISBN"
    );
    let mut variants = vec![id.to_owned()];
    variants.extend(canonical_ids.into_iter().filter(|s| s != id));
    let names = book["authors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| str_value(a, "name").map(|n| json!({"literal":n})))
        .collect::<Vec<_>>();
    let publisher = book["publishers"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|x| x["name"].as_str());
    let place = book["publish_places"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v["name"].as_str());
    let tags = book["subjects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["name"].as_str())
        .collect::<Vec<_>>();
    let mut csl = json!({"title":book["title"],"type":"book","ISBN":variants,"URL":safe_url(&book["url"]),"author":names,"publisher":publisher,"publisher-place":place,"number-of-pages":book["number_of_pages"],"keyword":tags.join("; ")});
    if let Some(date) = str_value(book, "publish_date") {
        csl["issued"] = date_value(&date);
    }
    let mut record = csl_record(&csl)?;
    record.metadata.tags = exact_tags(tags.iter().copied());
    record.metadata.extra.insert(
        "openlibrary_source_metadata".into(),
        serde_json::to_string(book)?,
    );
    Ok(record)
}
fn pubmed_tree(raw: &str) -> Result<Node> {
    // NLM EFetch includes a standard external DTD declaration. Remove only
    // the bounded, explicitly recognized declaration using an XML event span.
    // The shared parser still rejects every DTD and unknown entity; no DTD is
    // loaded, no URLs are interpreted, internal subsets/entities are denied.
    let text = raw.trim_start_matches('\u{feff}');
    let mut r = Reader::from_str(text);
    let mut dtd = None;
    loop {
        let start = r.buffer_position() as usize;
        match r.read_event()? {
            Event::DocType(t) => {
                let body = t.decode()?;
                ensure!(
                    dtd.is_none()
                        && body.len() <= 2048
                        && !body.contains(['[', ']', '%'])
                        && body.starts_with("PubmedArticleSet PUBLIC")
                        && body.contains("-//NLM//DTD PubMedArticle")
                        && (body.contains("https://dtd.nlm.nih.gov/ncbi/pubmed/out/pubmed_")
                            || body.contains("http://dtd.nlm.nih.gov/ncbi/pubmed/out/pubmed_")),
                    "unsupported PubMed DTD declaration"
                );
                dtd = Some((start, r.buffer_position() as usize));
            }
            Event::Start(_) | Event::Empty(_) => break,
            Event::Eof => bail!("missing PubMed XML root"),
            _ => {}
        }
    }
    if let Some((start, end)) = dtd {
        let mut stripped = String::with_capacity(text.len());
        stripped.push_str(&text[..start]);
        stripped.push_str(&text[end..]);
        parse_tree(&stripped)
    } else {
        parse_tree(text)
    }
}
fn pubmed_date(node: &Node) -> Option<Value> {
    if let Some(literal) = node.child_text("MedlineDate") {
        return Some(json!({"literal":literal}));
    }
    let year = node.child_text("Year")?;
    let month = node.child_text("Month");
    let day = node.child_text("Day");
    let season = node.child_text("Season");
    if let Some(season) = season {
        let n = match season.to_ascii_lowercase().as_str() {
            "spring" => 1,
            "summer" => 2,
            "fall" | "autumn" => 3,
            "winter" => 4,
            _ => 0,
        };
        if n != 0 && year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) {
            let mut v = date_value(&year);
            v["season"] = json!(n);
            return Some(v);
        }
        return Some(json!({"literal":format!("{year} {season}")}));
    }
    let month_number = month.as_deref().and_then(|m| {
        m.parse::<u8>().ok().or_else(|| {
            [
                "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
            ]
            .iter()
            .position(|n| m.eq_ignore_ascii_case(n))
            .map(|n| (n + 1) as u8)
        })
    });
    if month.is_some() && month_number.is_none() || day.is_some() && month.is_none() {
        return Some(
            json!({"literal":([Some(year),month,day].into_iter().flatten().collect::<Vec<_>>().join(" "))}),
        );
    }
    let mut iso = year;
    if let Some(m) = month_number {
        iso.push_str(&format!("-{m:02}"));
    }
    if let Some(d) = day {
        if let Ok(n) = d.parse::<u8>() {
            iso.push_str(&format!("-{n:02}"));
        } else {
            return Some(json!({"literal":format!("{iso} {d}")}));
        }
    }
    Some(date_value(&iso))
}
fn normalize_pubmed(raw: &str, id: &str) -> Result<Record> {
    let root = pubmed_tree(raw)?;
    ensure!(
        root.name == "PubmedArticleSet",
        "unexpected PubMed XML root"
    );
    let matching = root
        .children("PubmedArticle")
        .filter(|n| {
            n.one("MedlineCitation")
                .and_then(|m| m.child_text("PMID"))
                .and_then(|p| normalize_pmid(&p))
                .as_deref()
                == Some(id)
        })
        .collect::<Vec<_>>();
    let [entry] = matching.as_slice() else {
        bail!("PubMed response did not identify exactly one requested journal article (book records require separate support)")
    };
    let med = entry
        .one("MedlineCitation")
        .ok_or_else(|| anyhow!("PubMed citation missing"))?;
    let article = med
        .one("Article")
        .ok_or_else(|| anyhow!("PubMed article missing"))?;
    let journal = article
        .one("Journal")
        .ok_or_else(|| anyhow!("PubMed journal missing"))?;
    let issue = journal
        .one("JournalIssue")
        .ok_or_else(|| anyhow!("PubMed journal issue missing"))?;
    let title = article
        .child_text("ArticleTitle")
        .ok_or_else(|| anyhow!("PubMed title missing"))?;
    let author_nodes = article
        .one("AuthorList")
        .map(|list| list.children("Author").collect::<Vec<_>>())
        .unwrap_or_default();
    let mut authors = Vec::new();
    let mut details = Vec::new();
    for a in author_nodes {
        let name = if let Some(c) = a.child_text("CollectiveName") {
            json!({"literal":c})
        } else {
            let Some(family) = a.child_text("LastName") else {
                continue;
            };
            let mut n = json!({"family":family,"given":a.child_text("ForeName").or_else(||a.child_text("Initials")).unwrap_or_default()});
            if let Some(s) = a.child_text("Suffix") {
                n["suffix"] = json!(s);
            }
            n
        };
        details.push(json!({"name":name,"identifiers":a.children("Identifier").map(|x|json!({"source":x.attr("Source"),"value":x.all_text()})).collect::<Vec<_>>(),"affiliations":a.children("AffiliationInfo").map(|x|json!({"affiliation":x.child_text("Affiliation"),"identifiers":x.children("Identifier").map(|n|json!({"source":n.attr("Source"),"value":n.all_text()})).collect::<Vec<_>>()})).collect::<Vec<_>>()}));
        authors.push(name);
    }
    let segments = article
        .one("Abstract")
        .map(|a| {
            a.children("AbstractText")
                .map(|t| {
                    let body = t.all_text();
                    let label = t.attr("Label").filter(|s| !s.trim().is_empty());
                    json!({"label":label,"category":t.attr("NlmCategory"),"text":body})
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let abstract_text = segments
        .iter()
        .filter_map(|v| {
            v["text"].as_str().map(|s| {
                if let Some(label) = v["label"].as_str() {
                    format!("{label}: {s}")
                } else {
                    s.to_owned()
                }
            })
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let types = article
        .one("PublicationTypeList")
        .map(|l| {
            l.children("PublicationType")
                .map(Node::all_text)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let ids = entry
        .one("PubmedData")
        .and_then(|d| d.one("ArticleIdList"))
        .map(|l| {
            l.children("ArticleId")
                .map(|n| json!({"type":n.attr("IdType"),"value":n.all_text()}))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    ensure!(
        ids.iter()
            .filter(|v| v["type"] == "pubmed")
            .all(|v| v["value"].as_str().and_then(normalize_pmid).as_deref() == Some(id)),
        "PubMed article ID contradicts requested PMID"
    );
    let doi_values = ids
        .iter()
        .filter(|v| v["type"] == "doi")
        .filter_map(|v| v["value"].as_str())
        .map(str::to_owned)
        .chain(
            article
                .children("ELocationID")
                .filter(|n| n.attr("EIdType") == Some("doi") && n.attr("ValidYN") != Some("N"))
                .map(Node::all_text),
        )
        .collect::<Vec<_>>();
    let dois = doi_values
        .iter()
        .filter_map(|v| normalize_doi(v))
        .collect::<BTreeSet<_>>();
    let doi = (dois.len() == 1).then(|| dois.first().unwrap().clone());
    let pmcs = ids
        .iter()
        .filter(|v| matches!(v["type"].as_str(), Some("pmc" | "pmcid")))
        .filter_map(|v| v["value"].as_str())
        .filter(|s| {
            s.strip_prefix("PMC")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect::<BTreeSet<_>>();
    let pmcid = (pmcs.len() == 1).then(|| pmcs.first().unwrap().to_string());
    let tags = med
        .children("KeywordList")
        .flat_map(|l| l.children("Keyword"))
        .map(Node::all_text)
        .chain(
            med.one("MeshHeadingList")
                .into_iter()
                .flat_map(|l| l.children("MeshHeading"))
                .filter_map(|h| h.child_text("DescriptorName")),
        )
        .filter(|s| !s.is_empty())
        .collect::<BTreeSet<_>>();
    let issued = issue
        .one("PubDate")
        .and_then(pubmed_date)
        .or_else(|| article.children("ArticleDate").find_map(pubmed_date));
    let page = article
        .one("Pagination")
        .and_then(|n| n.child_text("MedlinePgn"))
        .or_else(|| {
            article.one("Pagination").and_then(|n| {
                n.child_text("StartPage").map(|p| {
                    n.child_text("EndPage")
                        .map(|e| format!("{p}-{e}"))
                        .unwrap_or(p)
                })
            })
        });
    let language = article.child_text("Language");
    let mut csl = json!({"title":title,"type":if types.iter().any(|t|t=="Preprint"){"article"}else{"article-journal"},"PMID":id,"PMCID":pmcid,"DOI":doi,"author":authors,"abstract":abstract_text,"container-title":journal.child_text("Title"),"container-title-short":journal.child_text("ISOAbbreviation"),"volume":issue.child_text("Volume"),"issue":issue.child_text("Issue"),"page":page,"ISSN":journal.child_text("ISSN"),"language":language,"URL":format!("https://pubmed.ncbi.nlm.nih.gov/{id}/"),"keyword":tags.iter().cloned().collect::<Vec<_>>().join("; ")});
    if let Some(v) = issued {
        csl["issued"] = v;
    }
    let mut record = csl_record(&csl)?;
    record.metadata.tags = tags.into_iter().collect();
    for (key,value) in [
        ("publication_types",json!(types)),("pubmed_author_details",json!(details)),("pubmed_abstract_segments",json!(segments)),
        ("pubmed_article_ids",json!(ids)),("pubmed_doi_source_values",json!(doi_values)),
        ("pubmed_electronic_dates",json!(article.children("ArticleDate").filter_map(pubmed_date).collect::<Vec<_>>())),
        ("pubmed_vernacular_title",json!(article.child_text("VernacularTitle"))),
        ("pubmed_grants",json!(article.one("GrantList").into_iter().flat_map(|l|l.children("Grant")).map(|g|json!({"id":g.child_text("GrantID"),"agency":g.child_text("Agency"),"country":g.child_text("Country")})).collect::<Vec<_>>())),
    ]{record.metadata.extra.insert(key.into(),serde_json::to_string(&value)?);}
    if dois.len() > 1 {
        record.metadata.extra.insert(
            "doi_validation".into(),
            "conflicting PubMed DOI values retained; canonical DOI omitted".into(),
        );
    }
    Ok(record)
}
fn version_base(id: &str) -> (&str, Option<&str>) {
    if let Some((base, v)) = id.rsplit_once('v') {
        if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) {
            return (base, Some(v));
        }
    }
    (id, None)
}
pub(super) fn arxiv_matches(candidate: &str, id: &str) -> bool {
    let Some(actual) = normalize_arxiv(candidate) else {
        return false;
    };
    let (requested_base, requested_version) = version_base(id);
    let (actual_base, actual_version) = version_base(&actual);
    requested_base == actual_base
        && (requested_version.is_none() || requested_version == actual_version)
}
fn normalize_arxiv_feed(raw: &str, id: &str) -> Result<Record> {
    let root = parse_tree(raw)?;
    ensure!(root.name == "feed", "unexpected arXiv Atom feed");
    let entries = root
        .children("entry")
        .filter(|e| e.child_text("id").is_some_and(|v| arxiv_matches(&v, id)))
        .collect::<Vec<_>>();
    let [entry] = entries.as_slice() else {
        bail!("arXiv response does not identify exactly one requested record")
    };
    let actual = normalize_arxiv(&entry.child_text("id").unwrap())
        .ok_or_else(|| anyhow!("invalid arXiv entry ID"))?;
    let (base, _) = version_base(&actual);
    let compact = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = entry
        .child_text("title")
        .map(compact)
        .ok_or_else(|| anyhow!("arXiv title missing"))?;
    let authors = entry
        .children("author")
        .filter_map(|a| a.child_text("name").map(|n| json!({"literal":n})))
        .collect::<Vec<_>>();
    let mut csl = json!({"title":title,"type":"article","URL":format!("https://arxiv.org/abs/{actual}"),"abstract":entry.child_text("summary").map(compact),"archive":"arXiv","archive_location":actual,"arXiv":actual,"author":authors,"DOI":entry.child_text("doi")});
    if let Some(date) = entry
        .child_text("published")
        .or_else(|| entry.child_text("updated"))
    {
        if let Some(d) = date.get(..10) {
            csl["issued"] = date_value(d);
        }
    }
    let tags = entry
        .children("category")
        .filter_map(|n| n.attr("term"))
        .collect::<BTreeSet<_>>();
    csl["keyword"] = json!(tags.iter().copied().collect::<Vec<_>>().join(";"));
    let mut r = csl_record(&csl)?;
    r.metadata.extra.insert("arxiv_base".into(), base.into());
    r.metadata.extra.insert(
        "arxiv_pdf_proposal".into(),
        format!("https://arxiv.org/pdf/{actual}"),
    );
    for (key, value) in [
        ("arxiv_journal_ref", entry.child_text("journal_ref")),
        ("arxiv_comment", entry.child_text("comment")),
        ("arxiv_updated", entry.child_text("updated")),
        ("arxiv_published", entry.child_text("published")),
    ] {
        if let Some(v) = value {
            r.metadata.extra.insert(key.into(), v);
        }
    }
    Ok(r)
}
/// Parse an exact, explicitly supplied registry response. Provider and
/// requested identifier must agree. This path is entirely offline.
pub fn parse_identifier_response(
    identifier: &Identifier,
    provider: IdentifierProvider,
    raw: &[u8],
) -> Result<Record> {
    ensure!(
        !raw.is_empty() && raw.len() <= MAX_RESPONSE,
        "identifier response outside bounded size"
    );
    let id = canonical(identifier)?;
    let mut record = match (&identifier.kind, provider) {
        (IdentifierKind::Doi, IdentifierProvider::Crossref) => {
            let v: Value = serde_json::from_slice(raw)?;
            normalize_crossref(
                v.get("message")
                    .cloned()
                    .ok_or_else(|| anyhow!("Crossref message missing"))?,
                &id,
            )?
        }
        (IdentifierKind::Doi, IdentifierProvider::Datacite) => {
            let v: Value = serde_json::from_slice(raw)?;
            if let Some(returned) = v["data"]["id"].as_str() {
                ensure!(
                    normalize_doi(returned).as_deref() == Some(id.as_str()),
                    "DataCite response ID mismatch"
                );
            }
            normalize_datacite(&v["data"]["attributes"], &id)?
        }
        (IdentifierKind::Isbn, IdentifierProvider::OpenLibrary) => {
            normalize_openlibrary(&serde_json::from_slice(raw)?, &id)?
        }
        (IdentifierKind::Pmid, IdentifierProvider::Pubmed) => {
            normalize_pubmed(std::str::from_utf8(raw)?, &id)?
        }
        (IdentifierKind::Arxiv, IdentifierProvider::Arxiv) => {
            normalize_arxiv_feed(std::str::from_utf8(raw)?, &id)?
        }
        _ => bail!("registry provider does not support this identifier kind"),
    };
    ensure!(
        serde_json::to_vec(&record)?.len() <= MAX_RESPONSE,
        "projected registry metadata exceeds storage budget"
    );
    set_source(
        &mut record,
        match provider {
            IdentifierProvider::Crossref => "Crossref",
            IdentifierProvider::Datacite => "DataCite",
            IdentifierProvider::OpenLibrary => "Open Library",
            IdentifierProvider::Pubmed => "PubMed",
            IdentifierProvider::Arxiv => "arXiv",
        },
        &id,
        raw,
    );
    Ok(record)
}
/// An actual fixed source response from an independently reviewed route.
/// Private fields prevent an arbitrary model-supplied hash from becoming a
/// source receipt through this transport. The raw response is hashed before
/// projection; no attachment, auth token or query metadata is retained.
pub struct ReviewedDoiRegistryReceipt{provider:IdentifierProvider,source_url:String,response_sha256:String,retrieved_unix_ms:i64,record:Record,complete_authors:bool,exact_year:Option<u16>}
impl ReviewedDoiRegistryReceipt{
    pub fn provider(&self)->IdentifierProvider{self.provider}
    pub fn source_url(&self)->&str{&self.source_url}
    pub fn response_sha256(&self)->&str{&self.response_sha256}
    pub fn retrieved_unix_ms(&self)->i64{self.retrieved_unix_ms}
    pub fn record(&self)->&Record{&self.record}
    pub fn complete_authors(&self)->bool{self.complete_authors}
    pub fn exact_year(&self)->Option<u16>{self.exact_year}
}
const REVIEWED_DOI_MAX_RESPONSE:usize=2*1024*1024;
fn reviewed_doi_url(provider:IdentifierProvider,doi:&str)->Result<Url>{
    ensure!(matches!(provider,IdentifierProvider::Crossref|IdentifierProvider::Datacite)&&normalize_doi(doi).as_deref()==Some(doi),"Exact DOI registry identity required");let url=registry_url(provider,doi)?;
    ensure!(url.as_str().len()<=512&&url.scheme()=="https"&&url.query().is_none()&&url.fragment().is_none()&&url.username().is_empty()&&url.password().is_none(),"DOI registry locator exceeds reviewed bounds");Ok(url)
}
/// A lossy generic CSL projection is useful for import, but is not proof of
/// complete authorship or an unambiguous year. Recheck the raw registry fields.
fn reviewed_exact_parts(parts:&Value)->Option<u16>{
    let dates=parts.as_array()?;if dates.len()!=1{return None}let p=dates[0].as_array()?;
    if !(1..=3).contains(&p.len()){return None}
    let year=p[0].as_u64().and_then(|v|u16::try_from(v).ok()).filter(|v|(1000..=2999).contains(v))?;
    if p.len()>=2{let month=p[1].as_u64().filter(|v|(1..=12).contains(v))?;if p.len()==3{
        let limit=match month{2 if year%4==0&&(year%100!=0||year%400==0)=>29,2=>28,4|6|9|11=>30,_=>31};
        p[2].as_u64().filter(|v|(1..=limit).contains(v))?;
    }}Some(year)
}
fn reviewed_registry_completeness(provider:IdentifierProvider,raw:&[u8],record:&Record)->Result<(bool,Option<u16>)>{
    let v:Value=serde_json::from_slice(raw)?;
    let nonempty=|v:&Value|v.as_str().is_some_and(|s|!s.trim().is_empty());
    let count=record.metadata.creators.len();
    let (authors,year)=match provider{
        IdentifierProvider::Crossref=>{
            let m=&v["message"];
            let authors=m["author"].as_array().is_some_and(|a|!a.is_empty()&&a.len()==count&&a.len()<=32&&a.iter().all(|n|nonempty(&n["literal"])||nonempty(&n["family"])));
            let date=&m["issued"];
            let year=if date.get("circa").is_none_or(|v|v.as_bool()==Some(false)){reviewed_exact_parts(&date["date-parts"])}else{None};
            (authors,year)
        },
        IdentifierProvider::Datacite=>{
            let m=&v["data"]["attributes"];
            let authors=m["creators"].as_array().is_some_and(|a|!a.is_empty()&&a.len()==count&&a.len()<=32&&a.iter().all(|n|{
                if n["nameType"]=="Organizational"{nonempty(&n["name"])}else if n.get("familyName").is_some(){nonempty(&n["familyName"])}else{nonempty(&n["name"])}
            }));
            let published=m["publicationYear"].as_u64().and_then(|v|u16::try_from(v).ok()).filter(|n|(1000..=2999).contains(n));
            let issued=m["dates"].as_array().into_iter().flatten().filter(|d|d["dateType"]=="Issued").collect::<Vec<_>>();
            let year=if issued.is_empty(){published}else{
                let raw=issued.iter().map(|d|d["date"].as_str()).collect::<Option<BTreeSet<_>>>();
                raw.filter(|s|s.len()==1).and_then(|s|{
                    let dt=date_value(s.first()?);
                    if dt.get("circa").is_some(){return None}
                    reviewed_exact_parts(&dt["date-parts"]).filter(|n|published.is_none_or(|p|p==*n))
                })
            };(authors,year)
        },_=>bail!("Unknown reviewed registry"),
    };Ok((authors,year))
}
fn project_reviewed_doi(provider:IdentifierProvider,doi:&str,raw:&[u8],retrieved_unix_ms:i64)->Result<ReviewedDoiRegistryReceipt>{
    let url=reviewed_doi_url(provider,doi)?;ensure!(!raw.is_empty()&&raw.len()<=REVIEWED_DOI_MAX_RESPONSE&&retrieved_unix_ms>0,"Invalid DOI receipt body or timestamp");
    let record=parse_identifier_response(&Identifier{kind:IdentifierKind::Doi,value:doi.into()},provider,raw)?;
    ensure!(record.metadata.doi.as_deref().and_then(normalize_doi).as_deref()==Some(doi),"Returned DOI differs from requested identity");
    use sha2::{Digest,Sha256};let response_sha256=hex::encode(Sha256::digest(raw));
    ensure!(record.metadata.extra.get("identifier_response_sha256")==Some(&response_sha256),"DOI parser receipt mismatch");
    let (complete_authors,exact_year)=reviewed_registry_completeness(provider,raw,&record)?;
    Ok(ReviewedDoiRegistryReceipt{provider,source_url:url.to_string(),response_sha256,retrieved_unix_ms,record,complete_authors,exact_year})
}
/// Trusted host transport; only this exact canonical DOI is disclosed to the
/// chosen fixed Crossref OR DataCite endpoint. Route is frozen by the caller.
/// No implicit provider fallback, redirects, retry, arbitrary URL, attachment
/// download or credential. Cancellation during blocking HTTP is bounded by
/// the finite timeout; partial bytes are never treated as verified evidence.
pub fn resolve_reviewed_doi_registry(doi:&str,provider:IdentifierProvider,route:&litshop_network::ResolvedRoute,cancel:&std::sync::atomic::AtomicBool)->Result<ReviewedDoiRegistryReceipt>{
    use std::sync::{Mutex,TryLockError,atomic::Ordering};use std::time::{Instant,SystemTime,UNIX_EPOCH};
    let live=||!cancel.load(Ordering::Acquire);ensure!(live(),"DOI lookup cancelled");let url=reviewed_doi_url(provider,doi)?;let deadline=Instant::now()+Duration::from_secs(25);
    static DATACITE_SLOT:Mutex<Option<Instant>>=Mutex::new(None);
    let mut slot=if provider==IdentifierProvider::Crossref{super::literature_search::service_slot(super::literature_search::SearchProvider::Crossref,cancel,deadline)?}else{
        loop{ensure!(live()&&Instant::now()<deadline,"DOI provider busy or cancelled");match DATACITE_SLOT.try_lock(){Ok(g)if g.is_none_or(|last|last.elapsed()>=Duration::from_secs(1))=>break g,Ok(_)=>{},Err(TryLockError::WouldBlock)=>{},Err(TryLockError::Poisoned(_))=>bail!("DOI provider unavailable")};std::thread::sleep(Duration::from_millis(50));}
    };
    let remaining=deadline.saturating_duration_since(Instant::now()).min(Duration::from_secs(20));ensure!(!remaining.is_zero()&&live(),"DOI lookup cancelled or expired");
    let client=route.blocking_client_builder()?.https_only(true).connect_timeout(remaining.min(Duration::from_secs(7))).timeout(remaining).redirect(reqwest::redirect::Policy::none()).retry(reqwest::retry::never()).user_agent("litshop/0.2 reviewed bibliography verification").build().map_err(|_|anyhow!("DOI network client unavailable"))?;
    ensure!(live(),"DOI lookup cancelled");*slot=Some(Instant::now());let mut response=client.get(url).header(reqwest::header::ACCEPT,"application/json").send().map_err(|_|anyhow!("DOI registry request failed"))?;
    ensure!(live()&&response.status().is_success()&&response.content_length().is_none_or(|n|n<=REVIEWED_DOI_MAX_RESPONSE as u64),"DOI registry response unavailable or oversized");
    let mut bytes=Vec::new();let mut buffer=[0u8;8192];loop{ensure!(live()&&Instant::now()<deadline,"DOI lookup cancelled or expired");let n=response.read(&mut buffer).map_err(|_|anyhow!("DOI registry response incomplete"))?;if n==0{break}ensure!(bytes.len()+n<=REVIEWED_DOI_MAX_RESPONSE,"DOI response exceeds review bound");bytes.extend_from_slice(&buffer[..n]);}
    ensure!(live()&&Instant::now()<deadline,"DOI lookup cancelled or expired");let t=i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;project_reviewed_doi(provider,doi,&bytes,t)
}

#[cfg(test)]
mod reviewed_doi_tests{
    use super::*;
    use sha2::Digest;
    #[test]
    fn fixed_exact_doi_raw_receipt_and_cancel_without_network()->Result<()>{
        let raw=br#"{"message":{"DOI":"10.1234/example","title":["Example"],"author":[{"given":"A","family":"Author"}],"container-title":["Fixture Journal"],"issued":{"date-parts":[[2024]]},"type":"journal-article"}}"#;
        let r=project_reviewed_doi(IdentifierProvider::Crossref,"10.1234/example",raw,123)?;
        assert_eq!(r.provider(),IdentifierProvider::Crossref);assert!(r.complete_authors());assert_eq!(r.exact_year(),Some(2024));assert!(r.source_url().starts_with("https://api.crossref.org/works/"));assert_eq!(r.response_sha256(),hex::encode(sha2::Sha256::digest(raw)));assert_eq!(r.record().metadata.doi.as_deref(),Some("10.1234/example"));
        assert!(project_reviewed_doi(IdentifierProvider::Crossref,"10.1234/wrong",raw,123).is_err());assert!(project_reviewed_doi(IdentifierProvider::Pubmed,"10.1234/example",raw,123).is_err());assert!(reviewed_doi_url(IdentifierProvider::Crossref,"https://doi.org/10.1234/example").is_err());
        let dc=br#"{"data":{"id":"10.1234/example","attributes":{"doi":"10.1234/example","titles":[{"title":"Example data"}],"creators":[{"name":"Author, A","givenName":"A","familyName":"Author","nameType":"Personal"}],"publisher":"Fixture Publisher","publicationYear":2024,"types":{"resourceTypeGeneral":"Dataset"}}}}"#;
        let dc_receipt=project_reviewed_doi(IdentifierProvider::Datacite,"10.1234/example",dc,125)?;
        assert_eq!(dc_receipt.provider(),IdentifierProvider::Datacite);assert!(dc_receipt.complete_authors());assert_eq!(dc_receipt.exact_year(),Some(2024));assert!(dc_receipt.source_url().starts_with("https://api.datacite.org/dois/"));
        assert_eq!(dc_receipt.response_sha256(),hex::encode(sha2::Sha256::digest(dc)));assert_eq!(dc_receipt.record().metadata.doi.as_deref(),Some("10.1234/example"));
        let mut swapped:Value=serde_json::from_slice(dc)?;swapped["data"]["id"]=json!("10.1234/other");
        assert!(project_reviewed_doi(IdentifierProvider::Datacite,"10.1234/example",&serde_json::to_vec(&swapped)?,125).is_err());
        let mut lossy:Value=serde_json::from_slice(raw)?;lossy["message"]["author"].as_array_mut().unwrap().push(json!({}));lossy["message"]["issued"]=json!({"date-parts":[[2024],[2025]]});
        let r=project_reviewed_doi(IdentifierProvider::Crossref,"10.1234/example",&serde_json::to_vec(&lossy)?,124)?;
        assert!(!r.complete_authors()&&r.exact_year().is_none());
        let mut range:Value=serde_json::from_slice(dc)?;range["data"]["attributes"]["dates"]=json!([{"dateType":"Issued","date":"2024/2025"}]);
        let r=project_reviewed_doi(IdentifierProvider::Datacite,"10.1234/example",&serde_json::to_vec(&range)?,124)?;assert!(r.exact_year().is_none());
        let cancel=std::sync::atomic::AtomicBool::new(true);for p in [IdentifierProvider::Crossref,IdentifierProvider::Datacite]{assert!(resolve_reviewed_doi_registry("10.1234/example",p,&litshop_network::ResolvedRoute::direct(),&cancel).is_err());}Ok(())
    }
}

/// Explicit public lookup, fixed HTTPS provider destinations, no full-text fetch.
pub fn resolve_identifier(identifier: &Identifier) -> Result<Record> {
    let id = canonical(identifier)?;
    let provider = match identifier.kind {
        IdentifierKind::Doi => IdentifierProvider::Crossref,
        IdentifierKind::Isbn => IdentifierProvider::OpenLibrary,
        IdentifierKind::Pmid => IdentifierProvider::Pubmed,
        IdentifierKind::Arxiv => IdentifierProvider::Arxiv,
    };
    match fetch_registry(registry_url(provider, &id)?) {
        Ok(bytes) => parse_identifier_response(identifier, provider, &bytes),
        Err(err)
            if provider == IdentifierProvider::Crossref
                && err
                    .downcast_ref::<reqwest::Error>()
                    .and_then(reqwest::Error::status)
                    == Some(reqwest::StatusCode::NOT_FOUND) =>
        {
            let p = IdentifierProvider::Datacite;
            let bytes = fetch_registry(registry_url(p, &id)?)
                .context("DOI not found in Crossref; DataCite lookup failed")?;
            parse_identifier_response(identifier, p, &bytes)
        }
        Err(err) => Err(err),
    }
}
