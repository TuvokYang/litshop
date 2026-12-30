//! Portable metadata-only exports. Uses the native CSL projection; arbitrary
//! source metadata, account linkage, file paths and attachments are not exported.
use crate::{unit_to_csl, CitationSource, CITATION_KEY_STATUS_FIELD};
use crate::citation_key::{portable_key,MAX_PROJECTED_KEY};
use anyhow::{anyhow, bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap,BTreeSet};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BibliographyFormat {
    CslJson,
    Ris,
    /// Historical alias for the modern BibLaTeX-oriented output.
    BibTex,
    #[serde(rename = "biblatex")]
    BibLatex,
    #[serde(rename = "bibtex_classic")]
    BibTexClassic,
    EndNoteTagged,
    Csv,
}

/// Export only explicitly selected native units, in caller-supplied order.
/// Format-specific metadata limitations apply; .lit remains the lossless format.
pub fn export_bibliography(
    source: &impl CitationSource,
    ids: &[String],
    format: BibliographyFormat,
) -> Result<String> {
    export_bibliography_with_notes(source, ids, format, false)
}
/// Explicitly opt in to sharing native child note text. Unselected file
/// resources, note attachments and account paths are never exported.
pub fn export_bibliography_with_notes(
    source: &impl CitationSource,
    ids: &[String],
    format: BibliographyFormat,
    include_notes: bool,
) -> Result<String> {
    ensure!(!(format==BibliographyFormat::Csv&&include_notes),"CSV is metadata-only; use a note-capable interchange format");
    ensure!(
        !ids.is_empty() && ids.len() <= 100_000,
        "select 1–100000 units"
    );
    let mut seen = BTreeSet::new();
    let values = ids
        .iter()
        .map(|id| {
            ensure!(seen.insert(id), "duplicate export unit ID");
            let manifest = source.load_unit(id)?;
            let mut csl = unit_to_csl(&manifest);
            if include_notes {
                let notes = manifest
                    .notes
                    .iter()
                    .map(|n| n.text.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .collect::<Vec<_>>();
                if !notes.is_empty() {
                    // Standard CSL note plus independent extension for native
                    // reimport of separately authored child notes.
                    csl["note"] = serde_json::json!(notes.join("\n\n"));
                    csl["lit-notes"] = serde_json::json!(notes);
                }
            }
            Ok(csl)
        })
        .collect::<Result<Vec<_>>>()?;
    export_projected_bibliography(&values,format,64*1024*1024)
}

/// Render already-authorized, allowlisted CSL projections. This renderer is
/// not an authorization boundary: callers must create their own safe DTOs.
/// Bounds apply before a new record is appended and before returning output.
pub fn export_projected_bibliography(values:&[Value],format:BibliographyFormat,max_output:usize)->Result<String>{
    ensure!(!values.is_empty()&&values.len()<=100_000&&max_output>0&&max_output<=64*1024*1024,"invalid projected bibliography budget");
    if format == BibliographyFormat::CslJson {
        let out = serde_json::to_string_pretty(values)?;
        ensure!(
            out.len() <= max_output,
            "bibliography export exceeds output budget"
        );
        return Ok(out);
    }
    let mut out = String::new();
    let mut keys = BTreeMap::<String,(String,String)>::new();
    if format==BibliographyFormat::Csv{
        csv_row(&mut out,&["id","citation-key","type","title","author","editor","translator","issued","container-title","publisher","publisher-place","edition","volume","issue","page","DOI","URL","ISBN","ISSN","language"]);
    }
    for (index,v) in values.iter().enumerate() {
        let label=record_label(v,index);
        let mut checked_key=None;
        if matches!(format, BibliographyFormat::BibTex | BibliographyFormat::BibLatex | BibliographyFormat::BibTexClassic) {
            let issued = &v["issued"];
            ensure!(!(issued.get("circa").is_some_and(|v|v==true||v==1||v=="true")
                && issued["date-parts"].as_array().is_some_and(|a|a.len()>1)),
                "CSL approximate date intervals cannot be faithfully mapped to a BibLaTeX endpoint qualifier; export CSL JSON instead");
            checked_key=Some(bib_key(v,&label)?);
        }else if format==BibliographyFormat::Csv{
            checked_key=explicit_key(v,&label)?.map(str::to_owned);
            ensure!(!checked_key.as_deref().is_some_and(|key|key.starts_with('-')),
                "{label} has a citation key that CSV spreadsheet protection would change; export BibTeX or CSL JSON to preserve the exact spelling");
        }
        if let Some(key)=checked_key.as_ref(){
            let folded=key.to_ascii_lowercase();
            if let Some((prior,prior_label))=keys.get(&folded){
                if prior==key{
                    bail!("Duplicate bibliography citation key '{key}' in {prior_label} and {label}; edit one citation key before export");
                }else{
                    bail!("Bibliography citation keys '{prior}' and '{key}' differ only by ASCII case in {prior_label} and {label}; some tools treat these as a collision. Preserve spelling and edit one key before export");
                }
            }
            keys.insert(folded,(key.clone(),label));
        }
        match format {
            BibliographyFormat::Ris => ris(v, &mut out),
            BibliographyFormat::BibTex | BibliographyFormat::BibLatex | BibliographyFormat::BibTexClassic => bib(v, checked_key.as_deref().ok_or_else(||anyhow!("bibliography key was not validated"))?, &mut out, format == BibliographyFormat::BibTexClassic),
            BibliographyFormat::EndNoteTagged => endnote(v, &mut out),
            BibliographyFormat::Csv => csv_record(v,&mut out),
            BibliographyFormat::CslJson => unreachable!(),
        }
        ensure!(
            out.len() <= max_output,
            "bibliography export exceeds output budget"
        );
    }
    Ok(out)
}
// CSV is an explicitly native metadata projection, not an assertion of
// Zotero CSV translator parity. Quote all fields and neutralize formula
// prefixes when opening the exported text in a spreadsheet.
fn csv_row(out:&mut String,cells:&[&str]){
    for (i,cell) in cells.iter().enumerate(){
        if i>0{out.push(',');}
        out.push('"');
        if cell.trim_start_matches(|c:char|c.is_whitespace()||c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')).starts_with(['=','+','-','@'])||cell.starts_with(['\t','\r','\n']){out.push('\'');}
        out.push_str(&cell.replace('"',"\"\""));out.push('"');
    }
    out.push_str("\r\n");
}
fn csv_record(v:&Value,out:&mut String){
    let names_for=|role|names(v,role).into_iter().map(|(s,_)|s).collect::<Vec<_>>().join("; ");
    let author=names_for("author");let editor=names_for("editor");let translator=names_for("translator");
    let date=portable_date(v).map(|(s,_)|s).unwrap_or_default();
    let mut cells=vec![get(v,"id").unwrap_or(""),get(v,"citation-key").unwrap_or(""),get(v,"type").unwrap_or(""),get(v,"title").unwrap_or(""),&author,&editor,&translator,&date];
    for k in ["container-title","publisher","publisher-place","edition","volume","issue","page","DOI","URL","ISBN","ISSN","language"]{cells.push(get(v,k).unwrap_or(""));}
    csv_row(out,&cells);
}
fn note_values(v: &Value) -> Vec<&str> {
    v.get("lit-notes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}
fn get<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str().filter(|s| !s.trim().is_empty())
}
fn names(v: &Value, k: &str) -> Vec<(String, bool)> {
    v.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|n| {
            if let Some(s) = get(n, "literal") {
                Some((s.to_owned(), true))
            } else {
                let family = get(n, "family").unwrap_or("");
                let particle = get(n, "non-dropping-particle").unwrap_or("");
                let dropping = get(n, "dropping-particle").unwrap_or("");
                let f = [dropping, particle, family]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                let g = get(n, "given").unwrap_or("");
                let suffix = get(n, "suffix").unwrap_or("");
                if f.is_empty() && g.is_empty() {
                    None
                } else {
                    Some((
                        [f.as_str(), suffix, g]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(", "),
                        false,
                    ))
                }
            }
        })
        .collect()
}
/// A portable date string and whether it is one unqualified exact calendar
/// endpoint. RIS/legacy BibTeX year fields must not turn an interval, circa or
/// literal date into an apparently exact first year. Standard CSL JSON and
/// the native unit retain the entire original typed date object.
fn portable_date(v: &Value) -> Option<(String, bool)> {
    portable_date_field(v, "issued")
}

