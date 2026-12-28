//! Portable citation exports: CSL-JSON, BibTeX, RIS. Plain author/date and
//! title-first reference renderers are not implementations of the CSL engine.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CitationRecord {
    pub id: String,
    pub title: String,
    /// "Family, Given" (structured) or a literal display name.
    pub authors: Vec<String>,
    pub year: Option<u32>,
    pub doi: Option<String>,
    pub url: Option<String>,
    pub publication: Option<String>,
    pub item_type: Option<String>,
    pub volume: Option<String>,
    pub issue: Option<String>,
    pub pages: Option<String>,
    pub publisher: Option<String>,
    pub isbn: Option<String>,
}

impl CitationRecord {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(!self.id.trim().is_empty(), "citation id is empty");
        ensure!(!self.title.trim().is_empty(), "citation title is empty");
        ensure!(
            self.id.len() <= 512 && self.title.len() <= 65_536,
            "citation field too large"
        );
        ensure!(
            self.authors.len() <= 1024 && self.authors.iter().all(|s| s.len() <= 4096),
            "author field too large"
        );
        if let Some(year) = self.year {
            ensure!((1..=9999).contains(&year), "invalid citation year");
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CitationStyle {
    /// Simple readable reference. Not APA, MLA, Chicago, or another CSL style.
    PlainAuthorDate,
    /// Title first; useful for short references exported by the CLI.
    PlainTitleFirst,
}

fn item_type(record: &CitationRecord) -> &'static str {
    match record.item_type.as_deref().unwrap_or("") {
        "journalArticle" | "article-journal" => "article-journal",
        "book" => "book",
        "bookSection" | "chapter" => "chapter",
        "conferencePaper" | "paper-conference" => "paper-conference",
        "thesis" => "thesis",
        "webpage" | "webPage" => "webpage",
        "report" => "report",
        "videoRecording" | "motion_picture" => "motion_picture",
        "preprint" => "article",
        "dataset" => "dataset",
        "software" => "software",
        _ => "document",
    }
}

fn csl_name(author: &str) -> Value {
    if let Some((family, given)) = author.split_once(',') {
        if !family.trim().is_empty() && !given.trim().is_empty() && !given.contains(',') {
            return json!({"family": family.trim(), "given": given.trim()});
        }
    }
    // Preserve unknown ordering and corporate names rather than guessing.
    json!({"literal":author})
}

fn optional_pairs(record: &CitationRecord) -> [(&'static str, Option<&str>); 8] {
    [
        ("DOI", record.doi.as_deref()),
        ("URL", record.url.as_deref()),
        ("container-title", record.publication.as_deref()),
        ("volume", record.volume.as_deref()),
        ("issue", record.issue.as_deref()),
        ("page", record.pages.as_deref()),
        ("publisher", record.publisher.as_deref()),
        ("ISBN", record.isbn.as_deref()),
    ]
}

pub fn csl_item(record: &CitationRecord) -> Result<Value> {
    record.validate()?;
    let mut value = json!({"id":record.id, "type":item_type(record), "title":record.title});
    if !record.authors.is_empty() {
        value["author"] = Value::Array(record.authors.iter().map(|s| csl_name(s)).collect());
    }
    if let Some(year) = record.year {
        value["issued"] = json!({"date-parts": [[year]]});
    }
    for (k, v) in optional_pairs(record) {
        if let Some(v) = v {
            if !v.trim().is_empty() {
                value[k] = json!(v);
            }
        }
    }
    Ok(value)
}

fn validate_batch(records: &[CitationRecord]) -> Result<()> {
    let mut ids = HashSet::new();
    for r in records {
        r.validate()?;
        ensure!(ids.insert(&r.id), "duplicate citation id {}", r.id);
    }
    Ok(())
}

pub fn to_csl_json(records: &[CitationRecord]) -> Result<String> {
    validate_batch(records)?;
    let values: Vec<Value> = records.iter().map(csl_item).collect::<Result<_>>()?;
    Ok(serde_json::to_string_pretty(&values)?)
}

/// Values remain text, not BibTeX syntax. In particular braces, ampersands,
/// percent signs, and backslashes from imported metadata never become macros.
fn tex_escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '%' => out.push_str("\\%"),
            '#' => out.push_str("\\#"),
            '&' => out.push_str("\\&"),
            '_' => out.push_str("\\_"),
            '$' => out.push_str("\\$"),
            '^' => out.push_str("\\textasciicircum{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn bib_key(id: &str) -> String {
    // Hex-encoding every unsafe byte is unambiguous, including UTF-8 and
    // separator characters. Safe UUID-like IDs are retained.
    let mut out = String::from("lit-");
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(b as char);
        } else {
            out.push_str(&format!("_{b:02x}"));
        }
    }
    out
}

