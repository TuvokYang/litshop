//! Independent MODS bibliographic interchange reader. Only bounded inert XML;
//! no DTD, external entities, XSLT, schema downloads or attachment path reads.
use super::{csl_record, validate_notes, Record};
use anyhow::{bail, ensure, Result};
use quick_xml::{events::Event, Reader};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
#[derive(Debug, Default, Serialize)]
pub(super) struct Node {
    pub(super) name: String,
    attrs: BTreeMap<String, String>,
    content: Vec<Part>,
    pub(super) children: Vec<Node>,
    #[serde(skip)]
    text_bytes: usize,
}
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Part {
    Text(String),
    Child(usize),
}
impl Node {
    pub(super) fn children<'a>(&'a self, n: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |x| x.name == n)
    }
    pub(super) fn one(&self, n: &str) -> Option<&Node> {
        self.children.iter().find(|x| x.name == n)
    }
    pub(super) fn attr(&self, n: &str) -> Option<&str> {
        self.attrs.get(n).map(String::as_str)
    }
    fn collect_text(&self, out: &mut String) {
        for part in &self.content {
            match part {
                Part::Text(s) => out.push_str(s),
                Part::Child(i) => self.children[*i].collect_text(out),
            }
        }
    }
    pub(super) fn all_text(&self) -> String {
        let mut s = String::new();
        self.collect_text(&mut s);
        s.trim().to_owned()
    }
    fn push_text(&mut self, s: &str) -> Result<()> {
        self.text_bytes += s.len();
        ensure!(
            self.text_bytes <= 4 * 1024 * 1024,
            "MODS text field too large"
        );
        if let Some(Part::Text(last)) = self.content.last_mut() {
            last.push_str(s);
        } else {
            self.content.push(Part::Text(s.to_owned()));
        }
        Ok(())
    }
    pub(super) fn child_text(&self, n: &str) -> Option<String> {
        self.one(n).map(Node::all_text).filter(|s| !s.is_empty())
    }
}
/// XML format discrimination uses the first actual root element, not a string
/// search over arbitrary contents. XML directives are never applied.
pub(super) fn xml_root(text: &str) -> Result<String> {
    let mut r = Reader::from_str(text.trim_start_matches('\u{feff}'));
    loop {
        match r.read_event()? {
            Event::Start(e) | Event::Empty(e) => {
                let name = e.local_name();
                return Ok(std::str::from_utf8(name.as_ref())?.to_owned());
            }
            Event::DocType(_) => bail!("bibliography XML DTD is forbidden"),
            Event::Eof => return Ok(String::new()),
            _ => {}
        }
    }
}
fn node(r: &Reader<&[u8]>, e: &quick_xml::events::BytesStart<'_>) -> Result<Node> {
    let mut out = Node {
        name: std::str::from_utf8(e.local_name().as_ref())?.to_owned(),
        ..Default::default()
    };
    for a in e.attributes() {
        let a = a?;
        let name = std::str::from_utf8(a.key.local_name().as_ref())?.to_owned();
        let value = a.decode_and_unescape_value(r.decoder())?.into_owned();
        ensure!(
            value.len() <= 65536 && out.attrs.len() < 128,
            "MODS attribute limit exceeded"
        );
        out.attrs.insert(name, value);
    }
    Ok(out)
}
pub(super) fn parse_tree(text: &str) -> Result<Node> {
    ensure!(text.len() <= 64 * 1024 * 1024, "MODS XML too large");
    let mut r = Reader::from_str(text.trim_start_matches('\u{feff}'));
    r.config_mut().trim_text(false);
    let mut stack: Vec<Node> = vec![];
    let mut root = None;
    let mut count = 0usize;
    let attach = |n: Node, stack: &mut Vec<Node>, root: &mut Option<Node>| -> Result<()> {
        if let Some(parent) = stack.last_mut() {
            parent.content.push(Part::Child(parent.children.len()));
            parent.children.push(n);
        } else {
            ensure!(root.is_none(), "multiple MODS roots");
            *root = Some(n);
        }
        Ok(())
    };
    loop {
        match r.read_event()? {
            Event::Start(e) => {
                count += 1;
                ensure!(
                    count <= 500_000 && stack.len() < 64,
                    "MODS node/depth limit exceeded"
                );
                stack.push(node(&r, &e)?);
            }
            Event::Empty(e) => {
                count += 1;
                ensure!(count <= 500_000, "MODS node limit exceeded");
                attach(node(&r, &e)?, &mut stack, &mut root)?;
            }
            Event::Text(t) => {
                if let Some(n) = stack.last_mut() {
                    n.push_text(&t.xml_content()?)?;
                }
            }
            Event::CData(t) => {
                if let Some(n) = stack.last_mut() {
                    n.push_text(&t.decode()?)?;
                }
            }
            Event::GeneralRef(e) => {
                let raw = format!("&{};", e.decode()?);
                let decoded = quick_xml::escape::unescape(&raw)?;
                if let Some(n) = stack.last_mut() {
                    n.push_text(&decoded)?;
                }
            }
            Event::End(_) => {
                let n = stack
                    .pop()
                    .ok_or_else(|| anyhow::anyhow!("unmatched MODS end"))?;
                attach(n, &mut stack, &mut root)?;
            }
            Event::DocType(_) => bail!("MODS DTD is forbidden"),
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(stack.is_empty(), "truncated MODS XML");
    root.ok_or_else(|| anyhow::anyhow!("missing MODS XML root"))
}
fn typ(n: &Node, host: bool) -> &'static str {
    let genre = n
        .children("genre")
        .map(|g| g.all_text().to_lowercase())
        .collect::<Vec<_>>();
    for g in &genre {
        match g.as_str() {
            "journalarticle" | "journal article" | "journal-article" => return "article-journal",
            "book" => return "book",
            "booksection" | "book chapter" | "chapter" => return "chapter",
            "conferencepaper" | "conference paper" | "conference publication" => {
                return "paper-conference"
            }
            "thesis" | "dissertation" => return "thesis",
            "report" | "technical report" => return "report",
            "webpage" | "web page" => return "webpage",
            "dataset" => return "dataset",
            "newspaperarticle" | "newspaper article" => return "article-newspaper",
            "magazinearticle" | "magazine article" => return "article-magazine",
            "patent" => return "patent",
            "manuscript" => return "manuscript",
            _ => {}
        }
    }
    if host {
        "article-journal"
    } else if genre.iter().any(|g| g == "article") {
        "article"
    } else {
        "document"
    }
}
fn title(n: &Node) -> Option<String> {
    let ti = n
        .children("titleInfo")
        .find(|x| x.attr("type").is_none())
        .or_else(|| n.one("titleInfo"))?;
    let mut parts = Vec::new();
    for k in ["nonSort", "title"] {
        if let Some(t) = ti.child_text(k) {
            parts.push(t);
        }
    }
    let mut t = parts.join(" ");
    if t.is_empty() {
        return None;
    }
    if let Some(s) = ti.child_text("subTitle") {
        t.push_str(": ");
        t.push_str(&s);
    }
    Some(t)
}
fn role(n: &Node) -> &'static str {
    let roles = n
        .children("role")
        .flat_map(|r| r.children("roleTerm"))
        .map(|r| r.all_text().to_lowercase())
        .collect::<Vec<_>>();
    if roles.iter().any(|r| matches!(r.as_str(), "edt" | "editor")) {
        "editor"
    } else if roles
        .iter()
        .any(|r| matches!(r.as_str(), "trl" | "translator"))
    {
        "translator"
    } else if roles
        .iter()
        .any(|r| matches!(r.as_str(), "ctb" | "contributor"))
    {
        "contributor"
    } else {
        "author"
    }
}
fn record(n: &Node) -> Result<Record> {
    let main_title = title(n).ok_or_else(|| anyhow::anyhow!("MODS reference missing title"))?;
    let host = n
        .children("relatedItem")
        .find(|x| x.attr("type") == Some("host"));
    let mut v = json!({"title":main_title,"type":typ(n,host.is_some())});
    for (key, role_key) in [
        ("author", "author"),
        ("editor", "editor"),
        ("translator", "translator"),
        ("contributor", "contributor"),
    ] {
        let mut names = vec![];
        for name in n.children("name").filter(|x| role(x) == role_key) {
            let family = name
                .children("namePart")
                .find(|x| x.attr("type") == Some("family"))
                .map(Node::all_text);
            let given = name
                .children("namePart")
                .find(|x| x.attr("type") == Some("given"))
                .map(Node::all_text);
            let literal = name
                .children("namePart")
                .map(Node::all_text)
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            if name.attr("type") == Some("corporate") || family.is_none() && given.is_none() {
                if !literal.is_empty() {
                    names.push(json!({"literal":literal}));
                }
            } else {
                names.push(
                    json!({"family":family.unwrap_or_default(),"given":given.unwrap_or_default()}),
                );
            }
        }
        if !names.is_empty() {
            v[key] = json!(names);
        }
    }
    if let Some(o) = n.one("originInfo") {
        for (k, dest) in [
            ("publisher", "publisher"),
            ("dateIssued", "date"),
            ("edition", "edition"),
        ] {
            if let Some(x) = o.child_text(k) {
                v[dest] = json!(x);
            }
        }
        if let Some(x) = o.one("place").and_then(|p| p.child_text("placeTerm")) {
            v["publisher-place"] = json!(x);
        }
    }
    if let Some(h) = host {
        if let Some(t) = title(h) {
            v["container-title"] = json!(t);
        }
        if let Some(p) = h.one("part").or_else(|| n.one("part")) {
            for detail in p.children("detail") {
                let dest = match detail.attr("type") {
                    Some("volume") => "volume",
                    Some("issue") => "issue",
                    _ => continue,
                };
                if let Some(x) = detail.child_text("number") {
                    v[dest] = json!(x);
                }
            }
            if let Some(extent) = p
                .children("extent")
                .find(|e| e.attr("unit") == Some("pages"))
            {
                if let Some(start) = extent.child_text("start") {
                    v["page"] = json!(if let Some(end) = extent.child_text("end") {
                        format!("{start}-{end}")
                    } else {
                        start
                    });
                }
            }
            if v.get("date").is_none() {
                if let Some(x) = p.child_text("date") {
                    v["date"] = json!(x);
                }
            }
        }
    }
    for i in n.children("identifier") {
        let dest = match i.attr("type").unwrap_or("").to_ascii_lowercase().as_str() {
            "doi" => "DOI",
            "isbn" => "ISBN",
            "issn" => "ISSN",
            "pmid" => "PMID",
            _ => continue,
        };
        let s = i.all_text();
        if !s.is_empty() {
            v[dest] = json!(s);
        }
    }
    if let Some(u) = n.one("location").and_then(|x| x.child_text("url")) {
        v["URL"] = json!(u);
    }
    if let Some(x) = n.child_text("abstract") {
        v["abstract"] = json!(x);
    }
    if let Some(x) = n.one("language").and_then(|l| l.child_text("languageTerm")) {
        v["language"] = json!(x);
    }
    let keywords = n
        .children("subject")
        .flat_map(|s| s.children("topic"))
        .map(Node::all_text)
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>();
    if !keywords.is_empty() {
        v["keyword"] = json!(keywords.join(";"));
    }
    let mut record = csl_record(&v)?;
    record.notes = n
        .children("note")
        .map(Node::all_text)
        .filter(|x| !x.is_empty())
        .collect();
    validate_notes(&record.notes)?;
    // Inert original field tree retained for migration diagnostics; unknown
    // elements never become executable or file fetch instructions.
    record
        .metadata
        .extra
        .insert("mods_xml_fields".into(), serde_json::to_string(n)?);
    Ok(record)
}
pub(super) fn parse_xml(text: &str) -> Result<Vec<Record>> {
    let root = parse_tree(text)?;
    match root.name.as_str() {
        "mods" => Ok(vec![record(&root)?]),
        "modsCollection" => root.children("mods").map(record).collect(),
        _ => bail!("not a MODS XML collection"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rich_mods_projection_and_entity_rejection() -> Result<()> {
        let xml = r#"<mods xmlns="http://www.loc.gov/mods/v3"><titleInfo><title>Independent &amp; evidence</title><subTitle>A test</subTitle></titleInfo><genre>journalArticle</genre><name type="personal"><namePart type="family">Doe</namePart><namePart type="given">Jane</namePart><role><roleTerm type="code">aut</roleTerm></role></name><originInfo><dateIssued>2024</dateIssued></originInfo><relatedItem type="host"><titleInfo><title>Test Journal</title></titleInfo><part><detail type="volume"><number>12</number></detail><detail type="issue"><number>2</number></detail><extent unit="pages"><start>3</start><end>9</end></extent></part></relatedItem><identifier type="doi">https://doi.org/10.1234/MODS</identifier><subject><topic>Test</topic></subject><note>Child note</note><extension><opaque>Retained</opaque></extension></mods>"#;
        assert_eq!(xml_root(xml)?, "mods");
        let r = parse_xml(xml)?;
        assert_eq!(r[0].title, "Independent & evidence: A test");
        assert_eq!(r[0].metadata.creators, ["Jane Doe"]);
        assert_eq!(r[0].metadata.doi.as_deref(), Some("10.1234/mods"));
        assert_eq!(r[0].metadata.publication.as_deref(), Some("Test Journal"));
        assert_eq!(r[0].metadata.extra["page"], "3-9");
        assert_eq!(r[0].notes, ["Child note"]);
        assert!(r[0].metadata.extra["mods_xml_fields"].contains("Retained"));
        assert!(
            parse_xml("<!DOCTYPE mods [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><mods/>").is_err()
        );
        Ok(())
    }
}