/// Apply the same exact/qualified date handling to other CSL date variables.
fn portable_date_field(v: &Value, field: &str) -> Option<(String, bool)> {
    let issued = v.get(field)?;
    let circa = issued
        .get("circa")
        .is_some_and(|v| v == true || v == 1 || v == "true");
    let typed = issued.get("date-parts").and_then(super::checked_csl_parts);
    if issued.get("date-parts").is_some() && typed.is_none() {
        return Some((format!("invalid source date components: {issued}"), false));
    }
    if let Some(parts) = typed {
        // A source can contain contradictory raw and typed dates. The
        // document renderer refuses that conflict; lossy portable exports
        // must not select one as an apparently exact legacy year either.
        if let Some(raw) = issued.get("raw") {
            let parsed = raw.as_str().and_then(super::date_parts);
            let consistent = parsed.as_ref().is_some_and(|p| {
                super::checked_csl_parts(&p["date-parts"]).as_ref() == Some(&parts)
                    && !(p.get("circa").is_some_and(|c| c == true)
                        && issued.get("circa").is_some()
                        && !circa)
            });
            if !consistent {
                return Some((format!("conflicting source dates: {issued}"), false));
            }
        }
        let format = |p: &[i32]| match p {
            [y] => format!("{y:04}"),
            [y, m] => format!("{y:04}-{m:02}"),
            [y, m, d] => format!("{y:04}-{m:02}-{d:02}"),
            _ => unreachable!(),
        };
        let value = parts
            .iter()
            .map(|p| format(p))
            .collect::<Vec<_>>()
            .join("/");
        return Some(if circa {
            if parts.len() == 1 {
                (format!("{value}~"), false)
            } else {
                (format!("circa {value}"), false)
            }
        } else {
            (value, parts.len() == 1)
        });
    }
    if let Some(raw) = issued
        .get("raw")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        // Preserve raw source spelling rather than invent an exact date when
        // the raw data is malformed, approximate or otherwise unsupported.
        let parsed = super::date_parts(raw);
        let exact = parsed.as_ref().is_some_and(|d| {
            d["date-parts"].as_array().is_some_and(|v| v.len() == 1) && d.get("circa").is_none()
        }) && !circa;
        return Some(if circa && !raw.ends_with('~') {
            (format!("circa {raw}"), false)
        } else {
            (raw.to_owned(), exact)
        });
    }
    if let Some(literal) = issued
        .get("literal")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return Some((literal.to_owned(), false));
    }
    // A malformed structured source date is not an authority to emit a year.
    // Keep its known object available as literal text in these lossy formats.
    issued
        .get("date-parts")
        .map(|_| (issued.to_string(), false))
}

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
// Single-line fields prevent injected RIS/EndNote tags. Exact raw multiline
// strings remain in .lit/CSL JSON, rather than ambiguous tagged continuations.
fn line(out: &mut String, tag: &str, value: &str) {
    let value = clean(value);
    if !value.is_empty() {
        out.push_str(tag);
        out.push_str(&value);
        out.push('\n');
    }
}
fn ris(v: &Value, out: &mut String) {
    let ty = match get(v, "type").unwrap_or("") {
        "article-journal" => "JOUR",
        "book" => "BOOK",
        "chapter" => "CHAP",
        "thesis" => "THES",
        "paper-conference" => "CPAPER",
        "report" => "RPRT",
        "webpage" | "post-weblog" => "ELEC",
        "article-magazine" => "MGZN",
        "article-newspaper" => "NEWS",
        "motion_picture" => "VIDEO",
        "patent" => "PAT",
        "dataset" => "DATA",
        "software" => "COMP",
        "map" => "MAP",
        "song" => "SOUND",
        "manuscript" => "MANSCPT",
        "entry-dictionary" => "DICT",
        "entry-encyclopedia" => "ENCYC",
        "legal_case" => "CASE",
        "legislation" => "STAT",
        "personal_communication" => "PCOMM",
        _ => "GEN",
    };
    line(out, "TY  - ", ty);
    for (key, tag) in [
        ("title", "TI"),
        ("container-title", "T2"),
        ("publisher", "PB"),
        ("publisher-place", "CY"),
        ("volume", "VL"),
        ("issue", "IS"),
        ("container-title-short", "J2"),
        ("edition", "ET"),
        ("collection-title", "T3"),
        ("genre", "M3"),
        ("DOI", "DO"),
        ("URL", "UR"),
        ("ISBN", "SN"),
        ("ISSN", "SN"),
        ("abstract", "AB"),
        ("language", "LA"),
    ] {
        if let Some(s) = get(v, key) {
            line(out, &format!("{tag}  - "), s);
        }
    }
    if let Some(s) = get(v, "page") {
        // A simple single range gets standard RIS start/end fields.
        // Complex multi-ranges and electronic page IDs remain intact in SP.
        let parts = s.split_once(['-', '–', '—']);
        if let Some((first, last)) = parts.filter(|(a, b)| {
            !a.is_empty()
                && !b.is_empty()
                && a.chars().all(|c| c.is_ascii_digit())
                && b.chars().all(|c| c.is_ascii_digit())
        }) {
            line(out, "SP  - ", first);
            line(out, "EP  - ", last);
        } else {
            line(out, "SP  - ", s);
        }
    }
    for (role, tag) in [("author", "AU"), ("editor", "ED"), ("translator", "A4")] {
        for (n, literal) in names(v, role) {
            // Common RIS corporate-author convention: final comma deliberately
            // marks the whole name as literal (including internal commas).
            let value = if literal { format!("{n},") } else { n };
            line(out, &format!("{tag}  - "), &value);
        }
    }
    if let Some((s, exact)) = portable_date(v) {
        if exact {
            line(out, "PY  - ", &s.replace('-', "/"));
        } else {
            line(out, "DA  - ", &s);
        }
    }
    // Zotero-compatible RIS access/retrieval date (Y2), independent of issued.
    if let Some((s, exact)) = portable_date_field(v, "accessed") {
        if exact { line(out, "Y2  - ", &s.replace('-', "/")); }
        else { line(out, "Y2  - ", &s); }
    }
    if let Some(s) = get(v, "keyword") {
        for k in s.split(';') {
            line(out, "KW  - ", k);
        }
    }
    for note in note_values(v) {
        line(out, "N1  - ", note);
    }
    out.push_str("ER  -\n\n");
}
fn endnote(v: &Value, out: &mut String) {
    let ty = match get(v, "type").unwrap_or("") {
        "article-journal" => "Journal Article",
        "book" => "Book",
        "chapter" => "Book Section",
        "thesis" => "Thesis",
        "paper-conference" => "Conference Paper",
        "report" => "Report",
        "webpage" | "post-weblog" => "Web Page",
        "patent" => "Patent",
        "article-magazine" => "Magazine Article",
        "article-newspaper" => "Newspaper Article",
        "dataset" => "Dataset",
        _ => "Generic",
    };
    line(out, "%0 ", ty);
    for (key, tag) in [
        ("title", "T"),
        ("container-title", "J"),
        ("publisher", "I"),
        ("publisher-place", "C"),
        ("volume", "V"),
        ("issue", "N"),
        ("page", "P"),
        ("edition", "7"),
        ("collection-title", "S"),
        ("genre", "9"),
        ("DOI", "R"),
        ("URL", "U"),
        ("ISBN", "@"),
        ("ISSN", "@"),
        ("abstract", "X"),
        ("language", "G"),
    ] {
        if let Some(s) = get(v, key) {
            line(out, &format!("%{tag} "), s);
        }
    }
    for (role, tag) in [("author", "A"), ("editor", "E"), ("translator", "Y")] {
        for (n, literal) in names(v, role) {
            let tag = if role == "author" && literal {
                "Q"
            } else {
                tag
            };
            let value = if literal && tag != "Q" {
                format!("{n},")
            } else {
                n
            };
            line(out, &format!("%{tag} "), &value);
        }
    }
    if let Some((s, _)) = portable_date(v) {
        line(out, "%D ", &s);
    }
    if let Some(s) = get(v, "keyword") {
        for k in s.split(';') {
            line(out, "%K ", k);
        }
    }
    for note in note_values(v) {
        line(out, "%Z ", note);
    }
    out.push('\n');
}
fn bib_escape(s: &str) -> String {
    let mut out = String::new();
    for c in clean(s).chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '&' | '%' | '$' | '#' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            _ => out.push(c),
        }
    }
    out
}
fn record_label(v:&Value,index:usize)->String {
    let position=format!("selected record {}",index+1);
    get(v,"id").filter(|s|portable_key(s,128)).map_or(position.clone(),|id|format!("{position} ({id})"))
}
fn explicit_key<'a>(v:&'a Value,label:&str)->Result<Option<&'a str>> {
    if let Some(status)=v.get(CITATION_KEY_STATUS_FIELD){
        let condition=if status.as_str()==Some("ambiguous"){"conflicting explicit keys"}else{"invalid or unsupported explicit key"};
        bail!("{label} has {condition}; set a single citation key in literature details before export (no key was generated)");
    }
    match v.get("citation-key"){
        None=>Ok(None),
        Some(value)=>value.as_str().filter(|s|portable_key(s,MAX_PROJECTED_KEY)).map(Some)
            .ok_or_else(||anyhow!("{label} has an invalid or unsupported explicit citation key; correct it before export (no key was generated)")),
    }
}
fn bib_key(v:&Value,label:&str)->Result<String> {
    if let Some(key)=explicit_key(v,label)?{return Ok(key.to_owned());}
    // A generated key is only appropriate where no explicit key exists.
    // Require the entire stable identity instead of stripping characters
    // and potentially turning distinct source identities into one key.
    let id=get(v,"id").filter(|s|!s.is_empty()&&s.len()<=MAX_PROJECTED_KEY-4&&s.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_')))
        .ok_or_else(||anyhow!("{label} lacks a safe stable identity; set an explicit citation key before export"))?;
    Ok(format!("lit-{id}"))
}
// An exact typed endpoint has already been validated by portable_date.
fn classic_calendar_date(s: &str) -> Option<Option<&'static str>> {
    let p = s.split('-').collect::<Vec<_>>();
    if p.len() == 1 { return Some(None); }
    let month = p.get(1)?.parse::<usize>().ok()?;
    Some(Some(*["jan","feb","mar","apr","may","jun","jul","aug","sep","oct","nov","dec"].get(month.checked_sub(1)?)?))
}
fn bib(v: &Value, key:&str,out: &mut String, classic: bool) {
    let ty = match get(v, "type").unwrap_or("") {
        "article-journal" | "article-magazine" | "article-newspaper" => "article",
        "book" => "book",
        "chapter" => "incollection",
        "paper-conference" => "inproceedings",
        "thesis" => "phdthesis",
        "report" => "techreport",
        "webpage" | "post-weblog" => "online",
        "patent" => "patent",
        "dataset" => "dataset",
        "software" => "software",
        "song" => "audio",
        "motion_picture" => "movie",
        "manuscript" => "unpublished",
        "legal_case" => "jurisdiction",
        "legislation" => "legislation",
        _ => "misc",
    };
    // Classic .bst files recognize only standard BibTeX entry types.
    // Keep metadata extensions, but never emit two competing aliases.
    let ty = if classic && !matches!(ty, "article" | "book" | "incollection" | "inproceedings" | "phdthesis" | "techreport" | "unpublished") {"misc"} else {ty};
    out.push_str(&format!("@{ty}{{{key},\n"));
    let mut field = |key: &str, s: &str| {
        if !s.is_empty() {
            out.push_str(&format!("  {key} = {{{}}},\n", bib_escape(s)));
        }
    };
    for (key, tag) in [
        ("title", "title"),
        (
            "container-title",
            if matches!(ty, "incollection" | "inproceedings") {
                "booktitle"
            } else if classic {
                if ty == "article" {"journal"} else {"howpublished"}
            } else {
                "journaltitle"
            },
        ),
        ("publisher", if classic && ty == "phdthesis" {"school"} else if matches!(ty,"phdthesis"|"techreport"){"institution"}else{"publisher"}),
        ("publisher-place", if classic {"address"} else {"location"}),
        ("volume", "volume"),
        ("issue", "number"),
        ("page", "pages"),
        ("container-title-short", "shortjournal"),
        ("title-short", "shorttitle"),
        ("collection-title", "series"),
        ("edition", "edition"),
        ("number-of-pages", "pagetotal"),
        ("version", "version"),
        ("genre", "type"),
        ("DOI", "doi"),
        ("URL", "url"),
        ("ISBN", "isbn"),
        ("ISSN", "issn"),
        ("abstract", "abstract"),
        ("language", "language"),
        ("keyword", "keywords"),
    ] {
        if let Some(s) = get(v, key) {
            field(tag, s);
        }
    }
    if let Some(note) = get(v, "note") {
        field("note", note);
    }
    // End the field writer borrow before emitting exact EDTF syntax.
    drop(field);
    if let Some((s, exact)) = portable_date(v) {
        // Keep EDTF punctuation literal for the BibLaTeX parser; escape any
        // free-text/malformed date without allowing record injection. Such
        // text is data, not a claim that it constitutes a valid EDTF date.
        let escaped = if s.bytes().all(|b| {
            b.is_ascii_digit() || matches!(b, b'X' | b'x' | b'-' | b'/' | b'.' | b'?' | b'%' | b'~')
        }) {
            s.clone()
        } else {
            bib_escape(&s)
        };
        out.push_str(&format!("  date = {{{escaped}}},\n"));
        if exact {
            if let Some(y) = s.get(..4).filter(|y| y.bytes().all(|b| b.is_ascii_digit())) {
                out.push_str(&format!("  year = {{{y}}},\n"));
            }
        }
        if classic && exact {
            if let Some(Some(month)) = classic_calendar_date(&s) {
                out.push_str(&format!("  month = {month},\n"));
            }
        }
    }
    // BibLaTeX URL retrieval date. Preserve the original precision and do not
    // generate a publication year from an access date.
    if let Some((s, _)) = portable_date_field(v, "accessed") {
        let escaped = if s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'X' | b'x' | b'-' | b'/' | b'.' | b'?' | b'%' | b'~')) { s.clone() } else { bib_escape(&s) };
        out.push_str(&format!("  urldate = {{{escaped}}},\n"));
    }
    for role in ["author", "editor", "translator"] {
        let people = names(v, role)
            .into_iter()
            .map(|(name, literal)| {
                if literal {
                    format!("{{{}}}", bib_escape(&name))
                } else {
                    bib_escape(&name)
                }
            })
            .collect::<Vec<_>>();
        if !people.is_empty() {
            out.push_str(&format!("  {role} = {{{}}},\n", people.join(" and ")));
        }
    }
    out.push_str("}\n\n");
}
#[cfg(test)]
mod tests {
    use super::*;
    use litshop_core::{Library, Metadata};
    #[test]
    fn explicit_classic_and_modern_bibliography_dialects() -> Result<()> {
        let mut article = serde_json::json!({
            "id":"native-id","citation-key":"Existing:Key","type":"article-journal",
            "title":"Exact article","container-title":"Fixture Journal","publisher-place":"London",
            "issued":{"date-parts":[[2024,3,7]]},"author":[{"family":"Doe","given":"Jane"}]
        });
        let entry = |kind:&str, key:&str| serde_json::json!({
            "id":key,"citation-key":key,"type":kind,"title":kind,"container-title":"Proceedings",
            "publisher":"Institution","publisher-place":"Paris","issued":{"date-parts":[[2022]]}
        });
        let records = vec![article.clone(),entry("paper-conference","Paper"),
            entry("thesis","Thesis"),entry("report","Report"),entry("software","Software")];
        let output = |records:&[Value], f| export_projected_bibliography(records,f,64*1024);
        let legacy = output(&records,BibliographyFormat::BibTex)?;
        let modern = output(&records,BibliographyFormat::BibLatex)?;
        assert_eq!(legacy,modern);
        let classic = output(&records,BibliographyFormat::BibTexClassic)?;
        for required in ["@article{Existing:Key,", "journal = {Fixture Journal}", "address = {London}",
            "year = {2024}", "month = mar,", "date = {2024-03-07}", "@inproceedings{Paper,",
            "booktitle = {Proceedings}", "@phdthesis{Thesis,", "school = {Institution}",
            "@techreport{Report,", "institution = {Institution}", "@misc{Software,"] {
            assert!(classic.contains(required), "{required}: {classic}");
        }
        assert!(!classic.contains("journaltitle =") && !classic.contains("location ="));
        assert!(modern.contains("journaltitle = {Fixture Journal}") && modern.contains("@software{Software,"));
        for bib in [&classic,&modern] {
            let parsed = hayagriva::io::from_biblatex_str(bib)
                .map_err(|e| anyhow!("native bibliography parser rejected: {e:?}"))?;
            for key in ["Existing:Key","Paper","Thesis","Report","Software"] {
                assert!(parsed.get(key).is_some(), "{key}");
            }
        }
        for format in [BibliographyFormat::BibTexClassic,BibliographyFormat::BibLatex] {
            assert!(output(&[article.clone(),article.clone()],format).is_err());
            article["citation-key"]=serde_json::json!("Invalid key");
            assert!(output(&[article.clone()],format).is_err());
            article["citation-key"]=serde_json::json!("Existing:Key");
            article["issued"]=serde_json::json!({"date-parts":[[2024],[2025]]});
            assert!(!output(&[article.clone()],format)?.contains("year ="));
        }
        assert_eq!(serde_json::to_string(&BibliographyFormat::BibTex)?,"\"bib_tex\"");
        Ok(())
    }