pub fn to_bibtex(records: &[CitationRecord]) -> Result<String> {
    render_bibtex(records, false)
}

/// Explicit native citation keys: strict ASCII subset, emitted without rewriting.
pub fn to_bibtex_with_keys(records: &[CitationRecord]) -> Result<String> {
    ensure!(records.iter().all(|r| valid_citation_key(&r.id)), "invalid explicit citation key");
    render_bibtex(records, true)
}
pub fn valid_citation_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}
fn render_bibtex(records: &[CitationRecord], explicit_keys: bool) -> Result<String> {
    validate_batch(records)?;
    let mut out = String::new();
    for record in records {
        let kind = match item_type(record) {
            "article-journal" => "article",
            "book" => "book",
            "chapter" => "incollection",
            "paper-conference" => "inproceedings",
            "thesis" => "phdthesis",
            "report" => "techreport",
            _ => "misc",
        };
        out.push_str(&format!("@{}{{{},\n", kind, if explicit_keys { record.id.clone() } else { bib_key(&record.id) }));
        let mut fields = vec![("title", tex_escape(&record.title))];
        if !record.authors.is_empty() {
            // Preserve literal corporate or uncertain names as a single author.
            let names = record
                .authors
                .iter()
                .map(|s| {
                    if csl_name(s).get("family").is_some() {
                        tex_escape(s)
                    } else {
                        format!("{{{}}}", tex_escape(s))
                    }
                })
                .collect::<Vec<_>>();
            fields.push(("author", names.join(" and ")));
        }
        if let Some(year) = record.year {
            fields.push(("year", year.to_string()));
        }
        for (key, value) in [
            ("doi", record.doi.as_deref()),
            ("url", record.url.as_deref()),
            (
                if kind == "article" {
                    "journal"
                } else {
                    "booktitle"
                },
                record.publication.as_deref(),
            ),
            ("volume", record.volume.as_deref()),
            ("number", record.issue.as_deref()),
            ("pages", record.pages.as_deref()),
            ("publisher", record.publisher.as_deref()),
            ("isbn", record.isbn.as_deref()),
        ] {
            if let Some(v) = value {
                if !v.trim().is_empty() {
                    fields.push((key, tex_escape(v)));
                }
            }
        }
        for (key, value) in fields {
            out.push_str(&format!("  {key} = {{{value}}},\n"));
        }
        out.push_str("}\n\n");
    }
    Ok(out)
}

fn line_value(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
}

fn ris_field(out: &mut String, tag: &str, value: &str) {
    if !value.trim().is_empty() {
        out.push_str(&format!("{tag}  - {}\n", line_value(value)));
    }
}

