//! EndNote tagged/reference and XML interchange, data only. Never opens
//! attachments or executes styles, XML declarations or foreign entities.
use super::{csl_record, ris_author_csl, Record};
use anyhow::{bail, ensure, Result};
use litshop_core::identifier::{normalize_doi, normalize_isbn};
use serde_json::json;
use std::collections::BTreeMap;
fn typ(s: &str) -> &str {
    match s.trim().to_ascii_lowercase().as_str() {
        "journal article" | "17" => "article-journal",
        "book" | "6" => "book",
        "book section" | "5" => "chapter",
        "thesis" | "32" => "thesis",
        "conference paper" | "conference proceedings" | "10" => "paper-conference",
        "report" | "27" => "report",
        "web page" | "webpage" | "12" => "webpage",
        "magazine article" => "article-magazine",
        "newspaper article" => "article-newspaper",
        "patent" => "patent",
        "dataset" => "dataset",
        _ => "document",
    }
}
type Fields = BTreeMap<String, Vec<String>>;
fn value<'a>(f: &'a Fields, k: &str) -> Option<&'a str> {
    f.get(k)?
        .first()
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
}
fn put(f: &mut Fields, k: &str, v: String) {
    f.entry(k.to_owned()).or_default().push(v);
}
fn record(f: &Fields, raw_key: &str) -> Result<Record> {
    let title =
        value(f, "title").ok_or_else(|| anyhow::anyhow!("EndNote reference missing title"))?;
    let mut v = json!({"title":title,"type":typ(value(f,"type").unwrap_or(""))});
    for k in ["author", "editor", "translator"] {
        if k == "author" {
            if let Some(order) = f.get("author_order") {
                let a = order
                    .iter()
                    .filter_map(|pos| {
                        let (field, index) = pos.split_once(':')?;
                        let value = f.get(field)?.get(index.parse::<usize>().ok()?)?;
                        Some(if field == "author_literal" {
                            json!({"literal":value})
                        } else {
                            ris_author_csl(value)
                        })
                    })
                    .collect::<Vec<_>>();
                v[k] = json!(a);
                continue;
            }
        }
        if let Some(a) = f.get(k) {
            v[k] = json!(a.iter().map(|s| ris_author_csl(s)).collect::<Vec<_>>());
        }
    }
    for (k, dest) in [
        ("date", "date"),
        ("publication", "container-title"),
        ("publisher", "publisher"),
        ("place", "publisher-place"),
        ("volume", "volume"),
        ("issue", "issue"),
        ("pages", "page"),
        ("doi", "DOI"),
        ("url", "URL"),
        ("abstract", "abstract"),
        ("language", "language"),
        ("edition", "edition"),
        ("pmid", "PMID"),
        ("series", "collection-title"),
        ("archive_location", "archive_location"),
        ("call_number", "callNumber"),
        ("accession", "accessionNumber"),
        ("rights", "rights"),
        ("genre", "genre"),
    ] {
        if let Some(s) = value(f, k) {
            v[dest] = json!(s);
        }
    }
    // Refer/BibIX traditionally uses %R as a type/genre; contemporary
    // EndNote exports also use it for DOI. Validate before assigning semantics.
    if raw_key == "endnote_tagged_fields" {
        if let Some(raw) = value(f, "doi") {
            if normalize_doi(raw).is_none() {
                v.as_object_mut().unwrap().remove("DOI");
                v["genre"] = json!(raw);
            }
        }
        if let Some(extra) = f.get("extra") {
            let lines = extra.join("\n");
            if v.get("DOI").is_none() {
                if let Some(doi) = lines.lines().find_map(|line| {
                    let (k, value) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("DOI")
                        .then(|| normalize_doi(value))
                        .flatten()
                }) {
                    v["DOI"] = json!(doi);
                }
            }
            v["extra"] = json!(lines);
        }
        if let Some(alternate) = value(f, "alternate_date") {
            if let Some(date) = value(f, "date") {
                if alternate.starts_with(date) && alternate.len() > date.len() {
                    v["date"] = json!(alternate);
                }
            } else {
                v["date"] = json!(alternate);
            }
        }
    }
    if let Some(a) = f.get("serial") {
        for s in a {
            if let Some(isbn) = normalize_isbn(s) {
                v["ISBN"] = json!(isbn);
            } else if s.trim().len() == 9 && s.as_bytes().get(4) == Some(&b'-') {
                v["ISSN"] = json!(s);
            } else {
                v["ISBN"] = json!(s);
            }
        }
    }
    if let Some(a) = f.get("keyword") {
        v["keyword"] = json!(a
            .iter()
            .flat_map(|s| s.lines())
            .collect::<Vec<_>>()
            .join(";"));
    }
    let mut r = csl_record(&v)?;
    if let Some(notes) = f.get("notes") {
        r.notes = notes.clone();
        super::validate_notes(&r.notes)?;
    }
    r.metadata
        .extra
        .insert(raw_key.into(), serde_json::to_string(f)?);
    Ok(r)
}
pub fn parse_tagged(text: &str) -> Result<Vec<Record>> {
    let mut out = vec![];
    let mut f = Fields::new();
    let mut last: Option<(String, usize)> = None;
    for l in text.trim_start_matches('\u{feff}').lines() {
        if l.trim().is_empty() {
            if !f.is_empty() {
                out.push(record(&f, "endnote_tagged_fields")?);
                f.clear();
            }
            last = None;
            continue;
        }
        if l.starts_with('%') && l.as_bytes().get(2) == Some(&b' ') {
            let code = &l[1..2];
            let s = l[3..].trim().to_owned();
            if code == "0" && !f.is_empty() {
                out.push(record(&f, "endnote_tagged_fields")?);
                f.clear();
            }
            let k = match code {
                "0" => "type",
                "T" => "title",
                "A" => "author",
                "Q" => "author_literal",
                "E" => "editor",
                "Y" => "translator",
                "D" => "date",
                "8" => "alternate_date",
                "J" | "B" => "publication",
                "I" => "publisher",
                "C" => "place",
                "V" => "volume",
                "N" => "issue",
                "P" => "pages",
                "R" => "doi",
                "U" => "url",
                "X" => "abstract",
                "G" => "language",
                "K" => "keyword",
                "@" => "serial",
                "7" => "edition",
                "Z" => "notes",
                "H" | "O" => "extra",
                "S" => "series",
                "W" => "archive_location",
                "*" => "rights",
                "L" => "call_number",
                "M" => "accession",
                "9" => "genre",
                _ => code,
            };
            put(&mut f, k, s);
            let index = f[k].len() - 1;
            if matches!(k, "author" | "author_literal") {
                put(&mut f, "author_order", format!("{k}:{index}"));
            }
            last = Some((k.into(), index));
        } else if let Some((k, i)) = &last {
            let s = &mut f.get_mut(k).unwrap()[*i];
            s.push('\n');
            s.push_str(l.trim());
        } else {
            bail!("invalid EndNote tagged field");
        }
    }
    if !f.is_empty() {
        out.push(record(&f, "endnote_tagged_fields")?);
    }
    Ok(out)
}
pub fn parse_xml(text: &str) -> Result<Vec<Record>> {
    use quick_xml::{events::Event, Reader};
    ensure!(text.len() <= 64 * 1024 * 1024, "EndNote XML too large");
    let mut reader = Reader::from_str(text.trim_start_matches('\u{feff}'));
    reader.config_mut().trim_text(false);
    let mut stack: Vec<String> = vec![];
    let mut field = Fields::new();
    let mut out = vec![];
    let mut active = false;
    let mut current: Option<(usize, String, String)> = None;
    loop {
        match reader.read_event()? {
            Event::Start(e) => {
                let n = std::str::from_utf8(e.local_name().as_ref())?.to_owned();
                stack.push(n.clone());
                ensure!(stack.len() <= 64, "XML nesting too large");
                if n == "record" {
                    ensure!(!active, "nested EndNote record");
                    active = true;
                    field.clear();
                }
                if active && current.is_none() {
                    let parent = stack.iter().rev().nth(1).map(String::as_str).unwrap_or("");
                    let key = match (parent, n.as_str()) {
                        (_, "ref-type") => Some("type"),
                        ("titles", "title") => Some("title"),
                        ("titles", "secondary-title") => Some("publication"),
                        ("periodical", "full-title") => Some("publication"),
                        ("authors", "author") => Some("author"),
                        ("secondary-authors", "author") => Some("editor"),
                        ("tertiary-authors", "author") => Some("translator"),
                        ("dates", "year") => Some("date"),
                        (_, "publisher") => Some("publisher"),
                        (_, "pub-location") => Some("place"),
                        (_, "volume") => Some("volume"),
                        (_, "number") => Some("issue"),
                        (_, "pages") => Some("pages"),
                        (_, "electronic-resource-num") => Some("doi"),
                        (_, "url") => Some("url"),
                        (_, "abstract") => Some("abstract"),
                        (_, "language") => Some("language"),
                        ("keywords", "keyword") => Some("keyword"),
                        (_, "isbn") | (_, "issn") => Some("serial"),
                        (_, "edition") => Some("edition"),
                        (_, "accession-num") => Some("accession-num"),
                        (_, "rec-number") => Some("rec-number"),
                        (_, "notes") => Some("notes"),
                        (_, "custom1")
                        | (_, "custom2")
                        | (_, "custom3")
                        | (_, "custom4")
                        | (_, "custom5")
                        | (_, "custom6")
                        | (_, "custom7")
                        | (_, "custom8") => Some(n.as_str()),
                        _ => None,
                    };
                    if let Some(k) = key {
                        let mut val = String::new();
                        if k == "type" {
                            for a in e.attributes() {
                                let a = a?;
                                if a.key.as_ref() == b"name" {
                                    val =
                                        a.decode_and_unescape_value(reader.decoder())?.into_owned();
                                }
                            }
                        }
                        current = Some((stack.len(), k.to_owned(), val));
                    }
                }
            }
            Event::Text(t) => {
                if let Some((_, k, v)) = &mut current {
                    let s = t.xml_content()?;
                    if k != "type" || v.is_empty() {
                        v.push_str(&s);
                    }
                    ensure!(v.len() <= 4 * 1024 * 1024, "EndNote field too large");
                }
            }
            Event::CData(t) => {
                if let Some((_, _, v)) = &mut current {
                    v.push_str(&t.decode()?);
                    ensure!(v.len() <= 4 * 1024 * 1024, "EndNote field too large");
                }
            }
            Event::GeneralRef(r) => {
                if let Some((_, _, v)) = &mut current {
                    let s = r.decode()?;
                    let esc = format!("&{s};");
                    v.push_str(&quick_xml::escape::unescape(&esc)?);
                }
            }
            Event::End(e) => {
                let n = std::str::from_utf8(e.local_name().as_ref())?.to_owned();
                if current
                    .as_ref()
                    .is_some_and(|(depth, _, _)| *depth == stack.len())
                {
                    let (_, k, v) = current.take().unwrap();
                    if !v.trim().is_empty() {
                        put(&mut field, &k, v.trim().to_owned());
                    }
                }
                if n == "record" {
                    ensure!(active, "record close without open");
                    out.push(record(&field, "endnote_xml_fields")?);
                    ensure!(out.len() <= 100_000, "too many EndNote references");
                    active = false;
                }
                stack.pop();
            }
            Event::DocType(_) => bail!("EndNote XML DTD is forbidden"),
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(!active && stack.is_empty(), "truncated EndNote XML");
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tagged_and_xml_metadata() -> Result<()> {
        let tagged="%0 Journal Article\n%A Doe, Jane\n%E Editor, Grace\n%T Evidence & methods\n%J Test journal\n%D 2024\n%V 12\n%P 10-20\n%R HTTPS://doi.org/10.1234/ED\n%K methods\n%Z unknown field\n\n%0 Book\n%T Book\n%@ 0-306-40615-2\n";
        let r = parse_tagged(tagged)?;
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].metadata.doi.as_deref(), Some("10.1234/ed"));
        assert_eq!(r[1].metadata.extra["ISBN"], "9780306406157");
        assert!(r[0].metadata.extra["endnote_tagged_fields"].contains("unknown field"));
        let xml = r#"<?xml version="1.0"?><xml><records><record><ref-type name="Journal Article">17</ref-type><contributors><authors><author><style face="normal">Doe, Jane</style></author></authors></contributors><titles><title><style>Evidence &amp; methods</style></title><secondary-title>Journal</secondary-title></titles><dates><year>2024</year></dates><electronic-resource-num>10.1234/ED</electronic-resource-num><keywords><keyword>methods</keyword></keywords><custom1>Unknown</custom1><urls><related-urls><url>https://example.org/a</url></related-urls></urls></record></records></xml>"#;
        let r = parse_xml(xml)?;
        assert_eq!(r[0].title, "Evidence & methods");
        assert_eq!(r[0].metadata.creators, ["Jane Doe"]);
        assert_eq!(r[0].metadata.doi.as_deref(), Some("10.1234/ed"));
        assert!(r[0].metadata.extra["endnote_xml_fields"].contains("Unknown"));
        assert!(
            parse_xml("<!DOCTYPE xml [<!ENTITY e SYSTEM 'file:///etc/passwd'>]><xml/>").is_err()
        );
        assert!(parse_xml("<xml><record>").is_err());
        Ok(())
    }
    #[test]
    fn refer_bibix_corporate_author_and_blank_records() -> Result<()> {
        let source="%0 Journal Article\n%A Doe, Jane\n%Q Research Institute, Division A\n%A Roe, Alex\n%T First evidence\n%D 2024\n%8 2024-02-03\n%R Research Report\n%H DOI: 10.1234/REFER\n%K alpha\n beta\n%Z Child note\n\n%T Untyped second evidence\n%Q Independent Organization\n";
        let records = parse_tagged(source)?;
        assert_eq!(records.len(), 2);
        let one = &records[0];
        assert_eq!(
            one.metadata.creators,
            ["Jane Doe", "Research Institute, Division A", "Alex Roe"]
        );
        assert_eq!(one.metadata.doi.as_deref(), Some("10.1234/refer"));
        assert_eq!(one.metadata.date.as_deref(), Some("2024-02-03"));
        assert_eq!(one.metadata.tags, ["alpha", "beta"]);
        assert_eq!(one.notes, ["Child note"]);
        let csl: serde_json::Value = serde_json::from_str(&one.metadata.extra["csl_json"])?;
        assert_eq!(
            csl["author"][1]["literal"],
            "Research Institute, Division A"
        );
        assert_eq!(csl["genre"], "Research Report");
        assert_eq!(records[1].metadata.creators, ["Independent Organization"]);
        Ok(())
    }
}