    #[test]
    fn corporate_creator_interchange() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut library = Library::open(dir.path())?;
        let metadata = Metadata {
            creators: vec!["Research Institute, Division A".into()],
            extra: std::collections::BTreeMap::from([(
                "csl_json".into(),
                serde_json::json!({"author":[{"literal":"Research Institute, Division A"}]})
                    .to_string(),
            )]),
            ..Default::default()
        };
        let id = library.create_with_metadata("Corporate author", metadata)?;
        let ris = export_bibliography(&library, &[id.clone()], BibliographyFormat::Ris)?;
        assert!(ris.contains("AU  - Research Institute, Division A,"));
        let enw = export_bibliography(&library, &[id.clone()], BibliographyFormat::EndNoteTagged)?;
        assert!(enw.contains("%Q Research Institute, Division A"));
        let bib = export_bibliography(&library, &[id], BibliographyFormat::BibTex)?;
        assert!(bib.contains("author = {{Research Institute, Division A}}"));
        Ok(())
    }
    #[test]
    fn note_export_explicit_opt_in_and_no_injection() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut library = Library::open(root.path())?;
        let id = library.create("A fixture")?;
        library.add_note(&id, "Private note line one\nTY  - BOOK")?;
        library.add_note(&id, "Distinct second note")?;
        for format in [
            BibliographyFormat::Ris,
            BibliographyFormat::BibTex,
            BibliographyFormat::EndNoteTagged,
            BibliographyFormat::CslJson,
        ] {
            let no = export_bibliography(&library, &[id.clone()], format)?;
            assert!(!no.contains("Private note") && !no.contains("Distinct second"));
            let yes = export_bibliography_with_notes(&library, &[id.clone()], format, true)?;
            assert!(yes.contains("Private note") && yes.contains("Distinct second"));
            if format == BibliographyFormat::Ris {
                assert!(!yes.contains("\nTY  - BOOK"));
                assert_eq!(yes.matches("N1  - ").count(), 2);
            }
            if format == BibliographyFormat::CslJson {
                let value: Value = serde_json::from_str(&yes)?;
                assert_eq!(value[0]["lit-notes"].as_array().unwrap().len(), 2);
            }
        }
        Ok(())
    }
    #[test]
    fn exports_native_projection_and_rejects_duplicate_ids() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut lib = Library::open(tmp.path())?;
        let id = lib.create_with_metadata(
            "A & { B }",
            Metadata {
                creators: vec!["Jane Doe".into()],
                doi: Some("https://doi.org/10.1234/ITEM".into()),
                date: Some("2024-01-02".into()),
                item_type: Some("journalArticle".into()),
                publication: Some("Journal".into()),
                tags: vec!["one".into()],
                extra: std::collections::BTreeMap::from([(
                    "private_path".into(),
                    "C:/secret".into(),
                )]),
                ..Default::default()
            },
        )?;
        let ids = vec![id.clone()];
        let csl = export_bibliography(&lib, &ids, BibliographyFormat::CslJson)?;
        assert!(csl.contains("10.1234/item") && !csl.contains("C:/secret"));
        let ris = export_bibliography(&lib, &ids, BibliographyFormat::Ris)?;
        assert!(
            ris.contains("TY  - JOUR\n")
                && ris.contains("AU  - Doe, Jane")
                && ris.contains("DO  - 10.1234/item")
        );
        let bib = export_bibliography(&lib, &ids, BibliographyFormat::BibTex)?;
        assert!(
            bib.contains("@article{lit-")
                && bib.contains("A \\& \\{ B \\}")
                && bib.contains("author = {Doe, Jane}")
        );
        let enw = export_bibliography(&lib, &ids, BibliographyFormat::EndNoteTagged)?;
        assert!(
            enw.contains("%0 Journal Article\n")
                && enw.contains("%A Doe, Jane")
                && enw.contains("%R 10.1234/item")
        );
        assert!(export_bibliography(&lib, &[id.clone(), id], BibliographyFormat::Ris).is_err());
        let mut metadata = Metadata::default();
        metadata
            .extra
            .insert("citationKey".into(), "Doe2024:study".into());
        let a = lib.create_with_metadata("Explicit key", metadata.clone())?;
        let b = lib.create_with_metadata("Collision", metadata)?;
        let bib = export_bibliography(&lib, &[a.clone()], BibliographyFormat::BibTex)?;
        assert!(bib.contains("{Doe2024:study,"));
        assert!(export_bibliography(&lib, &[a, b], BibliographyFormat::BibTex).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod portable_fields_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn portable_fields_and_roles() {
        let v = json!({"id":"item","type":"patent","title":"Example","author":[{"family":"Doe","given":"Jane","suffix":"Jr.","non-dropping-particle":"van"}],"editor":[{"literal":"Research Division"}],"container-title-short":"Abbr.","edition":"2","collection-title":"Series","genre":"Technical patent","page":"10-20","version":"1.1","number-of-pages":"20","issued":{"date-parts":[[2022,11],[2023,2,3]]}});
        let mut r = String::new();
        ris(&v, &mut r);
        for field in [
            "TY  - PAT",
            "AU  - van Doe, Jr., Jane",
            "ED  - Research Division,",
            "J2  - Abbr.",
            "ET  - 2",
            "T3  - Series",
            "M3  - Technical patent",
            "SP  - 10",
            "EP  - 20",
        ] {
            assert!(r.contains(field), "missing {field}: {r}");
        }
        let mut e = String::new();
        endnote(&v, &mut e);
        for field in [
            "%0 Patent",
            "%A van Doe, Jr., Jane",
            "%E Research Division,",
            "%7 2",
            "%S Series",
            "%9 Technical patent",
        ] {
            assert!(e.contains(field), "missing {field}: {e}");
        }
        let mut b = String::new();
        bib(&v, &bib_key(&v,"portable fixture").unwrap(), &mut b, false);
        assert!(
            !b.contains("  year ="),
            "range must not become exact legacy year: {b}"
        );
        for field in [
            "@patent{",
            "author = {van Doe, Jr., Jane}",
            "editor = {{Research Division}}",
            "shortjournal = {Abbr.}",
            "edition = {2}",
            "series = {Series}",
            "type = {Technical patent}",
            "pagetotal = {20}",
            "version = {1.1}",
            "date = {2022-11/2023-02-03}",
        ] {
            assert!(b.contains(field), "missing {field}: {b}");
        }
    }
}