pub fn to_ris(records: &[CitationRecord]) -> Result<String> {
    validate_batch(records)?;
    let mut out = String::new();
    for record in records {
        let kind = match item_type(record) {
            "article-journal" => "JOUR",
            "book" => "BOOK",
            "chapter" => "CHAP",
            "paper-conference" => "CPAPER",
            "thesis" => "THES",
            "webpage" => "ELEC",
            "report" => "RPRT",
            "motion_picture" => "VIDEO",
            "dataset" => "DATA",
            _ => "GEN",
        };
        ris_field(&mut out, "TY", kind);
        ris_field(&mut out, "ID", &record.id);
        ris_field(&mut out, "TI", &record.title);
        for author in &record.authors {
            ris_field(&mut out, "AU", author);
        }
        if let Some(year) = record.year {
            ris_field(&mut out, "PY", &year.to_string());
        }
        for (tag, value) in [
            ("DO", record.doi.as_deref()),
            ("UR", record.url.as_deref()),
            ("T2", record.publication.as_deref()),
            ("VL", record.volume.as_deref()),
            ("IS", record.issue.as_deref()),
            ("PB", record.publisher.as_deref()),
            ("SN", record.isbn.as_deref()),
        ] {
            if let Some(v) = value {
                ris_field(&mut out, tag, v);
            }
        }
        if let Some(pages) = record.pages.as_deref() {
            if let Some((start, end)) = pages.split_once('-') {
                ris_field(&mut out, "SP", start);
                ris_field(&mut out, "EP", end);
            } else {
                ris_field(&mut out, "SP", pages);
            }
        }
        out.push_str("ER  - \n\n");
    }
    Ok(out)
}

pub fn format_reference(record: &CitationRecord, style: CitationStyle) -> Result<String> {
    record.validate()?;
    let authors = record
        .authors
        .iter()
        .map(|s| line_value(s))
        .collect::<Vec<_>>()
        .join("; ");
    let year = record.year.map(|y| format!(" ({y})")).unwrap_or_default();
    let title = line_value(&record.title);
    let mut parts = Vec::new();
    match style {
        CitationStyle::PlainAuthorDate => {
            if !authors.is_empty() {
                parts.push(format!("{authors}{year}"));
            } else if !year.is_empty() {
                parts.push(year.trim().into());
            }
            parts.push(title);
        }
        CitationStyle::PlainTitleFirst => {
            parts.push(title);
            if !authors.is_empty() || !year.is_empty() {
                parts.push(format!("{authors}{year}").trim().into());
            }
        }
    }
    if let Some(p) = &record.publication {
        if !p.trim().is_empty() {
            parts.push(line_value(p));
        }
    }
    if let Some(d) = &record.doi {
        if !d.trim().is_empty() {
            parts.push(format!("DOI: {}", line_value(d)));
        }
    } else if let Some(u) = &record.url {
        if !u.trim().is_empty() {
            parts.push(line_value(u));
        }
    }
    Ok(parts.join(". "))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> CitationRecord {
        CitationRecord {
            id: "paper_1".into(),
            title: "中文 & Study".into(),
            authors: vec!["Doe, Jane".into(), "World Health Organization".into()],
            year: Some(2025),
            item_type: Some("journalArticle".into()),
            doi: Some("10.0000/test".into()),
            ..Default::default()
        }
    }
    #[test]
    fn csl_structured_and_literal_author() {
        let parsed: Value = serde_json::from_str(&to_csl_json(&[record()]).unwrap()).unwrap();
        assert_eq!(parsed[0]["type"], "article-journal");
        assert_eq!(parsed[0]["issued"]["date-parts"][0][0], 2025);
        assert_eq!(parsed[0]["author"][0]["family"], "Doe");
        assert_eq!(
            parsed[0]["author"][1]["literal"],
            "World Health Organization"
        );
    }
    #[test]
    fn citation_formats_escape() {
        let r = CitationRecord {
            title: "x{y}%\nER  - forged".into(),
            ..record()
        };
        let bib = to_bibtex(&[r.clone()]).unwrap();
        assert!(bib.contains("x\\{y\\}\\% ER  - forged"));
        assert!(!bib.contains("paper_1,"));
        let ris = to_ris(&[r]).unwrap();
        assert_eq!(ris.lines().filter(|s| s.starts_with("ER  - ")).count(), 1);
    }
    #[test]
    fn duplicate_ids_rejected() {
        assert!(to_csl_json(&[record(), record()]).is_err());
    }
    #[test]
    fn plain_reference_omits_missing_data() {
        let r = CitationRecord::new("1", "Title only");
        assert_eq!(
            format_reference(&r, CitationStyle::PlainAuthorDate).unwrap(),
            "Title only"
        );
    }
}
